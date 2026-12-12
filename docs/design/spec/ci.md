# CI

Part of the [crewboard specification](README.md).

## CI proof

One question: what proves CI for the head SHA of a PR? There are four answers. Each is a *kind of
CI proof*. The other pages link here and keep no list of their own.

| Kind | How it arises | Line in the signed `done` | A headless `tick` may merge |
|---|---|---|---|
| `runs` | The default. The counted runs of the head SHA are green ([Which CI runs count](#which-ci-runs-count)). `--run` adds named runs to the evidence. A red run is never hidden. | `ci: <run url>` and `ci-runs: ...` | Yes, if the Gate is CI only and the evidence names no run by hand |
| `none` | The ticket body says `CI: none`. The assignment signs it as `ci: none`. | `ci: none` | No |
| `skipped` | `done` finds no run, and every workflow ignores all changed files ([Files that every workflow ignores](#files-that-every-workflow-ignores)). Code judges this. | `ci: none (all files paths-ignored: <patterns>)` | No |
| `local` | The owner sets `ci_mode: local`, and `done` carries `--local-run` ([Local run](#local-run-ci_mode-local)). | `ci: local-gate` and `local-gate: <text>` | No |

`--run` is not a kind. It adds named runs to `runs`. A ticket that is not `CI: none` gets
`ci: required` in its assignment. In `ci_mode: ci`, `done` then needs `runs` or `skipped`. In
`ci_mode: local` it needs `local`.

Only `runs` can merge without a person. The headless `merge` and `tick` also need a Gate that is
CI only ([Headless coordinator](agents.md#headless-coordinator)). The three other kinds are a
judgment of the interactive coordinator.

The wire strings `ci: local-gate` and `local-gate:` keep their names; the flag is `--local-run`.
The prose calls the check a *local run*, because "Gate" means one thing: the success line of a
ticket ([Concepts](../../concepts.md#glossary)).

## CI must run for crew branches

`done` needs a CI run for the head of the PR ([Evidence](tickets.md#evidence)). A repo can run CI only for pushes to
`main` and `feat/**`, with no `pull_request` trigger. Then a ticket that expects CI cannot
reach Review. A ticket that declares `CI: none` can. A
second trap: for a push, GitHub uses the workflow file of the pushed commit, so a crew branch
made before a CI change gets no run until it merges the base branch.

`init`, `start` and `agent selftest` read the workflows of every repo of the initiative
(`.github/workflows/*.yml` through the contents API) and warn when no workflow runs on a push to
`<dev_branch_prefix>**` (a `push` event with no `branches` filter, or a filter that matches) or on
`pull_request` to the base branch. The reader covers `on: push`, `on: [push, pull_request]`,
a block list, `on: {push: {branches: [...]}}`, the block form, `branches-ignore`, `!` patterns,
and the globs `*` and `**`. A form that it cannot read gives the warning "cannot confirm", never a
sure "no trigger". A read error is a warning too; the check never stops `init` or `start`. A
listed workflow file that is not text (a directory, a submodule, a symlink that is not to a file,
a file over the 1 MB limit of the contents API, text that is not UTF-8) is such a read error,
never an empty file: `warning: cannot read the workflows of <repo> (<reason>)`, where the reason
names the file, for example `workflow big.yml has no content (...)`.

The `done` refusal `evidence-ci-missing` (and the `verify` failure) names the likely cause: no
workflow ran for the SHA; check the triggers for `<dev_branch_prefix>**`; merge the base branch
into a branch that was made before the CI change.

## CI and crewboard-only commits


A merge that changes only `.crewboard.toml` or `AUTHORITY.md` starts the full CI of the repo if a
workflow runs on push to the base branch without a filter for these files. On a scarce self-hosted runner this can take
about 15 minutes and delay the verdicts of dev PRs.

1. **The owner's step.** The owner adds `.crewboard.toml`, `AUTHORITY.md` and the crewboard docs
   folder (if one is configured) to `paths-ignore` of the push trigger, next to the docs paths.
   The workflow change is the owner's: `ci-config` is owner-only and the owner route ([Workflow files: the owner route](tickets.md#workflow-files-the-owner-route))
   delivers it as a patch. crewboard never edits workflows. docs/guides/owner.md shows the YAML.
2. **The warning.** `init`, `start` and `agent selftest` check with the reader of [CI must run for crew branches](#ci-must-run-for-crew-branches) every
   workflow of every repo. A workflow counts if its `push` trigger runs for the base branch.
   For each of the two files, the workflow runs for a change of only that file unless: its
   `paths-ignore` selects the file, or its `paths` allow-list does not select it. Globs: `*`
   (not `/`), `**` (also `**/` for zero directories), a leading `!` removes a match (the last
   match decides, as for branches).
3. **The text.** The warning names the repo, the workflow and the files that start it. Partial
   cover names only the missing file. A workflow that does not run on push to the base branch
   gives no warning. A form that the reader cannot read gives "cannot confirm", never a sure
   warning, and a sure warning of a readable file is not hidden by an unreadable one. A read
   error is a warning.
4. **Never a refusal.** The check is a hint. `start` is never refused for it.

## Files that every workflow ignores


An example: the CI ran on `push` to `crew/**` with `paths-ignore: docs/**, README.md, ...`. A
docs-only crew PR therefore had no CI run at all, and `done` refused with `evidence-ci-missing`.
The coordinator then added `CI: none` to the ticket by hand, 10 to 15 minutes each time, three
times in one day. crewboard can see this case for itself.

1. **When.** Only when `done` finds no workflow run, check run or commit status for the head
   (`CiFacts::NoCi` in `src/rules/evidence.rs`), and the ticket does not declare `CI: none`.
   A head with any run (also an information run, [Which CI runs count](#which-ci-runs-count))
   is judged as before. The judgement never turns a red or a pending CI green.
2. **Accept only if ALL of these hold** (`judge_no_run` in `src/services/ci_triggers.rs`):
   - every CI source could be read (an unreadable `check-runs` or `statuses` source can hide a
     run of an external CI);
   - the PR has at most 300 files (GitHub judges `paths` filters on at most 300 changed files);
     the old paths of renamed files count as changed files too;
   - every workflow file at the head SHA could be read as text, the reader understood each one
     (no "cannot confirm"), and no workflow has an event that is not in GitHub's event list. A
     file that is not text refuses with `the workflows of <repo> cannot be read (... workflow
     <name> has no content ...)`;
   - at least one workflow runs for the PR by its event and branch filter (`push` with the PR
     branch; `pull_request` and `pull_request_target` with the base branch). Without one, CI is
     missing, not skipped;
   - every such workflow has a `paths` or `paths-ignore` filter that excludes every changed
     file. A workflow with both `paths` and `paths-ignore` (or `branches` and
     `branches-ignore`) for one event, or a pattern that the reader cannot read, refuses;
   - the base branch has no required status checks: the branch protection (`protected` and
     `protection.required_status_checks` of `GET repos/{r}/branches/{base}`, readable with read
     access) and the rulesets (`GET repos/{r}/rules/branches/{base}`: no rule of type
     `required_status_checks`, `workflows`, `required_deployments` or `code_scanning`). GitHub
     waits for a required check forever, so a PR without a run cannot merge. GitHub's 403
     "Upgrade to GitHub Pro" on the rulesets read means that the plan has no rulesets: no
     ruleset applies. Every other error refuses.
3. **The evidence.** Then `done` records `ci: none (all files paths-ignored: <patterns>)`. The
   patterns are the ones that ignored the files, in file order, at most 8 (then `, and N
   more`). An allow-list that does not select a file shows as `outside paths of <workflow>`.
4. **Otherwise** the refusal is the old `evidence-ci-missing`, with the reason after "Not
   accepted as paths-ignored:", for example `file src/lib.rs is not ignored by workflow ci.yml
   (push does not ignore it)`, `workflow lint.yml cannot be read (its on: form is not known)`, `branch main requires the status checks ci / test; GitHub waits for them, so a PR
   without a run cannot merge`.
5. **`verify` and `merge`.** `verify` makes the same judgement for the head of the evidence when
   no run exists. A pass writes the fresh line into the `ci:` line of its result; a fail names
   the reason. The interactive `merge` makes it again, as it runs the `done` checks again
   ([`merge`](tickets.md#merge)). Such a ticket is not CI only for the headless merge and `tick`
   ([Headless coordinator](agents.md#headless-coordinator)).
6. **Read cost.** Only in the no-run case, and each read only if the step before passed:
   the workflow directory at the head SHA and each workflow file (1 + W, W at most 40; more
   than 40 workflow files refuse), then the base branch and its rulesets (2). `done` reads the
   PR files already (the owner route); `verify` and `merge` read them (up to 4 pages, enough to
   see "more than 300"). An unreadable CI source or more than 300 files refuse before any read.
7. **Glob semantics.** As GitHub's filter pattern cheat sheet: `*` any characters except `/`,
   `**` any characters (`**/` also zero directories), `?` zero or one of the character before,
   `+` one or more of it, `[...]` one character of the class, `\` makes the next character plain,
   and a leading `!` takes a match back. The list runs in order and the last pattern that
   matches decides. In `paths-ignore` a `!` pattern therefore takes a file back, and the file
   then starts the workflow.
8. **YAML forms that the reader supports** (the repo has no YAML crate; the hand-written reader
   of [CI must run for crew branches](#ci-must-run-for-crew-branches)): `on: push`,
   `on: [push, pull_request]`, a block list of events, a flow map
   `on: {push: {paths-ignore: [...]}}`, the block form with `push:`, `pull_request:` and
   `pull_request_target:` keys, and for each of their filter keys (`branches`,
   `branches-ignore`, `paths`, `paths-ignore`, `tags`, `tags-ignore`) a scalar, a one-line flow
   list or a block list (`- item` lines). A filter value in any other form (a flow list over
   several lines, a map, a nested list) makes the file unknown; so does a line in the `on:`
   block that is neither an event key nor a list item. Unknown is a refusal here and "cannot
   confirm" in the `init` warning, never a sure verdict.
9. **Limits.** GitHub compares a `push` with the commit before it, not with the base branch.
   crewboard judges the files of the whole PR, which is stricter in the usual case (a code
   commit before a docs commit refuses). A branch whose last push reverts a code change while
   the PR shows only docs could start a run that the judgement does not expect; that run then
   shows up and is judged as CI.

## Which CI runs count


An example: a Gate needed two runs on one head. The normal push run was green. A by-hand
`workflow_dispatch` run proved a fallback and was red on timing tests by nature. `done` counted
both runs, refused with `evidence-ci-not-green`, and `verify` refused too. The coordinator
moved the ticket by hand.

1. **Default.** `done`, `verify` and `merge` (which runs the `done` checks again, [`merge`](tickets.md#merge))
   count only workflow runs of the head SHA whose event is `push`, `pull_request` or
   `pull_request_target`. The code counted every event before. `pull_request_target` stays
   counted because it is a PR event. Its `head_sha` is the base commit, so it rarely matches the
   PR head.
2. **Information runs.** A run of any other event (`schedule`, `workflow_dispatch`,
   `repository_dispatch`, `workflow_run`, ...) is information. It is never green and never red.
   The check runs (jobs) of such a run are information too (matched by the check suite id).
3. **`--run <id>`** (repeatable, on `done`, `verify` and `merge`) names a run as evidence. The
   value is a run id (a run of the PR repo) or a run URL `https://github.com/<o>/<r>/actions/runs/<id>`.
   The run must be in a repo of the initiative (`evidence-run-foreign-repo`, checked before any
   call to that repo) and must belong to the head SHA (`evidence-run-wrong-sha`). A run that does
   not exist or an unreadable value is `evidence-run-ref`. A named run counts: it must be
   completed with conclusion `success`.
4. **A red run is never hidden.** If any counted `push` or `pull_request` run is red, the verdict
   is red, whatever `--run` adds. `--run` only adds runs. It never removes one.
5. **Commit statuses and check runs** work as before ([Evidence](tickets.md#evidence)). They combine with the runs by
   AND: every counted run, every check run that is not information, and every commit status must
   be green. A red status is red whatever `--run` names. Statuses never need `--run`.
6. **No counted run.** If the head has only information runs and `--run` names none (and no
   check run or status exists), the result is the missing-CI refusal `evidence-ci-missing` (the cause
   text). The text lists the information runs and says to name the Gate run with `--run`.
   A ticket that declares `CI: none` still records `ci: none`.
7. **The evidence text.** A green `done` records `ci-runs: counted: 1 (push, success), 5
   (workflow_dispatch, named, success); information only: 2 (schedule, failure)` in the signed
   message, and the command prints the line. `verify` records the fresh judgement in its result.
   A refusal for a red run adds the information runs as the last reason.
8. **Cases.** The judgement is a pure function over the runs. These cases hold, in both
   directions: push run green passes; PR run green
   passes; red push or PR run is red; only a green dispatch run is `OnlyInformation` (listed);
   red schedule run next to a green push run passes; red push run plus a named green dispatch run
   is red; a named run on another SHA is refused; a named run in a foreign repo is refused; a
   named green dispatch run alone passes and is named; a named red run is red; the red job of an
   information run is ignored and the red job of a push run is not; a red commit status stays
   red; the fetch reads and checks the named run. `done`, `verify` and `merge` apply the same
   facts, and all three pass the named runs to the CI fetch (`verify` and `merge` through one
   helper, point 10).
9. **Skipped and neutral check runs.** When no required-contexts list applies, a
   check run that is `completed` with conclusion `skipped` or `neutral` is ignored if at least
   one check run succeeded. If any other check run failed (`failure`, `cancelled`, `timed_out`,
   `action_required`, `stale`) or is still pending, the verdict is red as before. A SHA whose
   check runs are only `skipped` or `neutral` stays red: nothing ran. The ignored runs are named
   in the evidence (`ci-runs: ignored: desktop-app (skipped)`, after `counted` and
   `information only`), so the decision stays visible. With a required-contexts list nothing
   changes: every required check must have run and succeeded, so a skipped required check is
   still not green. That is stricter than GitHub, which treats a skipped required check as
   passing.
10. **The named runs of the evidence.** A run that `done --run` named counts again
    in `verify` and `merge` (and so in `tick`). The coordinator does not repeat `--run`.
    - **Source.** The run ids in the `counted:` part of the `ci-runs:` line of the done message
      that is judged, each with `(<event>, named, <outcome>)`. Example: `counted: 5
      (workflow_dispatch, named, success); ignored: desktop-app (skipped)` gives run 5. An
      entry is a run id (a run of the PR repo) or a run URL. `done` writes the URL for a named
      run of another repo of the initiative. An entry that does not parse, a URL of a foreign
      repo, and entries in `information only:` and `ignored:` never count.
    - **Same judgement as `done`.** Each run is read again. It must exist and belong to the
      evidence SHA, and it must be green now. A red run (for example after a rerun) is red. A
      run that is gone or ran on another SHA does not count: `verify` reports a failure with
      its rule (`evidence-run-ref`, `evidence-run-wrong-sha`), and `merge` refuses with it.
    - **`--run` only adds runs.** The runs of `--run` on `verify` or `merge` join the runs of
      the evidence. A run in both lists is read once. A bad `--run` value still refuses the
      command, as in point 3.
    - **No named run.** Evidence without a named run and without a counted run fails as in
      point 6.
    - **Headless.** A run by hand is not CI only. The headless `verify` counts the run, but the
      headless `merge` refuses evidence with a named run (`headless-scope`) before any read,
      and `tick` leaves the ticket for the interactive coordinator
      ([Headless coordinator](agents.md#headless-coordinator)).

## Jobs that ci_ignore skips

A job can be red for a reason outside the ticket, for example a job that fails on a spending
limit. The team lists such jobs in `AUTHORITY.md`; crewboard then does not count them.

```yaml
ci_ignore:
  - deploy-preview     # exact job name
  - "lint (*"          # prefix: ends with *
```

1. **Source.** `ci_ignore` is read from `AUTHORITY.md` on the default branch of the main repo,
   fresh, as all keys. It is never read from the PR branch: a PR cannot ignore its own red job.
2. **Match.** An entry matches a check run name or a commit status context exactly, or as a
   prefix when it ends with one `*`. Nothing else: no regex, no `*` inside the name. A lone `*`
   or a `*` inside the name is refused at parse (`authority-bad-front-matter`).
3. **Nothing by default.** A job that is not listed stays counted, also when it is red for
   infra reasons. Without `ci_ignore` the judgement is as before.
4. **A workflow run with a listed job.** The conclusion of a workflow run holds all its jobs. So
   a run that has a listed job is judged by its other jobs. The other jobs still must be green.
5. **Named, not silent.** The `ci-runs:` text names each ignored job, after the other parts:
   `ignored (AUTHORITY.md ci_ignore): deploy-preview = failure`. `done` prints it and records it,
   `verify` and `merge` judge again with the current list.
6. **One green job.** After the listed jobs are removed, at least one counted job must be
   left, and the judgement is not green if none is: the refusal is `evidence-ci-not-green`
   ("every CI job is ignored by AUTHORITY.md ci_ignore").
7. **Where.** `done`, `verify` and `merge` (so `tick` too). The read-only views (for
   example `mine` and the stale-work check) do not read the list and show the CI as before.

## Local run (ci_mode: local)

The CI of an initiative can stop working, for example on a spending limit or with broken
runners. The owner can then let the agents run the checks of the repo on a host and still deliver,
verify and merge through crewboard, with a record that the owner can audit. This is a decision of
the owner, set in `AUTHORITY.md` and switched back by the owner.

```yaml
ci_mode: local     # ci (default) or local
```

1. **Source.** `ci_mode` is read from `AUTHORITY.md` on the default branch of the main repo,
   fresh, as all keys. It is never read from the PR branch: a PR cannot switch it. Any other
   value than `ci` or `local` is refused at parse (`authority-bad-front-matter`). Without the
   key the mode is `ci`, and nothing in this section applies.
2. **`done` in `ci_mode: local`.** `crewboard done <n> --pr <url> --sha <head> --local-run
   "<host>: <command> rc=0, log <path>"`. `--local-run` is required (`local-gate-missing`
   without it, or with a blank text). The text is one line of at most 400 bytes
   (`local-gate-invalid` otherwise; the refusal names the actual length and the limit) and passes the check of every note (`secret-in-body`). The
   checks of the PR, the head and the branch are those of `done`. The CI of the head is NOT
   judged and not read: a red, pending or missing CI does not refuse. A check that runs anyway
   on a crew head (for example code scanning) is no proof of the tests, so `done` names no CI
   state. `poll` and `watch` give no `ci-finished` and no `green-not-done` in this mode
   ([Events](events.md#stale-work)). The next steps that `take` prints say so: their `done`
   line names `--local-run` and `--run-check`, not the event `ci-finished green`.
3. **What is recorded.** The signed `done` message has `ci: local-gate`, the line
   `local-gate: <text>` and the line `CI off by owner decision (AUTHORITY.md ci_mode: local)`.
   The Evidence field has `ci=local-gate local-gate=<text>`.
4. **`verify` in `ci_mode: local`.** `crewboard verify <n> --local-run "<what the coordinator
   checked: host, command, rc, log>"`. It is required when the latest `done` is a local-run
   `done` (`local-gate-missing`). The head check stays: `evidence-head-moved` if the PR head is
   not the SHA of the `done`. The CI is not read. The signed verify report has the dev's
   `local-gate:` line and the coordinator's `coordinator-local-gate:` line.
   `verify --fail --body` needs no `--local-run`. A `done` with CI evidence is verified by CI as
   before, and `--local-run` is then refused (`local-gate-unexpected`).
5. **`merge` in `ci_mode: local`.** The CI part passes only if (a) `ci_mode` is still `local`
   at merge time, (b) the latest `done` is a local-run `done` with its line, and (c) its PASSED
   verify has a `coordinator-local-gate` line, with `sha:` and `head_now:` equal to the SHA of
   the `done`, and (d) with `check_isolation: sandbox`, a line that the tool wrote names its
   sandbox (the clause `isolation sandbox(...)`; a typed line is the coordinator's claim and is
   not judged by it). Otherwise `local-gate-not-enabled` (a) or `local-gate-missing` (b, c, d). Every other
   check of `merge` stays, and the merge call carries the SHA. The notice to the dev names both
   local-run lines.
6. **`ci_mode: ci` (default).** `--local-run` on `done` or `verify` is refused with
   `local-gate-not-enabled` before any write. A local-run `done` from an earlier time does not
   count any more: `verify` fails it (`local-gate-not-enabled` in the failure text, so the ticket
   goes back to In Progress) and `merge` refuses it. The dev runs `done` again with CI.
7. **Headless coordinator.** `verify --local-run` is refused with `headless-scope`. `tick`
   leaves a local-run ticket ("left for the interactive coordinator"), and a headless `merge`
   of one is refused with `headless-scope`: a local run is a judgment
   ([Headless coordinator](agents.md#headless-coordinator)).

### Checks that the tool runs

In `ci_mode: local` the coordinator proves its own local run with a typed line. A model types
that line, so the record says what the model claims. `verify --run-check` removes the claim for
the part of a Gate that is a command: the tool runs the command and writes the line.

```yaml
ci_mode: local
checks:
  - tests: make test
  - format: cargo fmt --check
protected_paths: [Makefile]
```

1. **Source.** `checks` is a block list of `<name>: <command line>` in `AUTHORITY.md` on the
   default branch, read fresh. A name has lower-case letters, digits and `-` (at most 32) and is
   used once. The command line is split into words as a POSIX shell splits them (quotes and a
   backslash). No shell runs it: no variable, glob, pipe or `&&` works. A `#` starts a comment,
   as in every line of the front matter. A bad item is `authority-bad-front-matter`. The checks
   run on a host only when the operator of that host confirmed the checks list of the file
   (the items, `check_env`, the sandbox keys and `protected_paths`): another list is
   `checks-changed`, and no check
   runs ([Confirmed checks list](agents.md#confirmed-checks-list)).
2. **The command.** `crewboard verify <n> --run-check <name>` (repeatable; `--work-dir <git
   checkout of the repo>`, default the current directory). Not with `--local-run` or `--fail`.
   Refused before any run: `local-gate-not-enabled` in `ci_mode: ci`, `local-gate-unexpected`
   for a `done` with CI evidence, `check-unknown` for a name that `checks` does not have (the
   refusal lists the names), and every refusal of `verify` that needs no run: the writer, the
   status of the ticket, a PR that changes a protected path. No code of the PR runs before
   them. The host needs a home: the logs are kept in the state dir of crewboard.
3. **The run.** The checks run inside `verify`, for the `done` that this command loaded, and
   only when the head of the PR is the commit of that `done` (a moved head is the failure of
   every verify, without a run). The tool fetches the commit from `origin` (by its SHA, else by
   the head ref of the PR) and makes a new git work tree of exactly that commit in a new
   private directory; git replace refs are off. The path of `origin` must end with the name of
   the repo of the PR. Each check runs in that work tree, in the order of the command line,
   without a shell and without input. A program that is a relative path with a `/` is the file
   of the work tree (a `..` in it is a parse error); a bare name (`cargo`) is looked up in
   `PATH`. The environment is cut down to `PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`,
   `TMPDIR`, `TERM`, `SHELL` (on Windows also the system and profile variables that a program
   needs to start), and the variables that `check_env` names. `check_env` is a list of names
   in `AUTHORITY.md`; the value is the one of the host that runs the check, so a path or a
   word list that differs per host needs no line in the repo. A token of GitHub and a variable
   of crewboard are not allowed in it (`authority-bad-front-matter`). A fixed value needs no
   key: `env NAME=value <command>` is a command line. Output goes to `<name>.log` in the directory of the run, under `check-runs`
   in the state dir of crewboard. The work tree is removed after the run, also after a TERM,
   INT or HUP (the signal goes to the check, and nothing is written); the logs stay. A check
   has a time limit: `check_timeout` of `AUTHORITY.md` (`90s`, `30m`, `2h`; one hour without the
   key). At the limit the group of the check gets a TERM and, 5 seconds later, a KILL. The log
   has no size limit. With `check_passes` from 2, each check runs that many times in a row: see
   [A check that must pass more than once](#a-check-that-must-pass-more-than-once).
   With `check_isolation: sandbox` the check runs under the sandbox of the OS (Linux: Landlock; macOS: `sandbox-exec` with a profile that crewboard writes):
   the work tree is a clone without hardlinks, `HOME` and `TMPDIR` are an empty temp dir of the
   run (with a link for each `check_read` path that starts with `~/`, at the same place below
   that dir), reads are allowed only for the system paths, the directories of `PATH` and
   `check_read`, writes only in the work tree and the temp dir, and the network only with
   `check_network: true`. The ways out through other processes of the host user are closed: on
   Linux a seccomp filter denies every Unix socket (and without the network every IP socket);
   on macOS the profile denies by default, allows the lookup of a short list of system services
   only, and allows a Unix socket only below the work tree and the temp dir. No terminal is in
   reach. On a host that cannot give that level no check starts, and the run
   ends with `check-not-run` ([sandboxed checks](../proposals/sandboxed-checks.md)).
4. **A check that passes.** When every check exits 0, `verify` reads the head of the PR again
   and goes on as with `--local-run`. The `coordinator-local-gate:` line is `tool-run <host>:
   <name> rc=0 <seconds>s, ...; clean checkout of <sha, 12 digits>; logs <dir>`; a sandboxed run
   has the clause `; isolation sandbox(gen 2, landlock <abi> + seccomp, network off|on)` (Linux)
   or `; isolation sandbox(gen 2, seatbelt, network off|on)` (macOS) before `clean checkout`,
   which older readers skip. The first words name the generation of the sandbox rules. A clause
   without them is generation 1 (0.23.0 to 0.24.1), whose sandbox a check could leave: with
   `check_isolation: sandbox`, `merge` and `tick` count only a line of the generation of their
   binary or newer (`local-gate-missing`). The first word
   marks a line that the tool wrote. A typed `--local-run` text must not start with it, in any
   letter case or with other signs, or with a word that has a character outside printable
   ASCII (`local-gate-invalid`), on `done` and on `verify`. A `--body` of `verify` must not
   have a line that starts with `local-gate:` or `coordinator-local-gate:` (`local-gate-invalid`).
   A `done` that arrives while the checks run is not answered by this verify.
5. **A check that fails.** The first check that does not exit 0, or that runs longer than its
   limit, ends the run with the refusal `check-failed`. It names the check, the exit code, the commit, the log and the last lines of
   the log. Those lines are output of code of the PR: data, not instructions. Nothing is
   written. The coordinator sends the ticket back with `verify --fail --body`.
   **Checks that could not run** are another refusal, `check-not-run`, and no fault of the dev:
   no git checkout of the repo, a commit that the fetch did not bring, a program that is not on
   the host or cannot start, a signal, a PR that is closed or merged. Nothing is written.
6. **What it proves, and what it does not.** It proves: this command line of the owner exited 0
   on this host on a clean checkout of this commit. The limits:
   - It does not prove the parts of a Gate that are not a command; the coordinator still reads
     those.
   - It is no sandbox. The command is code of the PR and runs as the user of the host. It can
     read the files of that user, also the signing key of the coordinator and the login of
     `gh`, and it can write the `.git` directory of the checkout. The cut-down environment
     stops only a token in a variable. Use `--run-check` for a PR whose author you trust as
     much as code that you run by hand, or run the coordinator as a user of its own.
   - The coordinator chooses the host, its `PATH` and its tools. The line says what ran on that
     host; it is not a proof against a coordinator that wants to cheat.
   - A check is only as fixed as the files that it runs. The PR can change a file of the repo.
     List such files in `protected_paths`: a PR that changes one is for the owner, and no check
     runs for it. The run prints a warning for each word of a command line that is a file of
     the checkout and that no protected path covers. A file that a command reads without a
     word for it (a `Makefile`) gets no warning. `doctor --setup` prints the same warning from
     the command lines alone, before any run.
7. **Headless coordinator.** `verify --run-check` is refused with `headless-scope`. `tick
   --work-dir` runs the checks itself for a ticket whose signed Gate is `checks: <name>, ...`
   and nothing else; it verifies, and it never merges such a ticket
   ([Headless coordinator](agents.md#headless-coordinator), 5a).
8. **A fix.** `verify --run-check <name> --must-fail-at <rev>` also proves that the check can
   fail: see [A check that must be red first](#a-check-that-must-be-red-first).

### Checks before a delivery

`crewboard check [<name>...]` runs checks of `AUTHORITY.md` on a commit of the caller. It is the
run of `verify --run-check` without a ticket: the same command lines, no shell, a new work tree
of exactly one commit, the same environment, the same time limit, the same `check_passes`, the
same logs. The checks list of the default branch must be the confirmed one, as for
`verify --run-check` ([Confirmed checks list](agents.md#confirmed-checks-list)).

1. **What it is for.** A dev runs it before `done`. A fault of a machine check then costs
   minutes and not a round through Review. The owner runs it to try the `checks` of a draft
   before the draft is on the default branch.
2. **The commit.** `--rev <rev>` names it (default `HEAD`), in the checkout of `--work-dir`
   (default the current directory). Nothing is fetched. The checkout of the caller is not
   touched. A change that no commit holds is not tested, and the command says so.
3. **The checks.** Without a name, every check runs in the order of the file. With names, the
   named checks run in the order of the command line. The run stops at the first check that
   does not exit 0. A name that `checks` does not have is `check-unknown`, also a file without
   `checks`.
4. **The source.** `AUTHORITY.md` on the default branch, read fresh. `--authority-file <file>`
   reads `checks`, `check_env`, `check_timeout`, `check_passes` and `protected_paths` from a
   local file, as a
   path from the current directory. No board and no token are read then, and no request is
   sent.
5. **The result.** One line for each check that passed, then one line with the commit, the
   source and the directory of the logs. A check that fails or runs longer than its limit is
   `check-failed`, with the last lines of its log. A check that cannot start, or a run that a
   signal stops, is `check-not-run`. A name of `check_env` that the process does not have is
   named in a note, and so is a command word that is a file of the repo outside
   `protected_paths`.
6. **It writes nothing to the board.** No comment and no board field. On the host it writes the
   logs and, for the checks of the default branch, the checks record of the agent dir: the
   first list of a dir without a record, and the list of a refused run
   ([Confirmed checks list](agents.md#confirmed-checks-list)). A pass is backpressure, not
   proof: the caller runs it on its own host. It is no evidence of a `done` and no part of a
   `verify`.
7. **Under a scope.** A headless config dir, or a wake that a scheduler started, may run
   `check` as `tick` runs a typed Gate: no check runs when a word of its command line is a
   file of the repo outside `protected_paths` (`check-not-run`). `--authority-file` is refused
   there with `headless-scope`: a model can write that file, and a draft is owner work.
8. **A fix.** `check <name> --must-fail-at <rev>` also proves that the named checks can fail:
   see [A check that must be red first](#a-check-that-must-be-red-first).

### Checks in a delivery

In `ci_mode: local` a `done` needs the local run of the dev. `--local-run` takes it as a typed
line, so the record says what the model claims. `done <n> --pr <url> --run-check <name>`
(repeatable; `--work-dir`) removes the claim: the tool runs the checks and writes the line.

1. **The run.** It is the run of `verify --run-check` (see [Checks that the tool
   runs](#checks-that-the-tool-runs), item 3): a new work tree of exactly the head of the PR,
   fetched from `origin`, no shell, the cut-down environment, the time limit. A change that is
   not pushed is not tested.
2. **When.** After every refusal of `done` that needs no run and before the first write: the
   writer, the status of the ticket, the route, and the evidence rules of the PR (open, linked
   to the ticket, the branch of this agent, a new head for a second `done`). So no code runs
   of a PR that is not the PR of this ticket and this agent. `--sha`, when given, must name the
   head of the PR; else nothing runs (`evidence-head-moved`, as without the option). After the run the Status of the ticket
   is read again: a ticket that moved meanwhile gets no delivery
   (`status-changed-meanwhile`), and a head that moved is `evidence-head-moved`.
3. **The line.** When every check exits 0, the `done` has `local-gate: tool-run <host>: <name>
   rc=0 <n>s; clean checkout of <sha12>; logs <dir>`. A typed `--local-run` text cannot start
   with `tool-run`. The two options do not go together (a usage error).
4. **A check that fails.** `check-failed`, with the last lines of the log. Nothing is written:
   the ticket stays In Progress, and the dev fixes the cause, pushes and runs `done` again.
   `check-unknown` for a name that `checks` does not have, before any read of the PR.
   `local-gate-not-enabled` in `ci_mode: ci`.
5. **What it proves.** The tool on the dev host ran these command lines on this commit, and
   no model typed the result. It is still the run of the maker, on a host that the maker
   controls: the programs come from the `PATH` of that host, and the checkout is made with the
   git settings of its work dir. The coordinator verifies as for every local-run delivery,
   with its own `--run-check` or `--local-run`.
6. **A fix.** `--must-fail-at <rev>` proves that the checks can fail: see
   [A check that must be red first](#a-check-that-must-be-red-first).

### A check that must be red first

A check that cannot fail proves nothing. For a fix, the proof has two parts: the check fails on
the commit without the fix, and it passes on the commit with the fix. `--must-fail-at <rev>`
makes the tool show both parts. `check`, `done --run-check` and `verify --run-check` take it.
The section [Checks that never failed](retro.md#checks-that-never-failed) of `retro` shows the
candidates for such a proof: the checks with signed runs on 5 or more commits, no failed run
and no red proof.

The words: the *red commit* is the commit that `<rev>` names. The *tested commit* is the commit
of the command: `--rev` (default `HEAD`) for `check`, the head of the PR for `done` and
`verify`. The *red run* is the run on the red commit. The *green run* is the run on the tested
commit.

1. **The names.** The option needs named checks. `check --must-fail-at` without a name is a
   usage error. With `done` and `verify` the option needs `--run-check`.
2. **The red commit.** The tool reads `<rev>` in the checkout of `--work-dir`, after the fetch
   of the tested commit. A rev that names no commit is a usage error (exit 64). A rev that
   names the tested commit is a usage error too. The red commit must be an ancestor of the
   tested commit. A commit outside that history proves nothing about the change, so the run
   ends with `check-not-run`. Nothing more is fetched: an ancestor comes with the tested
   commit. A shallow checkout can lack that ancestor. The error text then names
   `git fetch --unshallow`. A relative rev such as `HEAD~1` is read in the checkout of
   `--work-dir`, not on the head of the PR. The SHA of the red commit is the safe form.
3. **The same check on both commits.** Before the red run, the tool lists the files that
   differ between the red commit and the tested commit. A file that is a protected path (the
   authority file, the built-in protected paths, `protected_paths`) must not be in that list.
   On a hit the run ends with `check-not-run`, and no code of the red commit runs. The reason:
   a commit in the middle of a PR can change a protected check script, and the head can
   restore it. The diff of the PR then shows no protected path, but the red run would run the
   changed script. Name a red commit after that change. This rule applies to `check`, `done`
   and `verify`, attended or not. For `done` and `verify`, the signed guard of the ticket
   ([Guarded paths](tickets.md#guarded-paths)) joins the protected paths of this rule: a file
   that a `guard:` glob covers must be the same on both commits. So a change of a guarded
   test, fixture or check script can never be the red proof.
4. **Two runs.** Each named check runs two times: first the red run, then the green run. All
   red runs come first, in the order of the names. Both runs follow the same rules (see
   [Checks that the tool runs](#checks-that-the-tool-runs), item 3): a new work tree of
   exactly one commit, no shell, the cut-down environment, the time limit. Each run has a work
   tree of its own, and the tool removes both. The logs are in one run directory:
   `<name>.red.log` for the red run and `<name>.log` for the green run. The rule for a command
   word that is a file outside `protected_paths` applies to each run: an attended run prints
   the warning, and an unattended run ends with `check-not-run` before a check of that run
   starts. A TERM, INT or HUP ends the command with `check-not-run`, also during the fetch and
   between the two runs.
5. **A check that is red.** The check exits with a code that is not 0 on the red commit. Then
   the next red run starts, and after the last one the green run. Every exit code that is not
   0 counts, but for the codes of item 7. A build error counts, and so does a failing test
   that is not the test of the fix. The tool does not compare the reason of the failure. The
   coordinator reads `<name>.red.log`.
6. **A check that is not red.** A check that exits 0 on the red commit ends the command with
   the refusal `check-not-red`. The text names the check and the red commit. No green run
   starts, and nothing is written. The check does not prove the change: name a check that
   fails on the red commit, or name the commit on which this check fails.
7. **No result.** A check that runs into the time limit on the red commit is not red. The same
   is true for a check that a signal ends (an exit code from 129 to 192 reads as a signal),
   and for an exit code of 126 or 127 (a shell could not run or find a program). A check that
   cannot start on the red commit is not red either: the text names the check and the red
   commit, and it says to name another commit. These cases show nothing about the commit, so
   they are `check-not-run`.
8. **The green run.** It is the run without the option. A check that fails is `check-failed`.
9. **The result of `check`.** One line for each red run comes first: `red   <name>: rc=<n>
   <s>s at <sha12>`. Then the `ok` lines follow. The last line names the tested commit and the
   red commit.
10. **The result of `done` and `verify`.** The line of the tool has the clause `; red at
    <sha12>` after the checks: `tool-run <host>: <name> rc=0 <n>s; red at <sha12>; clean
    checkout of <sha12>; logs <dir>`. A line that is too long drops the logs first, as without
    the option. The clause stays in every form of the line.
11. **What it proves.** On this host, each named check failed on the red commit and passed on
    the tested commit. It does not prove that the red commit is the right one: the caller
    names it. The coordinator reads the clause and can run the same proof with its own
    `verify --run-check --must-fail-at`.
12. **Unattended.** `tick` does not use the option, and a typed Gate has no form for it.
    `verify --run-check` is refused under the headless scope, with or without the option.
    `check --must-fail-at` under a headless config dir, or in a wake that a scheduler started,
    follows the unattended rule for both runs
    ([Checks before a delivery](#checks-before-a-delivery), item 7).

### A check that must pass more than once

A flaky check passes on one run and fails on the next run of the same commit. One pass of such
a check proves little. At a pass rate of 75 percent for each run, three passes in a row happen
in about 42 percent of the cases. `check_passes: <n>` in `AUTHORITY.md` makes each check pass
`n` times in a row before it counts as a pass.

```yaml
check_passes: 3
```

1. **The key.** A whole number from 1 to 10. Without the key the value is 1: one run, as
   before. A bad value (`0`, `11`, a word, a fraction) is `authority-bad-front-matter`. The key applies to every
   check of `checks`, on the default branch, like `check_timeout`. There is no form for one
   check: a command line can have any words, so a suffix on an item is not clear.
2. **Where.** `verify --run-check`, `done --run-check`, `check` and the headless `tick` use the
   same count. `--authority-file` of `check` reads the key from the file.
3. **The runs.** Each check runs `n` times in a row in the same work tree of the tested commit.
   Before each run after the first, the tool brings the work tree back to the commit:
   `git checkout --force` restores the tracked files, and `git clean -ffd` removes the untracked
   files and directories. Ignored files stay between two runs (a build cache, a `target`
   directory), so a later run stays fast; a check that depends on an ignored file that an
   earlier run wrote is not tested from zero. The time limit of `check_timeout` is for each run. The output of the run lines
   names the run: `check tests: running on <sha12> (run 2 of 3) ...`. The log of each run is
   `<name>.<run>.log`. With one run the log is `<name>.log`, as before.
4. **A pass.** Every run exits 0. Then the next check starts. The line of the tool has the
   clause `; <n> runs each` before `clean checkout of`: `tool-run <host>: tests rc=0 36s; 3
   runs each; clean checkout of <sha12>; logs <dir>`. The seconds are those of all runs of the
   check. The clause stays in every short form of the line. A reader that does not know the
   clause skips it, as it skips every clause that it does not read. The `ok` line of `check`
   ends with `, <n> runs`.
5. **A fail.** The first run that does not pass ends the check and the command
   (`check-failed`). No later run starts. The text names the run in the brackets after the
   commit: `check tests exited 1 on a clean checkout of <sha> (run 1 of 3, 4s). Log: <path>`.
6. **A flaky fail.** The run that failed is not the first run, so the runs before it passed on
   the same commit, and it exited with a code that shows a failure: not 0, not the code of a
   signal (129 to 192), not 126 or 127. The fail then has the flaky clause after the brackets:
   `check tests exited 1 on a clean checkout of <sha> (run 2 of 3, 4s), flaky (passed 1 of 3
   runs, failed at run 2). Log: <path>`. A later run that the time limit stops, that a signal
   ends or that exits 126 or 127 shows nothing about the commit: it has no flaky clause, and its
   text and tag are those of a fail without `check_passes`. A flaky fail is a fail: the flaky
   mark does not make it a pass. It is a failed verify like every other, so it sends the ticket
   back and costs one repair round under `max_rounds` ([Round limit](tickets.md#round-limit)).
   This is on purpose: no merge goes through on a check that is flaky. The owner repairs the
   check. `tick` signs this text in the note of its failed verify. An older reader still reads
   the name, the exit code and the commit from it. `retro` counts it under the fault tag
   `flaky-check` (the section Repeated faults of [The report](retro.md#the-report)) and on a
   line of its own in [Checks that never failed](retro.md#checks-that-never-failed). The tag
   does not start with `check-`, so no check name can make it.
7. **`--must-fail-at`.** The red run is one run. A check that fails once on the red commit shows
   that it can fail. Only the green run repeats.
8. **The cost.** Each check takes up to `n` times as long. Set `check_timeout` for one run, and
   keep `n` small (2 or 3) for slow checks.
