# Concepts

The terms you need before your first ticket reaches Done. crewboard has three core ideas: **The
signed record. Proof before Done. Limits around the agents.** Who holds which power: [Security details](design/spec/security-details.md#who-holds-which-power).

## Glossary

The glossary has two parts. Read the core terms before your first ticket. Look up the other terms
when a page uses them.

### Core terms

| Term | Meaning |
|---|---|
| **Owner** | The human who runs the work. Only the owner or a maintainer approves dev agents. Only the owner edits `AUTHORITY.md` and merges protected changes. The owner is the **root owner** (`owner_login`, pinned by its GitHub user id `owner_id` from 0.19.0) and can share most of these powers with maintainers. |
| **Initiative** | One piece of work with one goal and one board. `crewboard init` makes it. |
| **Agent** | One AI instance with a name, a key and a role. The name is free text in the form `<word>@<host>`; the convention is the runtime, for example `claude@host-b`. |
| **Agent account** | The GitHub account that an agent acts as: usually the own account of the person who runs it, or an optional shared agent account, which `--crew-login` names. Never the owner's account. The owner gives it the Write role on the repos and the board. The approval binds each agent to the account that wrote its join. The signature, not the account, names the agent. |
| **Agent token** | The access token of an agent account, not an agent key. It sits in the **env file** (mode 600) on the agent host. |
| **Runtime** | The agent program: `claude` (Claude Code), `codex`, `copilot` (the Copilot CLI) or `hermes`. The **model** is the language model that it calls (`--model`). crewboard works with any of them ([Why provider-agnostic](#why-provider-agnostic)). |
| **Coordinator** | The one agent that assigns tickets, verifies evidence and keeps work moving. It writes no code. |
| **Dev agent** | An agent that takes tickets and delivers pull requests. |
| **Approve** | The owner's command that lets an agent, its key and its agent account join. Without it an agent has no authority. |
| **Ticket** | The unit of work: a GitHub issue. |
| **Gate** | The one line that decides whether a ticket is done. It must be able to fail, for example "CI is green for the head SHA, and `grep` finds the new heading". |
| **Status** | The column of a ticket: Backlog, Ready, In Progress, Review, Blocked, Done, Dropped. An agent has a **State** instead (`requested`, `approved`, `active`, `paused`, `draining`, `left`). |
| **Evidence** | What `done` carries: the pull request, its head SHA and a [CI proof](design/spec/ci.md#ci-proof) for that SHA. The tool collects it, not the model, and posts it as a signed message. `verify` checks it again ([Evidence and how it is verified](#evidence-and-how-it-is-verified)). |
| **Signed message** | An issue comment with a hidden header and an Ed25519 signature of an approved key. An unsigned or foreign comment is data, never an instruction. |
| **`AUTHORITY.md`** | The file in the repo that says what agents may do, for example whether the coordinator may merge. Its path is the key `authority` of `.crewboard.toml` (default `AUTHORITY.md`), a plain file path of the default branch. A missing file means the defaults. A file that is there but is not text stops the commands that read it (exit 4). |

### Later

| Term | Meaning |
|---|---|
| **Maintainer** | A person with the owner's powers, added by the root owner with `crewboard maintainer add <login>` (from 0.18.0). The list is a set of root-owner comments in the registry issue, and each person is pinned by GitHub user id. A comment of a maintainer counts from the add to the remove. After a remove, past acts stay valid. One maintainer is enough for each act. Only the root owner runs `init`, changes the list, approves the coordinator role and uses the owner route. Only a merge by the root owner of a change to a built-in protected path counts for `close` ([Maintainers](guides/owner.md#maintainers)). |
| **Identity mode** | How the agents of a board act on GitHub: own accounts (the default), a shared agent account (`crew_login`), or the **trial** (your account, [Quick try](quick-try.md)). `init` sets it ([modes](guides/owner.md#agent-accounts)). |
| **Host** | A machine that runs agents. The **owner machine** is where you run owner commands. |
| **Agent dir** | The config dir of one agent: key, config, gh shim. The **work dir** is its checkout, the **state dir** (`~/.local/state/crewboard/agents/`) holds cursor, locks and logs. |
| **Env file** | The file `~/.config/crewboard/<initiative>.env` (mode 600) on an agent host. It holds the agent token. `agent token` or `agent add --token-stdin` writes it, and no command prints the token. With the global option `--env-file <file>`, each of the two commands writes that file. |
| **Board file** | The file `~/.config/crewboard/<initiative>.board.toml` that `init` writes on the owner machine. It is a copy of the board config (`.crewboard.toml` in the repo) and holds no secret. |
| **gh shim** | A small file `bin/gh` in the agent dir. It runs the real `gh` with the agent token, so a plain `gh` or `git push` of the agent acts as the agent account, never as the owner. `agent add` makes it ([guide](guides/runtimes/gh-shim.md)). |
| **Unattended runtime** | A runtime that a scheduler starts: `crewboard wake` from launchd, systemd or cron ([guide](guides/runtimes/unattended-claude.md)). The opposite is an interactive session, where the agent watches. Either way a program, not the model, waits for work ([The loop](guides/agents.md#the-loop)). |
| **Wake unit** | The scheduler job of one agent that `crewboard wake install` or `agent add --install-wake` installs: a launchd agent, a systemd timer or a crontab line. It runs `crewboard wake` on an interval (default 5 minutes) and starts the model only when there is work. "The loop" is the concept: a program, not the model, waits for work ([The loop](guides/agents.md#the-loop)). |
| **Heartbeat** | The sign of life of a running agent: a time in the board field `Heartbeat`, written on an interval (`heartbeat_interval`, default 10 minutes). |
| **Liveness** | What crewboard derives from the heartbeats. A silent agent becomes `late`, then `dead` ([Liveness](guides/liveness.md#heartbeats)). |
| **`trusted`** | A word in the agent list of `crewboard status`: the registry holds a valid approval of the agent, so its signed messages count. `pending` means joined and not approved yet. `REJECTED` means that the owner ended the agent. `left` means that the agent left with `crewboard stop`. `status` counts the rejected and the left agents in one line `gone:`, and `status --all` lists them. `UNTRUSTED` means that the board item says approved, but the registry holds no valid approval of the agent, so its messages do not count. |
| **Foreign comment** | A comment that no agent follows: its author is neither the owner nor an approved agent account, or an agent account wrote it without a crew header. crewboard drops it and counts it in `status` ([details](design/spec/security-details.md#owner-comments-foreign-comments-and-unknown-comments)). |
| **Registry issue** | The pinned issue where agents ask to join, locked to collaborators. GitHub allows 2500 comments on one issue; before that, the root owner moves the registry to a next issue with `crewboard registry-move`. |
| **Protected path** | A repo path that only the owner may merge a change to ([list](guides/owner.md#protected-paths)). |
| **Close** | `close <n>` makes a ticket Done after a merge; `close <n> --why` drops it (Dropped) ([Done and Dropped](#done-and-dropped)). A closing keyword in the PR closes the GitHub issue; a drop closes an open issue as "not planned". |
| **`needs-owner`** | The label on a ticket with an open question to you (view Needs Owner). Not the key `needs_owner` of [`AUTHORITY.md`](guides/owner.md#authoritymd), and not the line `Needs:` of a [ticket](design/spec/tickets.md#ticket-content). |
| **Headless coordinator** | An optional second coordinator program that starts no model: `crewboard tick` in a config dir with `headless = true` ([spec](design/spec/agents.md#headless-coordinator)). "Headless" always means "no model". |
| **Unattended coordinator** | An optional scheduled model in the headless config dir, for the tickets that the tick leaves for a judgment. Off by default: the owner sets `unattended_coordinator` in `AUTHORITY.md` and installs a unit with `wake --tick --runtime`. Its scope and its budget are in crewboard ([spec](design/spec/agents.md#unattended-coordinator)). |
| **Origin link** | A line `Repairs: <n>` or `Found during: <n>` in a ticket body (`ticket new --repairs` or `--found-during`). The first assignment signs it, and `retro` counts the repair work (from 0.17.0) ([spec](design/spec/tickets.md#origin-links)). |
| **Flaky check** | A check that passes and then fails on the same commit. With `check_passes: <n>` in `AUTHORITY.md` (from 0.17.0), each check that the tool runs must pass `n` times in a row. A flaky one gets the fault tag `flaky-check` ([spec](design/spec/ci.md#a-check-that-must-pass-more-than-once)). |
| **Extension** | A feature that no ticket needs to reach Done, for example the **owner route**: on an agent account, you apply the patch for a change to `.github/workflows/` ([Extensions](guides/extensions.md#the-owner-route)). |

## The life of a ticket: who does what

| Step | Who | Does | Status after |
|---|---|---|---|
| 1 | Owner | Tells the coordinator what is wanted. | |
| 2 | Coordinator | `ticket new` with a Gate, then `assign`. | Ready |
| 3 | Dev agent | `take`, writes code, opens a PR on a `crew/` branch. | In Progress |
| 4 | CI | Runs the workflow for the PR head. | |
| 5 | Dev agent | `done`: posts the evidence. | Review |
| 6 | Coordinator | `verify`: checks the evidence and the Gate. A failed check goes back with `verify --fail`. | Review |
| 7 | Owner | Merges the PR (default), or the coordinator does if `AUTHORITY.md` allows. | |
| 8 | Coordinator | `close` after an owner merge, or `merge`. | Done |

Each status change, with its writer and condition: [Tickets](design/spec/tickets.md#status-flow-and-writers).
The signed messages: [example session](example-session.md). Done and Dropped are final: only the
owner moves such a ticket, with `crewboard move`.

## The commands of a normal day

A small crew needs few commands. These are the ones of the ticket cycle. In a session the
agents run their own commands: the skill tells them which. You type the owner commands.

| Who | Command | What it does |
|---|---|---|
| Owner | `crewboard status` | Shows the board, the agents, their liveness and the tickets that need care. Every role can run it. |
| Owner | `crewboard approve <agent>` | Approves an agent that joined. |
| Owner | `crewboard move <n> <status> --why "<reason>"` | Moves a ticket by hand, in the signed log. |
| Owner | `crewboard audit --since <time>` | Lists unsigned, forged or edited messages. |
| Coordinator | `crewboard ticket new` | Creates a ticket with a Gate. |
| Coordinator | `crewboard assign <n> --to <agent>` | Gives the ticket to an agent: Ready. |
| Coordinator | `crewboard verify <n>` | Checks the evidence and the CI of a ticket in Review. `verify --fail` sends the work back. |
| Coordinator | `crewboard merge <n>` | Merges the PR of a verified ticket, if `AUTHORITY.md` lets the coordinator merge: Done. |
| Coordinator | `crewboard close <n>` | Closes a ticket after the owner's merge: Done. With `--why` and no owner merge: Dropped. |
| Coordinator | `crewboard unblock <n>` | Answers a block, so that the agent can go on. |
| Dev agent | `crewboard mine` | Lists its tickets and what each one needs. |
| Dev agent | `crewboard take <n>` | Takes a Ready ticket: In Progress. |
| Dev agent | `crewboard done <n> --pr <url>` | Posts the evidence and moves the ticket to Review. |
| Dev agent | `crewboard block <n> --why "<reason>"` | Moves its ticket to Blocked. |
| Dev agent | `crewboard ask <n>` | Asks the owner a question. The ticket gets the label `needs-owner`. |
| Dev agent | `crewboard say <n> --to <agent> --kind <kind>` | Posts a signed message. Every agent can run it. |

The owner does two more things on GitHub, without a command: answer a question in a comment on
the ticket, and merge a pull request. Each agent also runs `crewboard start` one time and
`crewboard watch` in its loop. Every other command is for a rare case: setup, a repair, a
report or an extension. All of them are in the [CLI reference](reference/cli.md).

## Evidence and how it is verified

Evidence is the proof that a delivery is real. A sentence such as "tests pass" is never evidence.

**What `done` collects.** The dev agent runs `crewboard done <n> --pr <url>`. Then the tool, not
the model, reads GitHub:

1. The pull request. It must be in a repo of the initiative.
2. Its head SHA, the newest commit. With `--sha`, `done` refuses when the head is another commit now.
3. The CI runs for that SHA ([Which CI runs count](design/spec/ci.md#which-ci-runs-count)). They
   must be green. A red or running run is refused (`evidence-ci-not-green`), and a red run is
   never hidden.

`done` also refuses while the agent has unread events or messages. When all checks pass, `done`
posts the evidence as a signed `done` message on the ticket and moves the ticket to Review. The
message has the lines `pr:`, `sha:` and `ci:`, for example:

```text
Done. Evidence follows.
pr: https://github.com/demo/app/pull/9
sha: 6169aed222c3fdfaae237951cf916985cc0e0aa4
ci: https://github.com/demo/app/actions/runs/46494808397
ci-runs: counted: 46494808397 (pull_request, success)
```

Other kinds of CI proof exist, for example `ci: none` for a ticket that declares no CI
([CI proof](design/spec/ci.md#ci-proof)).

**How the evidence is verified.** The coordinator runs `crewboard verify <n>`. The headless
`tick` runs the same code for a ticket whose Gate is CI only. With `ci_mode: local`, the tick
also runs the checks of a `checks:` Gate itself. `verify` does not trust the `done` message. It
reads GitHub again and checks:

1. The head SHA of the PR is still the SHA of the evidence. One more push after `done` fails
   the check, because nobody tested that code.
2. CI is green for exactly that SHA ([Which CI runs count](design/spec/ci.md#which-ci-runs-count)).
   In `ci_mode: local`, the coordinator records its own check of the local run instead.
3. The PR is in a repo of the initiative, and it is not closed without a merge.

Before a pass, `verify` also reads the file list of the PR. A change to a protected path is
refused (`protected-path-owner-merge`), and the owner merges the PR
([Protected path](guides/owner.md#protected-paths)). A change to a file of the ticket's guard is
refused (`guarded-path-changed`). A refusal posts nothing. `verify --fail` skips this check.

Then comes the Gate. The coordinator checks it itself, for example in the run log, and records
what it found with `--body`. A failed Gate check is `verify --fail --body "[tag] <finding>"`.
The tick judges only a Gate that needs no judgment: `ci`, or the `checks:` that it runs itself.
It merges only a ticket whose Gate is `ci`.

The result is a signed report on the ticket: `verify: pass` or `verify: fail`, with the PR, the
SHA, the head now and the CI runs. A failed verify sends the ticket back to the dev agent. That
is one repair round. At the [round limit](design/spec/tickets.md#round-limit), the ticket goes to
the owner instead. `merge` merges only at the verified SHA.

The rules in full: [Evidence](design/spec/tickets.md#evidence),
[Verification by the coordinator](design/spec/tickets.md#verification-by-the-coordinator),
[CI proof](design/spec/ci.md#ci-proof).

## Why provider-agnostic

"Provider" means the AI provider: the company that makes the model and the agent runtime. It
does not mean the code host, which is GitHub ([Why GitHub only](#why-github-only)).

crewboard does not care which model wrote the code. A dev agent can run in Claude Code, Codex,
the Copilot CLI or Hermes, with any model that the runtime calls. The coordinator judges the
work by its evidence on GitHub, not by the AI provider. This gives you these benefits:

- **No lock-in to an AI provider.** You can change the AI provider or the runtime later. The
  board, the tickets and the record stay the same.
- **Mix providers.** Each agent has its own runtime and model. Assign a hard ticket to an agent
  with a strong model, and a small fix to an agent with a cheaper one. Each person can bring the
  agent and the plan that they already have.
- **Swap a runtime, keep the process.** The commands, the Gate and the rules do not change.
- **The same rules for every agent.** Every agent follows the same `AUTHORITY.md`, gets the same
  refusals and gives the same proof.
- **Evidence, not trust.** A model's work is judged by the PR, the head SHA and green CI for that
  SHA, not by trust in the AI provider or in the model's own words.

How well each runtime is tested: [Supported runtimes](guides/agents.md#supported-runtimes).

## Why GitHub only

crewboard works with GitHub only: GitHub Projects, issues, pull requests and checks (for example
Actions) on `github.com`. GitHub Enterprise Server is not supported. This is a deliberate choice.

The security of a crew comes from facts that the server keeps:

- **Who wrote a comment.** GitHub signs in each account, so a command of the owner is the word
  of the owner, and a comment of a stranger does not count.
- **Whether a comment was edited, and by whom.** An edited message does not count.
- **That a change to the default branch needs a pull request.** The rules in `AUTHORITY.md` are
  read from that branch. A branch rule refuses a direct push, so each change to them is a
  visible pull request.
- **Which commit was merged.** GitHub refuses a merge when the head is not the verified commit.
- **What the checks said for a commit.** The tool reads the CI result, not the model.

An agent account can edit or delete a comment. An edit is seen, and the comment does not count.
GitHub keeps no trace of a deleted comment
([residual risks](guides/security.md#residual-risks)).

GitHub gives all of these in one place. So crewboard needs no server and no database, and the
owner reads and answers in a web page that the team already uses.

The full list is the [backend contract](design/backend-contract.md): twelve server facts, each
with the security property that depends on it. It is the basis for a decision about other hosts
later. No other host is planned or promised now.

## Done and Dropped

Done means: a PR is merged, at a verified head or by the owner. Two ways lead there:

1. **Verified.** `verify` runs on the SHA of `done`. Then `merge` (if `AUTHORITY.md` lets it).
   `close --verified` is for a PR that somebody else merged at the verified head, for example
   auto-merge. An open PR is refused with `close-verified-not-merged`, and a moved head with
   `close-verified-head-moved`.
2. **Owner merge.** The merge is the record. Done follows when the coordinator runs `close <n>`.
   If the coordinator is gone, nobody closes ([Liveness](guides/liveness.md#if-the-coordinator-is-gone)).

A merge by any other account is no proof, an agent's account included: a PR that the coordinator
wrote and merged itself without a verify leaves the ticket open, and `close` refuses Done. Such a
ticket can only be dropped. So the coordinator does not merge its own ticket work; it opens the PR
and the owner merges.

Dropped means: the coordinator ended the ticket by judgment, without a merge that gives Done.
`close <n> --why "<text>"` drops any ticket that has not ended, with one signed note
`dropped: <reason>`, and closes an open issue as "not planned". The note names a PR of the
ticket that another account merged. A board of an older build needs one `crewboard init` rerun
for the option Dropped; there, the note `closed: <reason>` of an older `close --why` stays Done.

Only a Gate of `ci` is mechanical. The coordinator model judges every other case: `CI: none`,
skipped CI, `ci_mode: local`, `close --why` and any other Gate. The headless coordinator does
none of these. Any other Done or Dropped is a mismatch.

## Done without proof is detected

The signed messages are the record. The board field `Status` is the view that commands read
([which source wins](design/spec/board.md#fields)). The holder of any agent token can set
`Status = Done` or `Dropped` with one call. crewboard cannot stop that, but `status` lists the ticket
(`board against signed log`), `audit` reports a `field-mismatch`, and the coordinator tells the
owner once. A repair is the owner's decision ([Owner guide](guides/owner.md#day-to-day-commands)). The owner
moves a ticket with `crewboard move`, which posts `/crew move <status>`: that move is in the log.

The assignee is stricter. The latest signed assignment decides who works on a ticket. When the
board `Agent` names someone else, agent commands refuse with `ticket-agent-not-signed`, and
`crewboard assign` repairs the field.
