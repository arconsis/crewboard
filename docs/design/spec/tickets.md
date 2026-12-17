# Tickets

Part of the [crewboard specification](README.md).

Each move of a ticket by an agent leaves a signed message on the ticket. The signed log is the
proof, and the board field `Status` is a view of it.

## Ticket content

A ticket is an issue with the label `crew:work` that is on the board. `crewboard ticket new
--template` prints the body. It reads no config and writes nothing, so a headless coordinator may
run it. The optional lines are HTML comments, so an unchanged template sets none of them.

```text
Goal: <one or two sentences>
Gate: <required: one line that can fail>
<!-- CI-only ticket: write the Gate line as: Gate: ci -->
Scope: <what is in scope, and what is not>
Pointers: <files, issues, earlier PRs>
<!-- optional: Needs: x86_64, x86-builds -->
<!-- optional: Route: owner-workflow -->
<!-- optional: CI: none -->
<!-- optional, one line per path that the change must not touch: Guard: tests/** -->
<!-- optional, the ticket that this work came from: Found during: #12, or Repairs: #12 -->
```

- `Gate:` is required. The `Gate` field holds it too. `Gate: ci` (`ticket new --gate-ci`) is the typed CI-only Gate, the only Gate that the
  [headless coordinator](agents.md#headless-coordinator) merges.
- `Needs:` names capabilities, like labels `needs:<tag>`
  ([Requirements and matching](profiles.md#requirements-and-matching)).
- `Route: owner-workflow` marks the [owner route](#workflow-files-the-owner-route).
- `CI: none` declares a ticket without CI ([CI proof](ci.md#ci-proof)).
- `Guard:` names a path that the change of the ticket must not touch
  ([Guarded paths](#guarded-paths)).
- `Found during:` or `Repairs:` names the ticket that this work came from
  ([Origin links](#origin-links)).

The issue body is not signed. So the signed assignment carries `gate: <text>` (all `Gate:`
lines, joined with ` | `), `ci: none` or `ci: required`, one `guard: <glob>` line for each
`Guard:` line, and one `origin:` line for an origin line. `done`, `verify`, `merge` and the headless "CI only" check read these lines, not
the body; without a `ci:` line the body decides.
Only the first assignment of a ticket reads the body, and `assign` prints what it signs
(`signed from the body: gate '<text>'; guard '<glob>, <glob>'; ci: required`, or `guard none`
for a ticket without a guard). Every later assignment message copies
the signed lines forward: `reassign --to`, the move of a queued ticket, and an `assign` after a
`reassign`. A line that the earlier assignment does not have is not added from the body. If the
body then has another Gate, CI, Guard or origin line, the command prints a warning and the
signed lines stay. `ticket split` gives the new ticket the signed Gate and the signed guard of the old one.

The `Gate` field holds the Gate as the assignment signs it: every Gate line, joined. `assign`,
`reassign --to` and `ticket adopt` write the signed Gate into the field when the field has
another value. For a ticket without a signed Gate, `ticket new`, `ticket adopt` and `assign`
write the Gate lines of the body. A Gate of more than 1024 bytes does not fit the field: the
field stays as it is, and the command says so. A later assignment of a ticket whose assignment
has no `gate:` line prints a note: the new message has none either.

No command changes the signed Gate of a ticket that has one. Work with another Gate is a new
ticket (`close --why`, then `ticket new`). One exception stays: when the log of a ticket has no
valid assignment message (never posted, deleted, edited or not valid), an `assign` signs the
body, so it signs the Gate and the guard that the body has then. It prints a warning when the
ticket has an Agent or a Status past Backlog, and when the log of a Backlog ticket without an
Agent shows an earlier assignment (a reassign notice or a verify result of a coordinator). In
a headless config dir `assign` is refused for such a ticket
([the scope](agents.md#the-scope-of-the-unattended-coordinator)). The warning and the `signed from the body:` line
both name the guard, as `guard none` when the body has no `Guard:` line, and the coordinator
checks the Gate and the guard that they print.

### Guarded paths

A ticket can name paths that its change must not touch. Use it for a ticket that says "make
this test pass": the guard names the test, its fixtures, the golden files and the check script,
so the agent cannot pass the Gate by a change of the check. It is the per-ticket form of
`protected_paths` ([Authority](board.md#authority)): the same globs and the same matcher. The
difference: a protected path sends the PR to the owner, and a guarded path refuses the
delivery.

- **The body.** One line `Guard: <glob>` for each path. `ticket new --guard <glob>`
  (repeatable) writes the lines at the end of the body.
- **The limits.** At most 20 globs. Each glob is one line of at most 200 bytes, not empty, and
  a relative path glob: no leading `/`, no `\`, no `..` part. `*` matches inside a name, `**`
  across directories, `?` one character; a trailing `/` means the directory and all below it.
  The match ignores ASCII letter case. A glob that can cover no path is refused too: `.` or
  `./`, and a glob with an empty or a `.` part (`a//b`, `a/./b`). `ticket new`,
  `ticket adopt`, `ticket split` and the first `assign` refuse such a guard with
  `ticket-guard-invalid`, before the first write. Write a glob that starts with stars after a
  space (`Guard: **/x`); `Guard:**/x` reads the same.
- **Before the first assignment.** Until `assign`, the guard is body text, and the body is not
  signed: the holder of an agent token can remove a `Guard:` line. `assign` prints the guard
  that it signs, also `guard none`, so the coordinator sees a line that is gone.
  `ticket new --assign` writes and signs in one command.
- **The signed lines.** The first assignment signs the globs as `guard:` lines, and every
  later assignment copies the signed lines ([Ticket content](#ticket-content)). The readers
  below take the signed lines only. A `Guard:` line that the body gets after the assignment
  guards nothing, and a line that the body loses stays signed. An assignment without a
  `guard:` line means no guard. No command changes the signed guard of a ticket.
- **Every coordinator host needs this version.** The latest assignment decides. A version of
  crewboard without guarded paths copies `gate:` and `ci:` and writes no `guard:` line. Its
  `reassign --to`, its move of a queued ticket and its `assign` after a `reassign` end the
  guard of the ticket, and it prints no warning. So update every host that runs a coordinator
  before the first `--guard`. A later assignment of this version then warns that the body and
  the signed guard differ, and the signed guard stays `none`.
- **`done`.** It reads the files of the PR ([The files of a PR](#the-files-of-a-pr)). A file that a signed glob covers is
  `guarded-path-changed`: added, modified or deleted, and both names of a renamed file. The
  text names up to 5 files, each with its glob. Nothing is written, and no check of
  `--run-check` runs.
- **The backstops.** A `verify` without `--fail`, `close --verified` and `merge` read the file
  list again and refuse in the same way, so a PR that changed after its `done` does not pass.
  The headless `tick` verifies and merges through these commands, so it leaves such a ticket.
  `verify --fail` stays possible. A file list that is cut or cannot be read proves nothing and
  is refused ([The files of a PR](#the-files-of-a-pr)).
- **No override.** No flag lets a guarded file through. The owner changes the file in a
  separate change, or the work goes on in a new ticket without that guard (`close --why`, then
  `ticket new`). A PR that the owner merged by hand is closed with `close <n>`
  ([Close after an owner merge](#close-after-an-owner-merge)).
- **The red run.** For `--must-fail-at`, the signed globs join the protected paths of the rule
  "the same check on both commits" ([A check that must be red first](ci.md#a-check-that-must-be-red-first)).
- **What a guard does not cover.** The guard is a list of paths, not of effects. A glob that
  is well formed and names the wrong path (`test/**` for `tests/**`) guards nothing. A
  submodule is one path, its gitlink: a glob below that path covers no file. A symlink to a
  guarded file, and a helper outside the guard that the test loads, are not covered: name
  them too. `?` is one byte, and only ASCII letters match without regard to case. The guard
  holds for the PR of its ticket: a second ticket without the guard, a direct push, or a merge
  with `git` or `gh` can still change the file. For a file that no ticket may change, use
  `protected_paths`.

### The files of a PR

The rules for protected paths ([Authority](board.md#authority)) and for guarded paths read the
files that a PR changes. Five facts decide what the list proves.

1. **The list of the PR.** GitHub lists the added, modified and deleted files, and for a
   renamed file the new name and the old one. Both names count. crewboard reads up to 1001
   files, so "more than 1000" is known.
2. **The base branch.** The file list of a PR is the diff against its base branch, and the
   author of the PR chooses that branch. A base branch that already holds the change of a
   file hides that file. So for a PR whose base is not the default branch of its repo,
   crewboard also reads the files that differ between the default branch and the head of the
   PR (the three-dot comparison `heads/<default>...<head sha>`, one request) and judges both
   lists together for the protected paths and the guard. The owner route of `done` reads the
   list of the PR alone. A PR onto the default branch needs no comparison. The PR answer names
   the default branch; when it does not, crewboard reads the repo (one more request).
3. **A long-lived base branch.** A PR onto another branch than the default branch (a stacked
   PR, or a PR onto a `develop` branch) is judged against the default branch too. It passes
   when the comparison has fewer than 300 files and holds no protected or guarded change.
   Else the PR goes to the owner: the comparison has 300 files or more (GitHub lists no more,
   so the list proves nothing), or the base branch holds a protected or guarded change that
   is not on the default branch. A base branch that is far from the default branch therefore
   sends every PR onto it to the owner. crewboard has no setting for a trusted base branch.
4. **The commit and the base.** The comparison is read for a SHA, so it belongs to that
   commit. The list of the PR is the diff of the head against the base branch at the time of
   the read. So `verify`, `close --verified` and `merge` read an open PR again after the lists
   (one request), for a PR onto the default branch and for any other. A head that moved, or a
   base branch that changed, is `evidence-head-moved`, and nothing is written. `done` reads
   the PR again after the CI facts and judges the head and the base in the same way. A merged
   PR is not read again: its head and base do not change. One window stays: a head or a base
   that changes and is back at its first value between the two reads is not seen. Each try
   that misses the window is a refusal that the coordinator sees.
5. **Fail closed.** A list that proves nothing is refused: more than 1000 files in the PR, 300
   or more files in the comparison, or a list that cannot be read. The refusal is
   `protected-path-owner-merge`, also for a ticket with a guard, and its text names the
   cause.

### Origin links

A ticket can name the ticket that it came from. `retro` then counts repair work and found work
from the signed log, without a read of its own ([Outcome](retro.md#outcome)).

- **The body.** At most one line: `Found during: <n>` (the work was found while doing ticket
  `<n>`) or `Repairs: <n>` (this ticket repairs the change of ticket `<n>`, for example a merged
  ticket that turned out wrong). `<n>` is `#12`, `12` or `<owner>/<repo>#12`. Without a repo it
  is a ticket of the repo of the ticket that has the line.
- **`ticket new`.** `--found-during <n>` or `--repairs <n>` (at most one of the two) writes
  the line at the end of the body: `#12` for the same repo, `<owner>/<repo>#12` for another.
  A body file with the same line keeps it. A body file with another origin line is refused.
  `ticket new` and `ticket adopt` read the issue of `<n>` (one request): it must exist, have
  the label `crew:work` and be in a repo of the initiative.
- **Refusals.** All are `ticket-origin-invalid`, before the first write.
  - `ticket new` and `ticket split` judge a body that the coordinator writes, strictly: an
    empty value, a value that is no ticket reference, and two different origins are refused.
  - The first `assign` and `ticket adopt` judge a body that a person may have written before
    origin links existed. A line whose value is no ticket reference (`Found during: the
    review`) is not refused: the command prints `warning: origin line not signed: '<line>' is
    not a ticket reference` and signs no origin. A value that is a ticket reference is judged:
    two different origins, an origin in a repo outside the initiative, and a ticket that names
    itself are refused.
  - Only `ticket new` and `ticket adopt` read the issue of `<n>` (one request): an origin that
    does not exist or is no `crew:work` ticket is refused there. The first `assign` reads no
    issue for it.
  - Origins are compared after the repo is resolved: `#12` in `o/r` is `o/r#12`. A former
    name of the main repo (`former_repos`) is the main repo, also for the check that a ticket
    names itself.
  - `ticket new` and `ticket split` cannot check a self-link before the new issue exists.
    `ticket new` needs an origin issue that exists already, so the new ticket cannot name
    itself. For `ticket split`, the check runs when the new issue is put on the board, after
    the issue is created.
- **The signed line.** The first assignment signs the line as `origin: repairs
  <owner>/<repo>#<n>` or `origin: found-during <owner>/<repo>#<n>`, always with the repo, after
  the `guard:` lines, with the repo in its current name. `assign` prints
  `signed from the body: origin <value>`. Every later assignment copies the signed line
  verbatim, as for the guard ([Ticket content](#ticket-content)), also a value that this
  version cannot read. A
  line that the body gets or changes after the first assignment is not signed, and a later
  assignment prints a warning. An assignment without an `origin:` line means no origin. No
  command changes the signed origin of a ticket.
- **Readers.** `retro` reads the `origin:` line of the latest signed assignment, never the
  body. A crewboard without origin links ignores the line, and a later assignment of that
  version drops it.

## Status flow and writers

The statuses are Backlog, Ready, In Progress, Review, Blocked, Done and Dropped
([Boards of earlier builds](board.md#boards-of-earlier-builds) for older options). Done means a
PR merged at a verified head, or merged by the owner. Dropped means that the coordinator ended the ticket by judgment,
without a merge that gives Done. The writers
are the owner, the coordinator and the assignee ([Assignment](#assignment)).
`check_status_transition` in `src/rules/status.rs` judges every move. The allowed moves:

| From -> to | Writer | Command | Signed proof |
|---|---|---|---|
| new -> Backlog | coordinator | `ticket new`, `ticket adopt` | creation `info` |
| Backlog -> Ready | coordinator | `assign` | assignment `request` |
| Ready -> In Progress | assignee | `take` | `ack` |
| In Progress -> Review | assignee | `done` | `done` with evidence |
| Review -> Review | assignee | `done` with a new head SHA | `done` with evidence |
| Blocked -> Review | assignee | `done` on a [split](#ticket-split) ticket | `done` with evidence |
| In Progress -> Blocked | assignee | `block`, `ask`, `take --interrupt` | `blocked`, or `question` to the owner |
| Blocked -> In Progress | assignee | `take` after an answer or its own park | `ack` |
| Review -> In Progress | coordinator | failed `verify`, agent idle | `verify: fail` report |
| Review -> Ready | coordinator | failed `verify`, agent busy | `verify: fail` report |
| Review -> Blocked | coordinator | failed `verify` at the [round limit](#round-limit), or a `verify` that finishes such a stop | `verify: fail` report with the `case:` line of the round limit |
| Review -> Done | coordinator | `merge` after a passed `verify`, or `close --verified` for a PR merged at the verified head | close `info` |
| any but Done and Dropped -> Done | coordinator | `close` after an owner merge | close `info` |
| any but Done and Dropped -> Dropped | coordinator | `close --why` | `dropped: <reason>` |
| any but Done and Dropped -> Ready | coordinator | `reassign --to <agent>` | `Reassigned.`, then an assignment |
| any but Done and Dropped -> Backlog | coordinator | `reassign` | `Reassigned.` |
| any -> any but Done and Dropped | owner | `crewboard move` | owner comment `/crew move` |

Done and Dropped are final: only the owner moves a ticket out of them. "Agent busy" means that
the agent has another ticket In Progress.

`ticket::log::fold_ticket` reads the signed messages in order and gives the status and the
assignee that the log supports. A `question` of the assignee to the owner allows the status
before or Blocked. A coordinator close gives Done, a `dropped: <reason>` note gives Dropped. The
note `closed: <reason>` of an older build gives Done, so the history of a board stays valid.
After a coordinator close or drop, a message of the assignee changes nothing, until an owner move
or a later coordinator creation info, assignment, reassign or failed verify. `status` and `audit`
report a board that the log does not support.

### The status table

`src/rules/status/table.txt` is the full matrix and the source of truth. A test in
`src/rules/status/table.rs` renders every move under named fact profiles and compares. A line is `<profile>|<from>|<verdicts>`, where `from` is `new` or a status. The 21
verdicts are the targets Backlog, Ready, In Progress, Review, Blocked, Done and Dropped, each for
the actors owner, coordinator and dev. A verdict is `ok` or a refusal code.

| Profile | Facts |
|---|---|
| `none` | no fact holds |
| `all_ok` | every fact holds: Gate set, active dev agent, actor is the assignee, evidence complete, verify passed, reassign reason, answer after the block |
| `verify_unset`, `verify_failed` | as `all_ok`, but no verify, or a failed one |
| `verify_failed_busy` | failed verify, and the agent is busy |
| `failed_busy_not_justified` | as `verify_failed_busy`, without a reassign reason |
| `no_answer`, `parked_no_answer` | no answer after the block; the second is a park of the actor |
| `not_assignee`, `no_gate`, `no_active_dev`, `no_evidence`, `not_justified` | as `all_ok`, without that fact |
| `split_proven*`, `new_head*` | the split proof holds, or the `done` names a new head; with `_no_evidence` or `_not_assignee` one fact more fails |
| `reason_*` | a move to Done by `verified_close`, `verified_merge` or `owner_merged`; `verified_close_unverified` lacks the verify |

A move to Dropped needs no fact besides the writer, so every profile gives the same Dropped
column.

The owner passes every move except a move to the current status. `crewboard move` adds its own rules
([Owner move](#owner-move)). The refusal codes:

| Code | Meaning |
|---|---|
| `status-wrong-writer` | The actor is not the writer of this move. |
| `status-unknown-transition` | The move is not in the table. |
| `status-no-change` | The ticket has the target status already. A repeat `close`, `reassign` or `move` is safe. |
| `status-done-final` | The ticket is Done. Only the owner moves it. |
| `status-dropped-final` | The ticket is Dropped. Only the owner moves it. |
| `status-gate-missing` | No Gate: Backlog -> Ready, `ticket new`, `assign`. |
| `status-agent-not-active-dev` | `Agent` is no approved dev agent in State `active`. |
| `status-answer-missing` | Blocked -> In Progress without an answer, and no park of the actor. Also `take` and `done` of the assignee on a ticket that the [round limit](#round-limit) stopped. |
| `status-evidence-missing` | A move to Review without complete evidence. |
| `status-verify-required` | Review -> Done without a passed verify. |
| `status-verify-failed-required` | Review -> In Progress without a failed verify. |
| `status-verify-failed-agent-busy` | Review -> In Progress for a busy agent. |
| `status-verify-requeue-agent-idle` | Review -> Ready for an idle agent. |
| `status-verify-rounds-spent` | Review -> In Progress or Ready at the [round limit](#round-limit). |
| `status-verify-rounds-left` | Review -> Blocked below the round limit. |
| `status-reassign-reason` | A reassign without a reason. |

### A question to the owner

"Waiting for the owner" is a question, not a status. `ask` posts a signed `kind=question` to the
owner and sets the label `needs-owner`. The assignee or the coordinator asks about a ticket that
has not ended (`status-done-final`, `status-dropped-final`). Another dev agent gets
`ask-not-assignee`. An In Progress ticket of the assignee
moves to Blocked, so the agent is free. Any other status stays, for example Review.

A question is open while it is the latest `question` of the assignee or a coordinator to the
owner, and no owner message and no coordinator `answer` with `withdraws: question` follows it. An
owner message is a comment of the owner account without a header.

### Blocked and the answer

The assignee resumes a Blocked ticket with `take` when an owner message or a coordinator
`kind=answer` follows the latest `blocked` or `question` message. A question to the owner needs
an owner message or an answer with `withdraws: question`. A coordinator `kind=info` is no answer.
A park of the agent itself needs no answer.

`crewboard unblock <issue>` (coordinator) posts the answer that `take` needs, with
`withdraws: question` when a question to the owner blocks the ticket. It writes no status. Its
refusals: `unblock-coordinator-only`, `unblock-needs-blocked`, `unblock-no-assignee`, and
`unblock-not-effective` when the answer would not satisfy `take`.

### One ticket In Progress per agent

`take` of a Ready ticket, and the resume of a Blocked
one, is refused with `take-agent-busy` while another ticket of the agent is In Progress. `take`,
`block`, `ask` and `done` write no agent State. A new ticket needs an `active` agent (`agent-paused`,
`agent-not-active`). A resume passes in every State.

**Park.** `take <n> --interrupt --why "<why>"` takes a ticket that is ahead of the ticket In
Progress: a strictly lower `Order` (`interrupt-not-ahead`; a missing `Order` is never ahead). An
answered Blocked ticket of the agent is a target too; any other is
`interrupt-needs-ready-ticket`. All checks run before the first write. Then the current ticket
gets a signed `blocked` that starts with `parked for #<n>: <reason>` and moves to Blocked, and
the new ticket is taken. `mine` lists a parked ticket above the Ready queue.

With more than one ticket In Progress, `--park <m>` names the ticket to park
(`interrupt-park-ambiguous`, `interrupt-park-not-in-progress`). With none, the refusal is
`interrupt-nothing-to-park`. `status` lists such agents in `multiple_in_progress`.

### Reassign

`reassign <n> (--reason <word> [--why "<text>"] | --derived) [--to <agent>]` (coordinator) takes
a ticket from its agent. The word is `dead`, `stopping`, `late` or `blocked-too-long`.
`--derived` reads the heartbeat and the registry log, not the board `State`, and is refused with
`status-reassign-not-justified` unless the agent is dead or stopping. With `--to`, the ticket
goes to Ready for that agent, after the checks of `assign`. Without it, `Agent` is cleared and the
ticket goes to Backlog: a ticket in Ready always has an agent. The coordinator duty returns the
tickets of a dead or stopped agent the same way.

The notice to the old agent starts with `Reassigned. Reason: <sentence>[: <detail>]`. A reassign
takes an open question back: one `answer` with `withdraws: question` to the old agent, and one
`info` to the owner as the record. The label `needs-owner` goes.

### Owner move

`crewboard move <issue> <status> [--why <text>]` runs with the owner's token
(`owner-command-not-owner`). It posts the owner comment `/crew move <status>` with the reason on
the next lines. Then it reopens a closed issue, sets `Agent` to the signed assignee if it differs,
and writes `Status`. The comment puts the move into the signed log. A drag on the board has none, so
`status` and `audit` report a drag.

- Ready, In Progress, Review and Blocked need a signed assignment (`move-needs-assignee`).
  Backlog keeps `Agent` as it is.
- Done is refused (`move-done-needs-close`): the coordinator posts the signed close.
- Dropped is refused (`move-dropped-needs-close`): the coordinator drops the ticket with
  `close --why` and a signed reason.
- A Done or Dropped ticket moves out only this way, for example back to Ready.
- A name that is no status is `move-bad-status`. Case does not matter; `-` or `_` is a space.
- A target that the board and the log both show is no change. A target that only the board
  shows gets the comment and no `Status` write.

Only a comment of the root owner (the board's `owner_id`, else its `owner_login`) counts, and
only if no other account edited it
([Edited owner comments](security-details.md#edited-owner-comments)). It also answers an open
question to the owner. The move keeps the assignee.

## Assignment

The assignee is the agent of the latest signed assignment of a coordinator. A later
`Reassigned.` notice ends it. The board `Agent` field is a view. `take`, `done`, `block`, `ask`,
`unblock`, `verify` and `merge` refuse with `ticket-agent-not-signed` when `Agent` names another
agent than the log. An empty `Agent` passes. `assign` on a Ready ticket, or `reassign`, repairs
it.

`assign <issue> --to <agent> [--order N]` (coordinator) moves a ticket to Ready. It posts the
signed assignment (`gate:`, `ci:`, `guard:`, `order:`) and sets `Agent`, `Order` and the agent label. The agent
must be an active dev agent. A busy agent gets the ticket in its queue. A late or dead agent is `status-agent-not-alive`. An agent whose scheduled wakes fail (its `wake failing:` line counts, [Failing wakes](../../guides/liveness.md#failing-wakes)) is refused with `agent-wake-failing`; a dead agent stays `status-agent-not-alive`. Missing
capabilities are `capability-mismatch`; `--override-capabilities` with a reason passes.

`assign` warns when the ticket names a repo path that another open ticket in work names too.
Parallel tickets that share a file collide on a rebase, or one agent overwrites the other.

- The paths of a ticket come from its body lines `Scope:` and `Pointers:`. A line without
  text takes the list items right under it (`- src/a.rs`), up to a blank line, a line that is
  no list item, or an item that is a field line (`- Gate: ...`). `Guard:` lines do not count:
  they name paths that the change must not touch.
- A backticked word or the target of a Markdown link is a path when it has a `/` or a file
  extension. A plain word is a path only when it ends in a file name with an extension or in
  `/`, so `and/or`, `CI/CD` and `2026/11/29` are none. An extension is 1 to 10 letters or
  digits with at least one letter. Without a `/`, the name before the dot needs at least 2
  characters (`x.rs` and `e.g` are none); a dot file (`.gitignore`) counts.
- A line number (`src/a.rs:42`, `src/a.rs:42-50`) and a line anchor (`src/a.rs#L42`) are cut
  off. A github.com link to a file or a directory (`.../blob/<ref>/<path>`,
  `.../tree/<ref>/<dir>`, any repo) gives its path. A glob keeps the directory before its first
  wildcard (`src/ops/**` is `src/ops/`); a glob without a directory is none. A `\` reads as
  `/`. Other URLs, issue references (`#12`, `o/r#12`), agent names and backticked text with a
  space are no paths.
- A directory covers the paths under it: `src/ops/` covers `src/ops/digest.rs`, and so does a
  backticked `src/ops`. A prefix counts only at a `/`: `a/b` does not cover `a/bc`.
- The check compares at most 200 paths of one body. A body with more is cut, and a warning
  line says that not all paths were checked.
- The tickets in work are the open issues of the board in In Progress, Review or Blocked, and
  in Ready with an Agent. The ticket itself does not count, and neither does an item that is no
  issue (a draft or a pull request).
- One line for each other ticket, with the first shared path:
  `warning: o/r#12 also names src/ops/digest.rs (In Progress, dev@host-b); assign anyway, or
  order the tickets`. At most 5 lines, then `warning: and n more tickets name the same paths`.
  The text from the bodies is cut and printable: the bodies are not signed.
- It is a warning only. The exit, the board writes and the signed assignment stay as they are.
  No refusal id, no config key.
- The check runs on every `assign` that posts an assignment message: the first assignment, the
  repair of an unsigned assignment, and an assignment that copies the signed lines (after a
  `reassign`). A move of a queued ticket (`assign <n> --order N`, `assign <n> --to <other
  agent>`) does not check: the paths did not change.
- Requests. A body without a path costs none. Else the check needs the board rows of the
  tickets: an `assign` without `--order` reads them anyway for the end of the queue. An
  `assign --order N`, and the repair of an unsigned assignment (it keeps its `Order`), read
  them for the check only: the feed since the cursor of each repo, one item read for each 100
  known tickets, and a scan of the open `crew:work` issues when the local index has none yet.
  Then one request reads the bodies of at most 50 other tickets in work, the newest change
  first; a longer list is cut, and a warning line says so. No other ticket in work: no body
  read. An item that was deleted after the row read is dropped, and the body read is repeated
  once without it. Any other failed read is a warning line, not a failure.
- The body read waits out a rate limit like every other GraphQL read: at most 3 waits of at
  most 61 seconds each, so a rate-limited `assign` can take about 3 minutes longer before it
  writes.

`status` warns about a Ready ticket without an Agent (`ready_warnings`) and about a paused agent
with Ready tickets. The coordinator cycle reports the second as `agent-paused-ready`.

### Queue order

`Order` is a number field: the position in the queue of the agent, lowest first. Only the
coordinator and the owner write it ([Fields](board.md#fields)). `init` or the first `assign`
creates it.

- The next ticket is the lowest `Order` among the agent's Ready tickets, then the lower issue
  number. A ticket without `Order` comes last. `mine` lists In Progress first, then Ready.
- `assign` without `--order` appends: the highest `Order` of the agent's open tickets plus one.
  `--order` takes 0 to 1000000 (`order-invalid`).
- A failed `verify` of a busy agent writes the lowest Ready `Order` minus one, which can be
  below 0.
- `assign <n> --order N` on a Ready ticket with an agent sets its position and posts nothing
  (`reorder-not-queued`, `field-wrong-writer`). `--to` its own agent without `--order` is
  `ticket-already-assigned`. Neither flag is `assign-needs-to`.
- `assign <n> --to <other>` on a Ready ticket moves it to another queue, with one assignment
  message that has `moved-from: <old agent>` (`rebalance-not-ready`, `rebalance-no-agent`,
  `rebalance-same-agent`). The message keeps the signed `gate:`, `ci:` and `guard:` lines
  ([Ticket content](#ticket-content)); the move does not sign the body.
- `status --queue` shows the queues, and a note when one agent has at least 3 more Ready
  tickets than a live agent that can take the same work.

### Agent labels

GitHub's own views do not show `Agent`. So `assign` and `reassign` set the label
`agent: <name>` and remove the old one; `close` keeps it. The label `needs-owner` marks an open
question to the owner. `ask` and an owner-route `done` set it. `take`, `verify`, `merge`,
`reassign` and `close` remove it when no question is open, and the coordinator's `poll` or
`watch` removes a stale one. crewboard never reads a label as a fact. A failed label write is a
warning.

## Ticket creation

`crewboard ticket new --title T --body-file F [--repo R] [--backlog | --assign <agent>]
[--continue-pr <url>] [--guard <glob>]... [--found-during <n> | --repairs <n>]` (coordinator)
checks the `Gate:` line, the `Guard:` lines ([Guarded paths](#guarded-paths)), the origin line
([Origin links](#origin-links)), the size, the secret scan and
`coordinator_may_create_tickets` (`authority-no-ticket-creation`). With `--assign` it runs the
checks of `assign` first, so a refusal creates nothing. Then it creates the issue with the label
`crew:work`, adds the board item, posts the signed creation `info` with the item id
([Item ids are the source of truth](board.md#item-ids-are-the-source-of-truth)), and sets `Kind` Work,
`Status` Backlog and `Gate`.

`ticket adopt <issue> [--assign <agent>]` does the same for an open `crew:work` issue. It keeps
the Status of a ticket on the board, so it repairs a ticket added by hand. A closed issue is
`ticket-closed`.

## Evidence

A `kind=done` message has the lines `pr` (a PR in a repo of the initiative), `sha` (its head) and
`ci` (a [CI proof](ci.md#ci-proof) for that SHA). crewboard checks the PR, its head and the CI
proof against GitHub, and refuses `done` otherwise. A claim such as "pass" is never evidence.

A PR that changes a file of the signed guard of the ticket is `guarded-path-changed`
([Guarded paths](#guarded-paths)).

A re-delivery from Review needs a new head SHA. The checks are the same, and the Status stays
Review.

## Verification by the coordinator

`verify <ticket>` (coordinator, `verify-coordinator-only`) needs a ticket in Review
(`verify-needs-review`) with a signed `done` (`verify-no-evidence`) and no open question to the
owner. It checks that the evidence is still valid (head not moved, CI green) and that every
required check is `SUCCESS` by conclusion. Then the coordinator checks the Gate itself, from the
run log or by a rerun. crewboard records the result.

A `verify` without `--fail` reads the file list of the PR before the CI. A change to a protected path
([Authority](board.md#authority)), a rename out of one, or more than 1000 files, is
`protected-path-owner-merge`. `close --verified` and `merge` apply the same rule. The refusal
posts nothing. The owner merges by hand, then `close <n>`
([Close after an owner merge](#close-after-an-owner-merge)). The same three commands then read
the same file list against the signed guard of the ticket (`guarded-path-changed`,
[Guarded paths](#guarded-paths)).

With `ci_mode: local`, a local-run `done` needs `verify --local-run "<what you checked>"`
([Local run](ci.md#local-run-ci_mode-local)).

A passed `verify` writes no status. `merge` follows ([Merge](#merge)). `close <n> --verified`
is for a PR that is merged already, for example by auto-merge or by a maintainer. It reads the PR
first and needs it merged at the `head_now` of the passing verify. An open PR is refused with
`close-verified-not-merged`, and the text names `merge`. A PR closed without a merge, or merged at
another head, is refused with `close-verified-head-moved`. It posts the signed note before it
writes Done, so a rerun finishes a failed write.

A failed `verify` moves an idle agent's ticket to In Progress. A busy agent's ticket goes to
Ready at the front of its queue, and the report has a `case:` line. At the
[round limit](#round-limit) the ticket goes to Blocked for the owner.

Of the ticket commands, a headless coordinator runs only `verify` and `merge` of a CI-only
ticket, and `close` after an owner merge. It refuses the others with `headless-scope`, and it
never acts on a ticket with an open question
([Headless coordinator](agents.md#headless-coordinator)). A few more commands are judgments
that it makes only when the owner switches the
[unattended coordinator](agents.md#unattended-coordinator) on; else they end with
`unattended-off`.

### Failed Gate check

The evidence can be complete while the coordinator's own Gate check fails. The coordinator runs
`crewboard verify <n> --fail --body "<what the Gate check found>"`. The note is one more failure,
and the report says `verify: fail`. The writes are those of any failed `verify`. An empty note is
`verify-fail-needs-note`. An open question does not stop `--fail`.

### Round limit

The owner can limit the rounds of repair of a ticket. The key `max_rounds: <N>` in `AUTHORITY.md`
sets the limit ([Authority](board.md#authority)). Without the key there is no limit, and a
failed `verify` always sends the ticket back to its agent.

**What counts.** A round is one failed `verify` of a coordinator. crewboard counts the rounds
from the signed `verify: fail` reports of the ticket. No board field holds the count.

- Every failed `verify` counts, with one exception: a fail whose only failure is a moved PR head
  does not count.
- Each such failed `verify` is one round, whatever `done` it answers. A second failed `verify`
  for the same delivery counts too. So a `done` that its author deletes gives no free round. The
  cost: when a coordinator runs a failed `verify` again after a failed Status write below the
  limit, the second report is one more round.
- These do not count: a `done` (a re-delivery in Review is no round), a passed `verify`, a
  `merge` that sends the work back, and a request of the coordinator with `say --kind request`.

A known limit: a fail whose only failure is a moved PR head is free by decision. A head that
moves after each `done` therefore gets failed verifies without rounds. The coordinator sees
these fails in `retro` (class `head-moved`).

**The stop.** The limit stops a ticket when a failed `verify` counts and it is round N or a
later round. Then `verify` does not send the ticket back. It does these writes, in order:

1. The signed report to the assignee, as for any failed `verify`. Its `case:` line is
   `round limit <rounds> of <N>; the owner decides`.
2. A signed `question` to the owner. Its first line is `round limit: <rounds> failed verifies`.
   The question names the limit, the URL of the report and the options of the owner: redirect,
   split, drop. `verify` posts no second question while the question of this stop is open. A
   question of an earlier stop that a reassign ended is not the question of this stop.
3. The label `needs-owner`.
4. Status Blocked. `verify` writes no `Order`, and the ticket keeps its agent.

The answer of `verify` has one line that says that the round limit stopped the ticket and what
the owner can do. A note of `verify` must not have a line that starts with `case:`
(`text-reads-as-act`): `verify` writes that line itself.

**A stopped ticket does not go back to its agent.** The stop starts with the report of step 1,
or with the question of step 2, and lasts until it ends (below). In that time `take` and `done`
of the assignee end with `status-answer-missing`, and the text names the round limit. This holds
also for a ticket that the agent parked before the stop, and for a ticket that the coordinator
split before the stop. `ticket split` of a stopped ticket ends with the same id: release first,
then split. `mine` shows the ticket as `Blocked, waits for the owner`, not as parked and not as
answered. `status` shows it as any Blocked ticket with a question to the owner. The status that
`status` and `audit` expect from the log uses the same rule, so an `ack` or a `done` that
somebody signed by hand during a stop shows as drift.

**A stop that is not finished.** A write of the steps 2 to 4 can fail. Then the report is on the
ticket and the ticket is still in Review. The next `verify` of the ticket finishes the stop: it
posts no new report, and it does only the writes that are missing (the question when it is not
open, the label, Status Blocked). Its answer says that it finished the stop. A plain `verify`,
`verify --fail` and the headless `tick` all do this. The open question of the stop does not
hold this run back. It posts no report, so it spends no round. The `tick` uses an entry that only finishes a stop: it
reads the ticket again, and when the stop ended meanwhile it writes nothing and judges nothing.

**The release.** Two messages release a stopped ticket. They are the two messages that close a
question to the owner ([Status flow and writers](#status-flow-and-writers)), and they release
only while the stop is on:

- A comment of the owner on the ticket. Any owner comment on the stopped ticket releases it, so
  the owner writes the decision in that comment. An owner move (`/crew move`) is such a comment.
  This holds also in the short time in which the report is posted and the question is not. The
  assignee reads the comment and runs `take` when it says to go on.
- A signed `answer` of the coordinator that takes the question back. `unblock` posts it for
  every stopped ticket, also when a `blocked` message of the agent is the latest blocking
  message.

The [unattended coordinator](agents.md#unattended-coordinator) releases no stop: in a headless
config dir, `unblock`, an answer and `assign` of a stopped ticket are refused with
`headless-scope`, and so is an answer with the line `withdraws: question`. Its own
`verify --fail` counts as a round like any failed `verify`, and it can spend the last round:
the stop then goes to the owner as above, and the report and the question have the line
`unattended: <n>/<budget>`. Apart from the round limit, one ticket gets at most 2 unattended
verdicts; the third is refused with `unattended-budget` until an owner comment or an
assignment by the interactive coordinator.

After the release of a stop the count starts at zero, and the ticket has N new rounds. The same
messages while no stop is on release nothing and keep the count: an owner comment during normal
repair, or an `unblock` of a question of the dev agent.

**The owner's options.**

- Redirect: the owner's comment says what to do differently. The assignee then runs `take`.
- Split: release the ticket first (owner comment or `unblock`), then run `ticket split`. Before
  the release `ticket split` ends with `status-answer-missing`, because the `done` of the
  finished part is possible only after the release.
- Drop: the coordinator runs `close --why`. An owner comment alone closes nothing.

**Reassign and assign.** A reassign notice and an assignment of a coordinator end a stop and
start the count at zero, at any time: a new agent does not inherit the rounds.

- The coordinator's [`reassign`](#reassign) posts the notice. When the ticket has an agent and a
  question is open, it also takes that question back. With `--to` the same agent or a new agent
  gets the assignment, and it takes the ticket from Ready.
- The duty that returns the tickets of an agent to Backlog posts the notice only. It runs for
  an agent that is dead, and for an agent that stops or leaves the crew. The stop ends, but the
  question to the owner stays open and the label stays. A coordinator must assign the ticket
  again; an agent that left needs a new join, which the owner approves. The new agent can work
  and deliver. A plain `verify` still needs the owner's answer: until then it ends with
  `verify-owner-question-open`. A later stop of the ticket posts its own question.
- An assignment alone ends a stop too, for example after the owner moved the ticket to Backlog.

**A change of the key** changes no ticket by itself:

- A higher limit releases nothing. A stopped ticket still needs a release.
- A lower limit stops no ticket at once. A ticket with N rounds or more stops at its next failed
  `verify` that counts.
- `max_rounds: 1` sends the first failed `verify` that counts to the owner.

A fail that does not count moves the ticket as without a limit, also at the limit. The headless
`tick` runs the same `verify`, so it does the same writes
([Headless coordinator](agents.md#headless-coordinator)).

### Verify after the owner's go

A dev agent may run `done` and then `ask` the owner for a go. The ticket stays in Review with the
label `needs-owner`. `verify`, `merge` and `close --verified` refuse it with
`verify-owner-question-open`. The owner answers with a comment on the ticket; a chat answer is not
signed. Then `verify` judges as usual. The coordinator can also take the question back with
[`reassign`](#reassign).

### Close after an owner merge

The owner may merge a crew PR by hand. `crewboard close <n>` (coordinator) then moves the ticket
to Done from any status but Done and Dropped when all of these hold:

1. The issue is closed.
2. A PR in a repo of the initiative is merged, and its body closes this issue.
3. The merge actor is the root owner (the board's `owner_id`, else its `owner_login`).

The PR comes from the latest `done` of the assignee, else from the cross-references of the issue
(at most 8 PRs).

On the owner route, only this proof counts: the PR of the latest `done` (the one with
`owner-route:`) contains `docs/patches/<n>-workflow.patch` of this issue, is in a repo of the
initiative, is merged by the owner, and the workflow change is applied. Applied means that the PR
changed a file under `.github/workflows/`, or that the base branch has every hunk of the patch
(at most 5 files). A patch that cannot be read counts as not applied. The issue may be open, and
`close` then closes it.

Writes, in order: the [merged-without-verify note](#a-pr-merged-without-a-passed-verify) if
needed; one signed `info` with `pr:`, `merge-commit:` and `closed: owner merged <url>`; Status
Done; the label `needs-owner` removed. Without an owner merge and without `--why`, `close` is
refused with `close-needs-reason`, which names the failed condition. With `--why` it becomes a
[close without a PR](#close-without-a-pr): Dropped, not Done. A Dropped ticket is not closed by
an owner merge (`status-dropped-final`).

The headless `tick` does this close too, for tickets in Review, In Progress, Blocked and Ready
whose issue is closed.

### A PR merged without a passed verify

crewboard does not refuse a merge outside crewboard, but it makes the gap visible. The gap: the PR of the ticket is merged, and no `verify: pass` names its
head in `head_now:`. Then the coordinator posts one signed `info` that starts with
`merged without verify`, with the lines `pr:`, `merge-commit:`, `merged-by:`, `head:` and
`last-gate:`. It posts once per merge commit. `tick` posts it for Review tickets, and `close`
after an owner merge. `status` marks the ticket ([`status`](cli.md#status-the-pr-of-a-ticket)).
The note changes no Status.

### Close without a PR

`crewboard close <n> --why "<text>"` drops a ticket that is not Done or Dropped by the
coordinator's judgment, for example when a new ticket supersedes it. Status Dropped, never Done:
Done always means a merged PR. It applies only when `close` finds no owner merge; with an owner
merge the reason is a line of the close note, and the ticket is Done. The reason is one line and
passes the body check of every post (`body-too-long`, `secret-in-body`). `--why` and `--verified`
do not combine. A repeat on a Dropped ticket is `status-no-change`.

The board needs the Status option Dropped. A board that `init` made before the option existed
lacks it: `close --why` is refused with `dropped-option-missing` before any write, and the text
says to run `crewboard init` again. The rerun adds the option and keeps every other option id.

Writes, in order: the issue closed as "not planned" (`state_reason: not_planned`) when it is
open; one signed `info` that starts with `dropped: <reason>`; Status Dropped; the label
`needs-owner` removed. An issue that is closed already keeps its state and its reason. A rerun
after a failed write finds the issue closed and writes the rest. The answer of the command has
the line `<ticket>: the issue is closed as not planned` only when the command closed the issue.
A ticket that an older build dropped keeps its open issue, and a repeat of `close --why` on it
is `status-no-change`. The note `closed: <reason>` of an older build still reads as Done.

The closed issue comes first for some commands. `assign` on a dropped ticket is refused with
`ticket-closed`. When somebody opens the issue again by hand, it is `status-dropped-final`. An
[owner move](#owner-move) out of Dropped opens the issue again.

### A drop that records a merged PR

A PR that another account than the owner merged, without a passed verify, is no proof for Done.
The ticket can only be dropped. The drop note then records the delivered work. The condition:
the issue is closed, and a PR of the ticket meets the conditions of an
[owner merge](#close-after-an-owner-merge) except the last one (GitHub names a merge actor, and
it is not the owner). The note then has three more lines after `dropped: <reason>`:

```text
dropped: <reason>
pr: <url>
merge-commit: <sha>
merged-by: <login>
```

The answer of the command names the PR too. The ticket is Dropped all the same. `status`,
`mine`, `audit` and the ticket log read the note as any other drop. Only
[`retro`](retro.md#dropped-with-a-merged-pr) counts it on its own. A drop without such a PR
writes the note without these lines. A drop note without these lines, as every older build
wrote it, is a plain drop.

### A PR merged while the dev works

A push to the branch of a merged PR goes nowhere. So `done` refuses a merged PR with
`pr-already-merged` before any write, and the dev opens a new PR from the default branch. For a
ticket In Progress, `tick` reads the PR in the `Evidence` field. When it is merged, `tick` posts
one signed `info` to the assignee, once per merge commit. It changes no Status.

### Work that an earlier agent left

Before the notice, every reassign reads
the open PRs for the branch `<dev_branch_prefix><old agent>/<n>-<slug>`, else the refs of that
prefix. The notice then has the line `open-pr: <url> branch: <branch>` or
`earlier-branch: <branch>`. A failed read never blocks the reassign. `assign`, `reassign --to`
and `take` print the earlier PR from the latest `Reassigned.` notice of a coordinator.

`take <n> --continue-pr <url>` (first take of a Ready ticket, `adopt-pr-needs-ready-ticket`)
adopts that PR. It checks before it writes: same repo (`adopt-pr-other-repo`), named by the latest
notice (`adopt-pr-not-recorded`), open (`adopt-pr-not-open`), a crew branch of this ticket
(`adopt-pr-bad-branch`), and a title or body that mentions the ticket (`adopt-pr-not-linked`).
The ack carries `adopts-pr: <url> branch: <branch>`. `done` and `merge` then accept that branch.
The PR body must still close the ticket (`evidence-pr-not-linked`).

### A follow-up ticket continues an open PR

A follow-up ticket can continue the open PR of a Done or Dropped ticket on its branch.
`ticket new ... --continue-pr <url>` checks, in order: a
PR URL (`evidence-pr-url`) of a repo of the initiative (`repo-not-in-initiative`) that exists
(`evidence-pr-missing`); open; a crew branch `<dev_branch_prefix><agent>/<n>-<slug>`; and ticket
`<n>` is Done or Dropped, or in Backlog or Ready with a reassign notice that names this PR
(`adopt-pr-parent-not-done`). The status of ticket `<n>` is the one of its signed log, as
`status` and `audit` judge it. A board Status alone does not count: the agent token can write it.
To end the old ticket first, run `close <n> --why "<text>"`. A board that shows Done or Dropped
without a signed end (set by hand) makes `close --why` refuse too (`status-no-change`): the
owner first moves the ticket back in the signed log (`crewboard move <n> Backlog`), then
`close <n> --why` drops it. Both refusals name this way. The signed creation `info` of the new ticket gets
`adopts-pr: <url> branch: <branch>`. Only that coordinator line lets `done` and `merge` accept
the branch. The PR body must close the new ticket.

## Branches

The branch of a ticket is `crew/<agent-name>/<issue-number>-<slug>`, where `crew/` is the default
`dev_branch_prefix`. The slug has only `A-Za-z0-9._-`, at most 100 characters, no leading `-` or
`.`, and no `..`. `done` refuses any other branch with `evidence-branch-name`, except an adopted
branch. crewboard quotes a branch name for the shell and encodes it in URL paths. The PR body
says "Closes #<n>" or the cross-repo form. No agent pushes to a protected branch.

## Merge

`crewboard merge <issue> [--method squash|merge|rebase]` (coordinator). The checks, in order:

1. The ticket, as for `verify`: Review, no open question, no owner-route `done`.
2. `AUTHORITY.md`: `merge` in `needs_owner` is `authority-needs-owner`, and
   `coordinator_may_merge: false` is `authority-merge-not-allowed`
   ([Contradicting keys](board.md#contradicting-keys-in-authoritymd)).
3. The protected paths, after the PR read and before any CI read. The refusal names
   `crewboard close <n>`. Then the signed guard of the ticket, against the same file list
   (`guarded-path-changed`, [Guarded paths](#guarded-paths)).
4. The evidence: a passed `verify` of the latest `done` (`merge-verify-required`); the PR of
   that `done`, open (`merge-pr-not-open`), in a repo of the initiative, and closing the ticket;
   its head at the evidence SHA (`evidence-head-moved`); green CI, or `CI: none`. A local-run
   `done` passes only with `ci_mode: local` and a coordinator `coordinator-local-gate:` line on
   the same head.
5. The mergeable state. `clean`, `has_hooks`, `unstable` and `blocked` go on. `unknown` is read
   up to 4 times, 2 s apart. Any other state is `pr-not-mergeable`. For `draft` the text asks to
   mark the PR ready. Else it names the dev's next command,
   `crewboard done <n> --pr <url> --sha <new head>`. On `dirty`, `merge` first posts one signed
   `request` to the assignee to rebase.

The merge is the first write, because it cannot be undone. The call carries the verified SHA, so
GitHub refuses a moved head (`merge-head-moved`). A forbidden method is `merge-not-allowed`.
GitHub's "not mergeable" answer maps to the same refusal as step 5. Then crewboard deletes the
PR branch (same repo, under `dev_branch_prefix`, not protected), writes Done, and posts a signed
`info` to the dev. A failure after the merge is `merge-done-ticket-open`; the repair is
`close <n> --verified`. Every other refusal leaves the PR and the board as they were.

## Ticket split

One ticket is one PR. A ticket with independent causes would block its finished part, so
`crewboard ticket split <issue> --title T --body-file F` (coordinator) moves the open part to a
new ticket. The old ticket must be open, In Progress or Blocked (`split-not-in-progress`), with
an Agent (`split-no-agent`). `coordinator_may_split_tickets: false` refuses it
(`authority-split-not-allowed`). The new ticket must pass the checks of `ticket new` and `assign`.
A refusal writes nothing. Then:

1. The new ticket gets the file text and `Split from: <repo>#<n>`, and the signed Gate of the
   old ticket if the file has none. It also gets the signed guard of the old ticket as `Guard:`
   lines, unless the file has `Guard:` lines of its own. As for the Gate, the body of the old
   ticket is read only when its log has no signed assignment with a Gate; an assignment
   without a `guard:` line hands on no guard.
2. The old body gets one line `Split off: <repo>#<new> - <title>`.
3. The new ticket goes into the queue of the same agent.
4. A signed note on the old ticket says where the open part went and to run `done` on the old
   ticket for the finished part.

The old ticket keeps its status. A Blocked old ticket goes to Review with `done`, without a
`take`. The proof is the `Split off:` line and the signed split note of a coordinator together;
anyone who can edit the issue can write the line alone. Every step is idempotent: a rerun finds
the new ticket by the `Split off:` line or by its title and `Split from:` line, and runs only the
missing steps. Another title is another split.

## Workflow files: the owner route

An agent token has no `workflow` scope: a token that can write workflows can read the secrets of
the repository. So a dev agent delivers a change to `.github/workflows/**` as a patch.

1. **Mark.** The body line `Route: owner-workflow` marks the route; a `Scope:` line does not.
   `assign` adds `route: owner-workflow` and `patch: docs/patches/<issue>-workflow.patch` to the
   signed assignment.
2. **Delivery.** The dev agent pushes everything but the workflow files, and puts the workflow
   change into the PR as `docs/patches/<issue>-workflow.patch`.
3. **Route of `done`.** Workflow files in the PR: normal route. The patch file in the PR: owner
   route, marked or not. Marked but neither: `workflow-needs-owner`, and the text says not to
   block.
4. **No closing keyword.** On the owner route, `done` refuses a PR whose title or body closes
   this ticket (`owner-route-closing-keyword`). A merge of the patch-only PR would close the ticket
   while the workflow is unchanged. The PR says `Refs #<n>`. A keyword is `close`, `fix` or
   `resolve` in any form and case, with an optional colon, before `#<n>`, `<owner>/<repo>#<n>` or
   the issue URL.
5. **Record.** `done` posts the `done` with `owner-route: <patch>` and one `question` to the owner
   that starts with `owner-route: <patch> sha=<head>`. It sets `needs-owner` and moves the ticket
   to Review. The question holds the commands to apply the patch on the branch, and says not to
   merge the PR as it is. A second `done` on the same head sends no second question.
6. **End.** The owner applies the patch, pushes, answers, and merges by hand. Then the coordinator
   runs `crewboard close <n>` ([Close after an owner merge](#close-after-an-owner-merge)).
   `verify`, `merge` and `close --verified` refuse an owner-route `done` with
   `verify-owner-route`.

**Safety net.** The owner may merge the patch-only PR before the patch is applied. A Done ticket
is a finding when the latest `done` is on the owner route with the patch of this ticket, its PR is
merged, the content check of [Close after an owner merge](#close-after-an-owner-merge) fails, and
no answer follows an `owner-route-merged` question for that PR. Any owner message settles it.

The interactive coordinator's `poll` and `watch` then post one `question` to the owner that
starts with `owner-route-merged: <PR URL>`, reopen the issue, and set `needs-owner`. A step that is
in place is skipped. The Status stays Done; the owner moves the ticket
([Owner move](#owner-move)). The headless `tick` only logs the finding. At most 10 Done tickets
are judged per run, and the state cache skips a judged ticket until its board item changes.
