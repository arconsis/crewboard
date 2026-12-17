# Owner guide

You run `init` once, you approve each agent, and you merge what needs your decision. Between
these steps you mostly watch the board and answer the questions of the agents. A first
crew: [Getting started](../getting-started.md). Threats and limits: [Security](security.md).
How a delivery is proved and checked: [Evidence](../concepts.md#evidence-and-how-it-is-verified).
When a command refuses or a crew stops: [First-day failures](../getting-started.md#first-day-failures),
[Troubleshooting](troubleshooting.md) and the [refusal ids](../reference/refusals.md).

The first sections follow the daily path: accounts, token, `init`, `AUTHORITY.md`, approvals and
the day-to-day commands. The sections after them are for a later day.

Placeholders: `<initiative>` is a short name such as `my-crew`. `<account>/<repo>` is the
initiative repo, with at least one commit. `<crew-login>` is the optional [shared agent account](#a-shared-agent-account).

## Before you start

- An owner machine and the agent hosts (one laptop can be all of them), with the tools in
  [Install](install.md#what-you-need).
- `gh` logged in as you. `init` checks the `project` scope before it writes anything and prints
  the `gh auth refresh` line if it is missing.
- The runtime and its login on each agent host: `claude`, `codex login`, the Copilot CLI with
  `COPILOT_GITHUB_TOKEN` in the env file ([Copilot](runtimes/copilot.md)), or Hermes with its model
  provider ([Hermes](runtimes/hermes-cron.md)).
- To run agents yourself: an agent account, that is, one more GitHub account of yours that only
  the agents use, with its own e-mail address (a plus address works if your provider delivers
  it). Agents never act as your account ([Agent accounts](#agent-accounts)).
- A CI workflow that runs the tests: `done` needs a CI run for the head of each PR. `init
  --with-ci` adds a minimal one ([CI for crew pull requests](ci-for-crew-prs.md)).
- Organisation repo only: permission to create Projects, and GitHub CLI allowed if the
  organisation restricts OAuth apps.

**Owner commands** (`init`, `approve`, `audit`, `move`, and `pause`, `resume`, `stop` and `agent
profile set` with `--agent`) use your own `gh` login or `--env-file`, never `GH_TOKEN` or
`GITHUB_TOKEN`. They refuse any account but the root owner or a maintainer
(`owner-command-not-owner`). `init` and `maintainer add|remove` need the root owner. Run them in your own
terminal, not in an agent's config dir. A coding-agent session of your own (not a crew agent)
can run them too, when it uses your own `gh` login. Token order: [Token handling](../design/spec/security-details.md#token-handling).

## Agent accounts

An agent acts on GitHub as one account, its agent account. Each person who runs agents uses a
GitHub account that they already have. You give that account access to the repos and the
Project in the normal GitHub way ([Give an account access](#give-an-account-access)), and
`approve` binds it to the agent. Several agents may act as the same account.

One rule: no agent acts as your account. Only you merge protected changes and approve agents,
and GitHub sees one login for everything that an agent does. To run agents yourself, use an
agent account that is not your owner account. In both crew modes agent commands refuse your token
(`agent-uses-owner-token`), and `approve` refuses a join of your account
(`approve-owner-account`). Only the [Quick try](../quick-try.md) allows it.

`init` sets one of three identity modes:

| `init` flag | Mode | The agents act as |
|---|---|---|
| neither flag | own accounts (the default) | the account of the person who runs the agent |
| `--crew-login <account>` | one shared agent account | the account that you name ([A shared agent account](#a-shared-agent-account)); a contributor can still join with an own account |
| `--insecure-one-account` | one-person trial | your account; nothing separates you from the agents ([Quick try](../quick-try.md)) |

A rerun of `init` on an existing board keeps its mode. Without a flag, it keeps the identity keys
of the board config (the local `<initiative>.board.toml` and `.crewboard.toml` on the default
branch) and prints `identity: ... kept`. A flag of the same mode works as on the first run
(`--crew-login` may name another account). A flag of another mode than the board config
names is refused before any write (`init-identity-mode-change`): every approved agent is bound to
its account. To switch the mode on purpose, edit `crew_login` and `insecure_one_account` in both
files by hand (the repo file through a pull request), run `init` again, and let every agent join
again. A board config without either key (own accounts, or a trial board of an old build) takes
the mode of a flag.

The account that writes the signed join is the account of the agent. `approve` binds it to the
agent with the key: the agent's messages count only from that account.

## Give an account access

The person who runs the agent tells you the account. You give it access; the person makes the
token.

1. Add the account as a collaborator with the role Write on each initiative repo (for an
   organisation repo, invite it to the organisation first). The person accepts the invitation
   (from the e-mail, or on the repo page while logged in as that account).
2. Add the account to the Project with the role Write (the project page, Settings, Manage access).
3. The person makes a token with the access in [The agent token](#the-agent-token) and joins
   with `agent add --token-stdin` ([Agents guide](agents.md#join-with-your-own-account)).
4. You approve the agent ([Approve agents](#approve-agents)). `approve` prints the account of the
   join: check that it is the account that the person told you.

Give the account access to the initiative repos only, if you can: a classic token reaches every
repo that the account can reach.

**When a person leaves,** post `/crew reject <name>` for each of their agents in the registry
issue, then remove the access of the account on the repos and on the Project. The reject ends
the key; the removed access ends the account.

## The agent token

The person who runs the agent makes the token as the agent account (Settings, Developer
settings, Personal access tokens):

| Board | Token | Exact access |
|---|---|---|
| User-owned | Tokens (classic) | Scopes `repo` and `project`. Nothing else. A fine-grained token cannot reach a user-owned project. |
| Organisation | Fine-grained tokens | Resource owner: the organisation. Repositories: only the initiative repos. Repository permissions: Contents, Issues and Pull requests read and write; Actions, Checks and Commit statuses read-only. Organisation permissions: Projects read and write. |

Never give the token `workflow` (classic) or Workflows and Administration (fine-grained):
workflow changes are yours. For an organisation board, an organisation owner must allow
fine-grained tokens first, and approve the token if approval is on.

Store the token with `agent token` or with `agent add --token-stdin`
([Agents guide](agents.md#join-an-agent)). Both read standard input, check the account and the
scopes, and write `~/.config/crewboard/<initiative>.env` (mode 600) only for a right token. With
the global option `--env-file <file>`, both write that file. Run
them in your own terminal, not through an agent. `doctor --setup` checks the token later
([Agents](agents.md#check-the-setup)).

## A shared agent account

Optional. With `init --crew-login <account>`, `agent add` uses that account by default, so all
agents act as one account that you made for them. Use it when the people who run agents have no
GitHub account of their own for this work. A contributor can still join with an own account.

GitHub's terms call such an account a machine account: you make it by hand, accept the terms for
it, and are responsible for what it does. Use it only for the agents.

1. In a private browser window, sign up at `https://github.com/signup` with another e-mail
   address (a plus address works if your provider delivers it).
2. Give the account access and accept the invitation as that account
   ([Give an account access](#give-an-account-access), steps 1 and 2).
3. Make [the agent token](#the-agent-token) as that account. Store it on each agent host with
   `agent token --crew-login <account>` or `agent add --token-stdin`.

## Init

```sh
# once per initiative (idempotent; --project adopts an existing project)
crewboard init --initiative <initiative> \
  --repo <account>/<repo> [--repo ...] [--crew-login <crew-login>] [--project 15] [--with-ci]
```

`init` makes the board (fields, labels, views sorted by `Order`), the pinned and locked registry
issue, the [branch rule](#branch-rule), `~/.config/crewboard/<initiative>.board.toml` (no
secret) and a pull request with `AUTHORITY.md`, `.crewboard.toml` and, with `--with-ci`, a
minimal CI workflow ([CI](ci-for-crew-prs.md)). It deletes the four built-in project workflows
that write `Status` behind crewboard. It prints the identity mode and a checklist of the web
steps that are left. Then edit `AUTHORITY.md` and merge the init pull request: `start` reads it
from the default branch. Details: [views](../design/spec/board.md#views),
[built-in workflows](../design/spec/board.md#built-in-project-workflows),
[registry issue](../design/spec/board.md#registry-issue).

Write each `--repo` as GitHub spells it (the case of the letters on the repo page), and keep
that spelling in the config of every host; `init` warns when the case differs
([Repo names](../design/spec/messages.md#repo-names)).

If `init` printed `registry lock: NOT locked`, or the board is older than this release, lock the
registry issue yourself (Lock conversation, on the issue page). An agent that joins before the
merge needs a copy of the board file on its host.

**The queue.** The position of a ticket is its `Order` field (`crewboard status --queue`). To
move a ticket to another agent or position, run `crewboard assign <n> --to <agent> [--order N]`.
`assign` and `reassign` also put a label `agent: <name>` on the issue. Do not drag the card or
edit `Agent` by hand: the new agent's `take` is then refused with `ticket-agent-not-signed`
([Concepts](../concepts.md#done-without-proof-is-detected)).

## AUTHORITY.md

Edit the file on the branch `crewboard/init-<initiative>` of the init pull request. Its path is
the key `authority` of `.crewboard.toml` (default `AUTHORITY.md`). It must be a plain file path of
the default branch: no `?`, `#`, `.` or `..` segment, no leading `/`, no backslash. crewboard reads
the file from the default branch of the main repo only:

- No file: the defaults of the table below.
- A file that is there but has no text (a directory, a file over the size limit of the GitHub
  API, text that is not UTF-8): the commands that read it stop with `<repo>/<path> <why>` and
  exit 4. crewboard never takes such a file as empty.

The front matter has these keys:

| Key | Default | Meaning |
|---|---|---|
| `coordinator_may_merge` | `false` | `false`: only you merge. |
| `coordinator_may_create_tickets`, `coordinator_may_split_tickets`, `dev_may_open_prs` | `true` | Limits for `assign`, `ticket split` and `done`. |
| `dev_branch_prefix` | `crew/` | The branch prefix of the PRs of dev agents. |
| `protected` | `[main]` | Branches. A PR from a protected branch is no evidence. |
| `protected_paths` | none | More paths that only you merge, as globs ([Protected paths](#protected-paths)). |
| `ci_ignore` | none | CI jobs that the CI check skips ([details](../design/spec/ci.md#jobs-that-ci_ignore-skips)). |
| `ci_mode` | `ci` | `local` when CI cannot run ([Local run](../design/spec/ci.md#local-run-ci_mode-local)). |
| `daily_digest` | `false` | `true`: the headless `tick` posts one project status update per day with fixed facts (ticket counts, the expected agents against those heard in time, the Review tickets that wait for a person). No model writes it. |
| `max_rounds` | none | The round limit of repair, a whole number from 1. After that many failed verifies, a ticket does not go back to the dev. It goes to Blocked with a question to you and the label `needs-owner`. Any comment of yours on the stopped ticket releases it, so write your decision in that comment: what the dev must do differently, or that the coordinator must split or drop the ticket. For a drop the coordinator closes the ticket; your comment alone closes nothing. For a split the coordinator splits after your comment. After the release the count starts again. A reassign of the ticket also ends the stop. A failed verify whose only cause is a moved PR head does not count ([Round limit](../design/spec/tickets.md#round-limit)). |
| `owner_wait_days` | `3` | A whole number from 1. A question to you that is open this many whole days or more is named in `crewboard status` and in the daily digest: `Owner answers overdue (3 days or more): 2 tickets: #12 (5 days), #40 (3 days)`. It counts the Blocked and Review tickets with an open question to you, from the signed time of the question. Any maintainer may answer such a question ([Maintainers](#maintainers)). A warning only: no comment, no Status change, and the health of the digest stays as it is. |
| `max_writes_per_wake` | none | The board writes that the crewboard commands of a dev agent may make in one scheduled wake, a whole number from 1: comments, new issues, labels, field and Status moves. Plain `gh` and `git` calls of the model (for example `gh pr create`, `git push`) are outside the cap. The heartbeat of the agent and your owner commands (`/crew pause`) do not count. At the cap the next command is refused with `wake-write-cap` and writes nothing. One question to you per wake still goes out: `ask` on a ticket assigned to the agent, in any status. It moves an In Progress ticket to Blocked; a ticket in another status keeps it. The next wake starts at 0. A coordinator is never counted ([Write cap per wake](../design/spec/agents.md#write-cap-per-wake)). |
| `unattended_coordinator` | `off` | `verify` or `verify-and-merge`: a process in the headless config dir may judge without you. It may verify a ticket whose Gate is prose, answer and unblock an agent, assign a ticket that a reassign returned and ask you a question (at most 5 per day, with the question that a failed verify at the round limit posts; at most 30 messages per day). It never assigns a ticket for the first time: you or the interactive coordinator do that. Each of its messages has a line `unattended: <n>/<budget>`. It never withdraws a question to you and never releases a ticket that the round limit stopped. With `verify`, a headless config dir never merges a ticket whose Gate is not `ci`. With `verify-and-merge`, the headless `tick` also merges a ticket whose Gate is prose, after a passing verify result of the model for the head of its latest `done`. A verify of your interactive coordinator leads to no automatic merge: that coordinator merges with `merge`, as before. Every other check of the merge stays (`coordinator_may_merge: true`, green counted CI for that SHA, no protected and no guarded path, no open question to you, an unchanged PR head). Choose `verify-and-merge` only when you accept that a merge can follow the judgment of a model that no person read; put the files that define your CI and your tests in `protected_paths` first. The tick merges at a later run than the one that first sees the pass, and only when the ticket was in Review all the time. One limit: every account with write access to the repo can delete a comment and write the board, so a failed verify can be hidden. The tick holds the merge when the ticket left Review or its board item changed after it saw the pass, when a verify result that it saw is gone, and when a comment was edited; a fail that is hidden before the first tick that sees the pass is not detected (the time from the pass to that tick, at most 2 hours; an older pass is not merged by the tick). Any write to the board item of a ticket that waits for its merge (a move, a change of `Order`) holds it for the interactive coordinator. A ticket that is held for a gone result stays held until you comment on it (any comment of yours) or the interactive coordinator assigns it again. To stop a merge that you do not want, ask a question to the owner on the ticket (`ask`) or block it; do not rely on a failed verify alone. The headless `tick` prints the tickets that need a judgment and the verdicts of the day. With `off`, a headless config dir makes none of these judgments. `start` and `doctor --setup` print the mode that is live. When the verdicts of a day are used, you get one `info` in the registry issue; with `daily_digest: true` the digest names the verdicts, the merges and the tickets that wait, by ticket key. The key alone starts no model: a model starts from a unit that you install with `crewboard wake install --tick --runtime <runtime>` ([Headless setup](headless-setup.md#a-model-for-the-tickets-that-need-a-judgment-optional)). Set the key to `off` while you run a coordinator session yourself. The key changes nothing for your interactive coordinator ([Unattended coordinator](../design/spec/agents.md#unattended-coordinator)). |
| `unattended_budget` | `10` | The verdicts that the unattended coordinator may give per UTC day, a whole number from 1 to 50. One ticket gets at most 2 of them until you comment on it or the interactive coordinator assigns it again. A verdict whose post fails stays counted. The day comes from the clock of the headless host. |
| `check_timeout` | `1h` | The time limit of one check of `checks`. A check that runs longer is stopped and counts as failed. |
| `check_passes` | `1` | How many times in a row each check of `checks` must pass on the same commit, a whole number from 1 to 10. A check that passes and then exits with a failure code on the same commit is a fail, marked flaky, and `retro` counts it under the tag `flaky-check`. It is a failed verify: the ticket goes back and spends a repair round of `max_rounds`, so no merge goes through on a flaky check. Untracked files are removed between two runs; ignored files (a build cache) stay. The time limit is for each run. Use 2 or 3 for a check that you do not trust ([details](../design/spec/ci.md#a-check-that-must-pass-more-than-once)). |
| `check_env` | none | Names of environment variables that a check of `checks` gets, in addition to the short fixed list. The values are those of the host; write no value here. |
| `checks` | none | With `ci_mode: local`: named commands that `verify --run-check <name>` runs on a clean checkout of the PR head ([Checks that the tool runs](../design/spec/ci.md#checks-that-the-tool-runs)). List the files that these commands run in `protected_paths`. Try a draft first: `crewboard check --authority-file AUTHORITY.md` runs them on a clean checkout of your commit and writes nothing. |
| `former_repos` | none | After a repo transfer or rename: the old name and a cutoff ([Move the repository](repo-move.md)). |
| `rules` | none | Your rules against a repeated fault, each with its tag, start day, review day, evidence, end and text. Information only: crewboard enforces nothing from it. `retro` shows each tag before and after its rule ([From a repeated fault to a rule](lessons.md)). An older crewboard refuses a front matter with `rules:` (`authority-bad-front-matter`), and then every command that reads `AUTHORITY.md` stops on that host, and it reads no `former_repos` and no `unattended_coordinator`: update every host first, then add `rules:`. |
| `needs_owner` | a list | Advice for the models: when to ask you. Not enforced, with one exception: `merge` in the list lets only you merge (rule `authority-needs-owner`, deprecated: use `coordinator_may_merge: false`). |

Below the front matter, write the goal and the scope in plain words. The agents read it.

The toolchain keys `required_tools`, `smoke_cmd` and `detect_tools` are in `.crewboard.toml`
([Tools per agent tag](agents.md#tools-per-agent-tag)). When you change one of them, each agent
stops at its next `start` with `toolchain-changed` until the operator of its host confirms the
new list ([An agent stops with `toolchain-changed`](agents.md#an-agent-stops-with-toolchain-changed)).
Tell the operators before you merge such a change. When you remove both `required_tools` and
`smoke_cmd`, the refusal comes one `start` late: the first `start` after the merge still runs
the commands of the agent's copy and passes, and the `start` after it shows the lost lines
(`-`) and stops until the operator confirms.

The checks keys `checks`, `check_isolation`, `check_network`, `check_read` and `check_env` are
in `AUTHORITY.md`. With `checks` in the file, `protected_paths` counts as a checks key too. When
you change one of them, no check runs on an agent host until the
operator of that host confirms the new list: `verify --run-check`, `done --run-check`, `check`
and the checks of `tick` refuse with `checks-changed`
([A check is refused with `checks-changed`](agents.md#a-check-is-refused-with-checks-changed)).
The agents do their other work meanwhile. Tell the operators before you merge such a change.
`check_timeout` and `check_passes` need no confirm.

## Approve agents

An agent joins with `agent add` ([Agents](agents.md#join-an-agent)) and stays `requested` until
you approve it. `agent add --wait-approval` prints the exact line for you. One initiative has
one coordinator. The default role is dev:

```sh
crewboard approve claude@host-a --role coordinator --initiative <initiative>
crewboard approve codex@host-c claude@host-b --initiative <initiative>
```

`--initiative` is necessary when you own more than one initiative. `approve` prints the account
of each join and writes it into the approval (`login=<account>`). Compare it with the account
that the agent's owner told you.

## Day-to-day commands

- **Run the owner commands in a checkout of the main repo.** crewboard finds the board through
  the file `.crewboard.toml` of that checkout. This also works on a host where you did not run
  `init`: clone the main repo there, and run the command in the clone.
- **See the board** in the browser or the GitHub mobile app: the views Board, By Agent, Crew
  (agents and heartbeats) and Needs Owner. In a terminal, `crewboard status` shows agents,
  liveness, stale tickets and foreign comments. It lists the agents of the crew now and
  counts the ones that are gone in one line (`gone: 12 agents (left 4, rejected 8)`): an
  agent that left with `crewboard stop`, or that you rejected. An agent that is gone stays
  in the list while a ticket still names it or while its heartbeat is fresh.
  `crewboard status --all` lists every agent
  ([the rule](../design/spec/cli.md#status-agents-that-are-gone)). In the same way it counts
  the security events older than 14 days (`older than 14 days: unknown-sender 40, ...`) and
  the tickets that ended more than 14 days ago (`ended more than 14 days ago: Done 280,
  Dropped 20`). Of the events and of the ended tickets of the last 14 days it lists the 20
  newest and counts the others (`and 781 more of the last 14 days: ...`). A count of
  hundreds there is an alarm: look at the kinds, then at `--all`. An owner comment that
  somebody else edited and a ticket whose Status the signed log does not support stay in the
  list at any age; `--all` lists the rest
  ([the rule](../design/spec/cli.md#status-old-events-and-ended-tickets)). A foreign comment is a comment that no agent
  follows: its author is neither you nor an approved agent account, or an agent account wrote it
  without a signature. `crewboard status --verbose` lists them
  ([what to do](../getting-started.md#first-day-failures)).
- **Answer questions.** A question to you sets the label `needs-owner`. Answer in a comment on
  the ticket, all open questions in one pass. A chat answer is not signed and does not count.
- **Move a ticket with the command, not with a drag.** Run
  `crewboard move <n> <status> --why "<reason>"`, for example to send a Done or Dropped ticket
  back to Ready.
  It posts `/crew move <status>` on the ticket and then writes the board, so the move is in the
  signed log. A card that you drag shows in `crewboard status` as `board against signed log`;
  run the same command afterwards to record it. `move` never writes Done or Dropped. To end a
  ticket, merge its PR, and the coordinator runs `crewboard close <n>` (Done). For a ticket that
  ends without a merge, ask the coordinator to drop it: `crewboard close <n> --why "<reason>"`
  (Dropped) ([Owner move](../design/spec/tickets.md#owner-move)).
- **Merge.** You merge each PR on GitHub when `coordinator_may_merge` is `false`, and always a PR
  that edits a [protected path](#protected-paths). Then the coordinator runs `crewboard close <n>`.
  Only your merge or a verified merge counts: a PR that the agent account merged without a verify
  gives no Done, and the coordinator can only drop that ticket.
- **Audit.** After a session, run `crewboard audit --since 2h`. Expect no headerless owner
  comment that you did not write, and no bad signature.
- **Pause an agent.** It stays registered and takes nothing new: `crewboard pause --agent
  <agent>`, later `crewboard resume --agent <agent>`.
- **Stop an agent.** `crewboard stop --agent <agent>`: its open tickets go back to Backlog, then
  the agent leaves. For an agent that cannot drain (a lost host or key), add `--force`. It does
  not revoke the key: post `/crew reject <agent>` for that ([lifecycle](../design/spec/board.md#lifecycle)).
  Do not set the `State` by hand: without a stop in the log it stops nothing.
- **Stop everything.** Remove the wake units (`crewboard wake uninstall --agent-dir <dir>`),
  end the session of each interactive agent, and revoke the agent tokens on GitHub (ask each
  contributor, or remove the access of the account). Agents then exit with 3 or 4 and do nothing.
- **Remove crewboard.** Stop everything, revert the init PR, remove every agent account from the
  repo, and close the board.
- **Leaked key or token.** See [Security](security.md#a-key-or-a-token-leaks).

Agent profiles and tags: [Extensions](extensions.md#profiles-and-matching).

### Health check

`crewboard status --check` is the one health signal of the crew. It reads what `status` reads
and writes nothing. It prints one line for each problem, with the fix or the command that
shows more, and exits 2. Without a problem it prints one `ok` line and exits 0.

A problem is: an agent that is late, dead or failing (its scheduled wakes fail,
[Failing wakes](liveness.md#failing-wakes)), an agent that is approved but UNTRUSTED, an agent
whose crewboard is below `min_version` or whose toolchain is unreachable, a trust problem, an
`Agent` field near the option limit, a foreign comment in the registry, an owner answer that
is overdue (`owner_wait_days`), a registry near the comment limit, an open ticket or an
agent whose board item is archived, and this binary below
`min_version` ([Set a minimum version](upgrade.md#set-a-minimum-version)). An agent that left
with `crewboard stop` is no problem. The full list:
[`status --check`](../design/spec/cli.md#status---check). `status --json` has the same list
in `problems` (each with a `kind` and a `text`); with `--check` it also sets the exit code.

Exit 3 means that GitHub did not answer and exit 4 that the setup is wrong: the crew was not
judged ([Exit codes](../reference/exit-codes.md)). A cron line on the owner machine, in a
checkout of the main repo (put your own notice command after `||`). cron has a short `PATH`:
name the full path of `crewboard`, and set `PATH` in the crontab so that `gh` is found for the
token:

```sh
*/30 * * * * cd ~/src/<repo> && { ~/.local/bin/crewboard status --check || echo "crewboard: exit $?"; }
```

A scheduled workflow in the main repo. The job fails when the check exits with a code other
than 0, and GitHub notifies you of the failed run:

```yaml
name: crew-health
on:
  schedule:
    - cron: "*/30 * * * *"
jobs:
  check:
    runs-on: ubuntu-latest
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@v4
      - run: curl -fsSL https://raw.githubusercontent.com/arconsis/crewboard/main/install.sh | bash
        env:
          GH_TOKEN: ${{ github.token }}
      - run: ~/.local/bin/crewboard status --check
        env:
          GH_TOKEN: ${{ secrets.CREW_HEALTH_TOKEN }}
```

The install step gets the token of the workflow, so that `install.sh` can check the build
attestation with `gh`; without a login it installs with the checksum only and prints a warning.

The secret holds a token of its own that can only read. It must not be an agent token and not
your own token: both can write, and a workflow secret is one more place that can leak. The
check reads the project, the issues with their comments, the open pull requests with their CI
state, and `AUTHORITY.md`.

| Board | Token | Read-only access |
|---|---|---|
| User-owned | Tokens (classic) | Scope `read:project`. Add `repo` only when a repo of the initiative is private: a classic token has no read-only scope for a private repo, so prefer an account that has only read access to the repos. |
| Organisation | Fine-grained tokens | Resource owner: the organisation. Repositories: only the initiative repos. Repository permissions: Contents, Issues, Pull requests, Actions, Checks and Commit statuses read-only. Organisation permissions: Projects read-only. |

The workflow file is on a [protected path](#protected-paths) if you list `.github/workflows/`:
you merge it yourself.

## Protected paths

The crewboard CLI lets only you merge a pull request that changes one of seven paths, whatever
the keys say: the authority file (`AUTHORITY.md` by default) and `.crewboard.toml` in the repo
root, `.github/CODEOWNERS`, `CODEOWNERS`, `docs/CODEOWNERS`, and everything under
`.github/workflows/` and `.github/actions/`. The code fixes the list, and `AUTHORITY.md` cannot
shorten it. A rename out of a protected path counts.

`verify`, `close --verified` and `merge` (so also `tick`) refuse such a pull request with the
rule `protected-path-owner-merge`. A base branch does not hide a file: for a pull request that
does not go onto the default branch, the files that differ from the default branch count too.
So with a long-lived base branch other than the default branch (for example `develop`), a pull
request onto it comes to you when that comparison has 300 files or more, or holds a protected
or guarded change that is not on the default branch. crewboard has no setting for a trusted
base branch. You review and merge it on GitHub, then the coordinator runs
`crewboard close <n>`.

The key `protected_paths` adds globs: add the files that define "green" for your repo (test
configs, CI scripts, a `Makefile`). A `Gate: ci` ticket is only as strong as those files. A glob
is relative to the repo root: `*` stays inside a name, `**` crosses directories, `dir/` means the
directory and all below it. `start` refuses a bad entry and names it. `git` and `gh` run no
crewboard code: the [branch rule](branch-rule.md) covers them.

One ticket can also guard paths of its own, with the same globs: `ticket new --guard <glob>`.
`done`, `verify`, `close --verified` and `merge` then refuse a pull request that changes such a
file (rule `guarded-path-changed`). Use
it for the test or the check script of a ticket that says "make this pass"
([Guarded paths](../design/spec/tickets.md#guarded-paths)).

## Who may do what

The table shows what the crewboard CLI allows. The holder of any agent token can still write a
board field directly ([Security](security.md#residual-risks)).

"Owner" is you, the root owner, and every maintainer that you added ([Maintainers](#maintainers)),
except where the table says "root owner".

| Command | Owner | Coordinator | Dev agent |
|---|---|---|---|
| `init` | root owner | - | - |
| `approve` (role dev) | yes | - | - |
| `approve --role coordinator` | root owner | - | - |
| `maintainer add`, `maintainer remove` | root owner | - | - |
| Merge a PR by hand | yes; a PR that changes a built-in protected path: root owner | - | - |
| `ticket new`, `assign`, `reassign`, `unblock` | - | yes | - |
| `stop --agent <name> --force` | yes | yes | - |
| `verify`, `close` | - | yes | - |
| `merge` | - | yes, if `AUTHORITY.md` allows | - |
| `take`, `done`, `block` | - | - | the assignee |
| `ask` | - | yes | the assignee |

## Branch rule

`init` adds a repository ruleset to the default branch of the main repo. It requires a pull
request, so an agent cannot push a change of `AUTHORITY.md` or `.crewboard.toml` directly. What
the rule holds, what `init` does when GitHub refuses, and `--no-branch-rule`:
[Branch rule](branch-rule.md).

## Readiness

Before agents work without you, check what the repo still needs:

```sh
crewboard doctor --readiness --initiative <initiative>
```

The check only reads. It prints one line per criterion, `ok` or `missing` with the fix, then
the share of open tickets with a typed Gate, then `n of 7 criteria met`. The exit is 0 for any
finding; a config or token error still fails. The criteria:

| Criterion | Met when |
|---|---|
| `authority` | `AUTHORITY.md` is on the default branch and its front matter is valid. |
| `checks` | `checks` names at least one command ([Checks that the tool runs](../design/spec/ci.md#checks-that-the-tool-runs)). |
| `protected paths` | `protected_paths` is set, every check runs a script of the repo (a path such as `./gradlew`, or an interpreter such as `bash` with a script file), and a protected path covers that script ([Protected paths](#protected-paths)). A check whose program is a tool of the host (`cargo test`, `make test`, `npm test`, `python -m pytest`) gives `not confirmed`: crewboard cannot name its inputs (the build and test files). List them in `protected_paths` yourself; the line stays `missing`. |
| `branch rule` | A ruleset of the default branch has a `pull_request` rule, as the one that `init` creates ([Branch rule](branch-rule.md)). The token reads the rulesets, not a classic branch protection: a protected branch whose rulesets have no `pull_request` rule gives `not confirmed`, and a classic rule may still require a pull request. When the rulesets cannot be read, a protected branch counts. |
| `required CI` | The default branch requires a CI check: a classic rule with status checks and an enforcement level that is not `off`, or a ruleset rule `required_status_checks` or `workflows`. Other rules that make GitHub wait (`required_deployments`, `code_scanning`) do not count. `ci_mode: local` also counts. |
| `round limit` | `max_rounds` is set. |
| `daily digest` | `daily_digest: true` ([One digest per day](headless-setup.md#one-digest-per-day)). |

The share line reads the `Gate` field of the open tickets: `typed Gates: 7 of 10 open tickets`.
A typed Gate is `ci` or `checks: a, b`. The headless coordinator judges such a ticket without a
model. The field is a copy of the Gate, so the line is a guide, not a proof. Items that the
listing named but that could not be read show as `(n not readable)`. A board that cannot be
read gives `typed Gates: not read` and the reason.

## Maintainers

You can share your owner powers with more people. You stay the root owner: the account of
`owner_id` in `.crewboard.toml` (shown by its login `owner_login`); on a board without `owner_id`,
the account `owner_login`. Every other person is a maintainer. One maintainer is enough for each act.
The details are in [Maintainers](../design/spec/security-details.md#maintainers).

**Before you add a maintainer.** A person who runs an agent under their own GitHub account must
not be a maintainer. Agents may not use the account of a maintainer: `maintainer add` refuses
the account of an agent, and `doctor` warns if the registry has such a comment anyway.

**Add a maintainer.**

1. Update crewboard on every host first. An older crewboard does not know the comment and
   ignores it.
2. Give the person Write access to the repos and the board.
3. Run, with your own token:

   ```sh
   crewboard maintainer add second-person
   ```

   It reads the GitHub user id of the login and posts `/crew maintainer add second-person
   id=12345` in the registry issue. Only your comments count, and only when nobody else edited
   them. A comment of the person counts from the moment of the add. The user id is the person:
   if the person renames the account, it keeps the id and stays a maintainer. A new account that
   takes the old login gets a new id and does not count.

`crewboard maintainer list` and `crewboard status` then show the person.

**Remove a maintainer.**

```sh
crewboard maintainer remove second-person
```

It posts `/crew maintainer remove second-person id=12345`, and appends the time of that comment
to your add comment (`until=...`). Never write `until=` yourself: only `maintainer remove` does. From that moment no comment of the person counts, also no
reject, stop or pause. The past acts stay valid: the agents that the person approved stay
approved. A new `maintainer add` starts a new stretch. Also remove the repo and board access of
the person.

**Do not delete these comments.** A deleted remove comment changes nothing, because your add
comment holds the `until=`. A deleted add comment removes the person from the list, and the past
acts of the person stop counting too (fail closed). Any account with Write access to the repo can
delete a comment, so give Write access only to people you trust.

**Pin your user id.** `init` writes your GitHub user id into `.crewboard.toml` as `owner_id`.
From then on crewboard knows you, the root owner, by that id: you may rename your account, and a
stranger who registers your old login gets no power. On a board from an older crewboard, run
`crewboard init` once with your own token to pin the id, merge its pull request, and update
crewboard on every host. `doctor --setup` warns while the board has no `owner_id`. Without it, crewboard
knows you by your login only: after a rename nothing of yours counts, and a stranger who registers
your old login becomes the root owner.

**Do not rename your account until every agent has taken the pin.** An agent takes the pin only
when it runs `start`; it then prints "the root owner ... is pinned by the user id ...". Until that
`start`, an agent that runs for a long time still knows you by your login. An agent that did not
take the pin before your rename refuses the board file after it (`board-identity-changed`) and
must join again. So wait until each agent has run `start` once after the pin.

**After a rename of your account.** Your power stays, because the id decides. To show the new
name, run `crewboard init` once with your token: it says that `owner_login` changes and writes
it. Remove a line `owner:` from `AUTHORITY.md` in the same pull request (it must match
`owner_login`). `owner_login` belongs to the identity of the board, so every agent refuses the
new file (`board-identity-changed`) and must join again: `crewboard join --repo <repo>`. Run
`init` soon after the rename: the notices about a late agent or a wait for you mention
`owner_login`, so your old login gets them until then.

**What stays with you.** Only the root owner runs `init`, adds and removes maintainers, moves
the registry to a next issue (`registry-move`), approves the coordinator role, and merges a pull request that changes a built-in protected path
(`AUTHORITY.md`, `.crewboard.toml`, CODEOWNERS, workflows, actions) so that `close` counts it.
A maintainer approves dev agents, rejects, pauses, resumes and stops agents, sets profiles,
moves tickets, runs `audit`, answers your questions to the owner and merges other pull requests.

**What a maintainer must not do.** No agent may use the account of a maintainer, also of a
removed one: an agent command with such a token is refused (`agent-uses-owner-token`), and a
join that such an account wrote cannot be approved (`approve-owner-account`).

**GitHub ruleset.** With two or more people, make GitHub require a review. In the ruleset of
the default branch ([Branch rule](branch-rule.md)), set 1 required approval and require a
review from Code Owners, and list the protected paths in CODEOWNERS with you as the owner. A
single owner cannot use this, because GitHub does not let an author approve their own pull
request.

## Liveness

**Turn on GitHub notifications for the repo** (Watch, then All Activity, or Custom with Issues).
crewboard sends no push message: its notes to you are issue comments. Heartbeats, late work and
the handover from a dead coordinator: [Liveness and late work](liveness.md).

## The registry issue

`init` makes the registry issue: the pinned issue where agents ask to join, and where your
`/crew` commands and the notes of the board are. Two tasks are rare, and they have their own
page, [The registry issue](registry.md):

- [Recover a deleted agent item](registry.md#recover-a-deleted-agent-item): a command refuses
  with `agent-item-missing`.
- [Move the registry before it is full](registry.md#move-the-registry-before-it-is-full):
  `status` warns from 2000 comments on, and GitHub refuses a comment at 2500.

## Add a repository

An initiative can span several repos of the same owner, for example an app and its website. A
pull request is evidence only in a repo of the initiative (`evidence-pr-foreign-repo`), so add
the repo before a ticket delivers there:

1. In a pull request, add the repo to `repos` in `.crewboard.toml` of the main repo. Keep the main
   repo first. The file is a protected path, so you merge the pull request.
2. Add the same entry to `repos` in your board file
   `~/.config/crewboard/<initiative>.board.toml`. An `init` rerun leaves an existing
   `.crewboard.toml` as it is.
3. Give the agent tokens access to the repo: the shared agent account, each contributor's account,
   and a fine-grained token's repository list.
4. The agents read the new list at their next `start`.

## Move the repository

A transfer or a rename changes the name that every signature contains: [Move the
repository](repo-move.md). A new repo with a fresh history gets a new crew:
[Move the crew to a new repository](new-repo.md).

## CI for crew pull requests

Agents never edit workflows, so you add one, or `init --with-ci` puts a minimal one into the init
pull request. The detection of the test command and a workflow to copy:
[CI for crew pull requests](ci-for-crew-prs.md).

**Where the checks run.** With `ci_mode: ci` (the default) the evidence of a ticket is a CI run
that crewboard reads from GitHub, and no code of a pull request runs on an agent host. The
`checks` of `AUTHORITY.md` (`verify --run-check` in `ci_mode: local`, and `crewboard check`) run
on the agent host as its OS user, with no sandbox: the agent's signing key, its token and its SSH
keys are in reach of such a check. `doctor` names this on each host (`check isolation: none`), and
`doctor --setup` warns when `AUTHORITY.md` has `checks`. For a company, keep `ci_mode: ci` and run
the checks as CI jobs. On Linux and macOS hosts a check can run in a sandbox instead
([sandboxed checks](../design/proposals/sandboxed-checks.md)):

```yaml
check_isolation: sandbox     # Linux: Landlock, macOS: sandbox-exec; a host that cannot give it refuses with check-not-run
check_network: true          # only if a check must download; default: no network
check_read: [~/.cargo, ~/.rustup]   # a toolchain or a cache that a check reads
```

The check then reads only the system paths, the directories of `PATH` and `check_read`, and
writes only in its own clone and an empty temp dir (its `HOME`). For each `check_read` path that
starts with `~/`, that `HOME` has a link to the real path, so a tool that finds its data from
`HOME` (rustup, cargo, a package manager) finds it; the link allows reads only. A Rust project
needs `check_read: [~/.cargo, ~/.rustup]` for this; with the network off, the crates must be in
`~/.cargo` already (one build outside the sandbox, or `cargo fetch`). The config and state dirs of
crewboard, `~/.ssh`, `~/.gnupg` and the login of `gh` stay out of reach; on macOS the keychain
too.

The sandbox also closes the ways out through other processes of the host user:

- **Linux** (Landlock with a seccomp filter; kernel 5.13 or newer): a check cannot make a Unix
  socket, so it cannot reach the service manager of the user, a container daemon (Docker) or a
  key agent. Without `check_network` it cannot make an IP socket either (TCP and UDP).
- **macOS** (`/usr/bin/sandbox-exec`, a profile that denies by default): a check can look up
  only a short list of system services. It cannot start an app or a job, send an Apple Event, or
  read the pasteboard, the keychain or the preferences. A Unix socket works only below its own
  clone and temp dir.
- **Both:** a check has no terminal, and it cannot signal a process outside the sandbox (on Linux
  from kernel 6.12).

What does not run in the sandbox, and belongs in CI (or on a board with `check_isolation: none`):

- on Linux, a check that needs a Unix socket: a container, a local database on a socket, Python
  `multiprocessing` (it needs `/dev/shm`);
- on macOS, a check that starts an app, a simulator or a browser;
- a check that needs a terminal.

**Use crewboard 0.24.2 or newer on every host that runs checks.** The sandbox of 0.23.0 to
0.24.1 had ways out: on macOS a check could start its own program outside the sandbox through
LaunchServices (`open`), and on Linux through a Unix socket of the host user (for example
`systemd-run --user`). `merge` of 0.24.2 does not count a verify line of those versions on a board
with `check_isolation: sandbox`; run `verify --run-check` again. A sandbox of the OS lowers the
risk and is not a proof: a fault in the kernel, or a service that this list missed, is a way
out. For code that you do not trust at all, keep `ci_mode: ci`.

Apple marks `sandbox-exec` as
deprecated; if it goes away, the probe fails and the host runs no check. On macOS a check cannot
start inside another sandbox, so a host where the agent runtime itself runs in a sandbox has no
back end. Windows (WSL 2) is not measured yet. A host without a back end runs no check on a board
with `check_isolation: sandbox`.
