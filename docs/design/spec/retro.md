# Retrospective report

Part of the [crewboard specification](README.md).

`crewboard retro [--since <time|duration>] [--json | --draft-rules] [--initiative <name>]` reads
the signed log of the tickets and prints a retrospective report. It is an [extension](../../guides/extensions.md):
no ticket needs it to reach Done, and the skill tells no agent to run it. The code is
[retro.rs](../../../src/retro.rs) (what counts; pure) and [ops/retro.rs](../../../src/ops/retro.rs)
(the reads and the output).

## Read-only

`retro` writes nothing: no comment, no board field, no cursor and no state file. It makes no
model call. A headless coordinator may run it.

## Who may run it

Every reader of the board: the owner, the coordinator, a dev agent. `retro` opens the board as
`status` does. In the config dir of an agent it uses the config and the token of that agent. In
any other config dir it uses the board config of that dir and the token of the caller. It asks
for no role, because the report holds only what the comments of the repos show to every reader.

## What counts

Only a message that passes the trust filter of `status` and `mine` counts
([Signature](messages.md#signature)): a valid signature of a sender that the owner approved,
posted by the account of that sender, not edited, and no copy. A comment without a signature,
a comment of a foreign account and a signed text on another issue count nowhere.

One exception: a message that fails only the replay window counts too. Such a message has a
signed time that is too far from the creation time of its comment: the clock of the host was
wrong, or GitHub stamped the comment late. It is still the sender's own message, and a retro
gives it no authority. A copy of it does not count: the first comment with a signature counts,
every later one is dropped. The report states how many such messages it counted
(`outside_window`).

The sender decides who did an act:

- An assignment, a reassign, a verify result and a close count only from a coordinator.
- A `done` counts only from the assignee at that time, only with evidence, and only while the
  ticket has not ended. This is the rule of the ticket log
  ([Status flow and writers](tickets.md#status-flow-and-writers)): an owner move or a new
  assignment opens an ended ticket again.
- A park (`parked for #<n>:`) counts only from that assignee too. The same text of another
  agent is a plain `blocked` message.
- A late note counts only as a message to the owner, from the coordinator or a dev agent.
- A ticket is an issue with a signed assignment. Any other issue counts nowhere, with one
  exception: [merged work without an assignment](#dropped-with-a-merged-pr).

## The period

Without `--since`, the report covers every ticket. `--since` takes a time
(`2026-10-16T08:00:00Z`) or a duration back from now (`36h`, `7d`). It selects tickets, not messages:
a ticket is in the report when an agent message on it was created at or after that time. The
whole log of each selected ticket counts, so the numbers of a ticket stay true.

## The report

The text and `--json` hold the same data. In JSON, each listed event has the ticket, the URL
of its comment, the time, the sender (`from`) and the addressee (`to`). The text names no
agent: a retrospective looks for classes of causes, and a ranking of agents hides them.

| Section | Content |
|---|---|
| Volume | The first and the last message time, the tickets with an assignment, the delivered tickets (at least one `done`), the [merged work without an assignment](#dropped-with-a-merged-pr). |
| Expected and received | Each step of the flow against the step before it: a `done` for each assigned ticket, a verify result for each `done`, a merge for each ticket whose latest verify result is a pass. For each step the received count of the expected, the gap, and the part of the gap on tickets that have not ended, listed with the message that waits. [Expected and received](#expected-and-received) has the definitions. |
| Verify | The tickets with a verify result. The tickets whose first result is a pass, with their share; when accepted fails exist (below), a second figure counts a ticket whose first result is an accepted fail as passed. The tickets with a fail and the number of fails, each with and without the accepted fails. The tickets that went back two times or more (two or more fails that are rework). The passes whose local-run line the tool wrote (`verify --run-check`), against all passes: how much of the verify work a machine decides. |
| Gates | The tickets by the kind of their signed Gate: the `gate:` line of the latest assignment, never the issue body. `ci` is the typed CI-only Gate that the [headless coordinator](agents.md#headless-coordinator) can verify and merge; every other text is "another Gate". For each kind: the tickets and the share whose first verify passed. The share of `ci` tickets says how much of the work CI alone can decide. |
| Verify fails by class | For each class: the count and the fails (ticket and URL). The text lists the latest 5 fails of a class and then the line `... and N more (--json lists all)`. The same limit holds for every list of the text. `--json` lists all. |
| Repeated faults | The review fails that are rework, by the tag of their note. A tag is the word in brackets at the start of the note of `verify --fail` (`[formatter] ...`: lower-case letters, digits and `-`, at most 24); a failed check of the tool has the tag `check-<name>`, and a flaky fail of a check of the tool (a pass, then a fail on the same commit, [`check_passes`](ci.md#a-check-that-must-pass-more-than-once)) has the tag `flaky-check` (a later run that exited with a code that shows a failure; a time limit, a signal, 126 or 127 keep the tag `check-<name>`). The text lists each tag with 3 fails or more with its fails, then the tags below 3 with their counts, then the number of review fails without a tag. `--json` has `tags.rows` (every tag) and `tags.untagged`. The section is left out when no review fail exists. [From a repeated fault to a rule](../../guides/lessons.md) says what the owner does with it. |
| Rules | For each entry of `rules:` of `AUTHORITY.md`: the review fails of its tag that are rework before and after the day of the rule, with the tickets with a verify result in each window, `review due` from the review day on, and the owner text as quoted data. The section is left out when `rules:` has no entry. [Rules](#rules) has the definitions. |
| Checks that never failed | The checks of the tool with signed runs on 5 or more commits, no failed run and no red proof, the most commits first. Such a check may test nothing. [Checks that never failed](#checks-that-never-failed) has the definitions. |
| Rounds | The 5 tickets with the most fails that are rework. |
| Andon | The questions to the owner, to the coordinator and to another agent. The round-limit stops (text: `round-limit stops`, JSON: `andon.round_limit_stops`): the questions to the owner that a coordinator posted at the [round limit](tickets.md#round-limit), found by their fixed first line. Each stop is also a question to the owner. The `blocked` and the parked messages. The question to the owner that is still open, for each ticket that has not ended. |
| Refusals mentioned | For each [refusal id](../../reference/refusals.md) that a dev agent names as a whole word in a `question`, `blocked` or `report` message: the count and the messages. A refusal of the CLI is not on the board, so this is its only trace. |
| Flow | The reassigned tickets, the dropped tickets, the tickets [dropped with a merged PR](#dropped-with-a-merged-pr), the closes by kind, the late notes. The median and the 90th percentile of the hours from the first assignment to the first `done`, and from the first `done` to the close. |
| Outcome | The merged tickets. How many of them came back after the merge, and how many a commit of the default branch reverts. The tickets with an owner comment, and the wait for the answer to a question to the owner. The tickets that repair another ticket, and the tickets found during other work. [Outcome](#outcome) has the definitions. |
| Review modes | For each review mode (`tool`, `ci`, `model`, `attended`): the verify passes and the fails, and the merged tickets whose merge relied on a pass of that mode, with how many came back and how many were reverted. Then the merged tickets without such a pass. [Review modes](#review-modes) has the definitions. |
| Suggestions | Always the last section. Fixed thresholds over the counts of the sections above: a rule candidate, a rule to look at again, a check that never failed or is flaky, a slow step, a long owner wait, a group whose merged work comes back, review fails without a tag, a review mode that holds up badly. `none` when no threshold fires. [Suggestions](#suggestions) has the definitions. |

The median of an even number of values is the mean of the two middle values. The 90th
percentile is the value at position `ceil(0.9 n)` of the sorted values. A close is counted for
a ticket that the log still shows as ended; a ticket that the owner moved back is open.

### Dropped with a merged PR

A PR that another account than the owner merged, without a passed verify, gives no Done. The
coordinator can only drop such a ticket, and the drop note records the PR
([a drop that records a merged PR](tickets.md#a-drop-that-records-a-merged-pr)). The work is
delivered all the same, so the report does not hide it among the drops:

- **Dropped with a merged PR** (text: `dropped with a merged PR`, JSON: `flow.dropped_merged`):
  the dropped tickets whose drop note has the lines `pr:` and `merge-commit:`. Each of them is
  also a dropped ticket (`flow.dropped`) and a close of the kind `dropped`. It is no merge close:
  it accepts no `head-moved` fail and gives no time from `done` to close.
- **Merged work without an assignment** (text: `merged work without an assignment`, JSON:
  `merged_unassigned`): the same drop note of a coordinator on an issue without a signed
  assignment. Such an issue is no ticket. It is in this number and in no other.

Both numbers count only an issue that the log still shows as Dropped, and only the note that
dropped it. Both read only the signed note. `retro` asks GitHub for no PR, and it asks for
commits only to find a revert ([Outcome](#outcome)). A drop note without
these lines, as every build before this one wrote it, is a plain drop. Both numbers rank no
agent.

When the period has no ticket, the text prints the line of the merged work without an
assignment only when that number is not 0. The exit code stays 1.

### Expected and received

A count of what arrived does not show what is missing. A dead or silent agent leaves no
message, so the other sections count less and look complete. This section counts each step
against the step that made it due. It reads the messages that the other sections read and
names no agent.

- **done** (JSON: `expected_received.done`): the tickets with an assignment are expected; a
  ticket with at least one `done` of its assignee is received. The same numbers as Volume. A
  `done` before a reassignment counts as received too, also when the new assignee has not
  delivered yet. A waiting ticket is listed with its latest assignment.
- **verify result** (JSON: `expected_received.verify`): each `done` is expected; it is received
  when a verify result of a coordinator follows it before the next `done` of the ticket. A
  `done` that the next `done` replaced before any verify result is not expected: the new head
  is what the coordinator verifies. A waiting ticket is listed with its latest `done`.
- **merge** (JSON: `expected_received.merge`): a ticket whose latest verify result is a pass,
  and that pass comes after the latest `done`, is expected; a fail that is
  `accepted-after-head-moved` is skipped, as in [Review modes](#review-modes). A pass before
  the latest `done` is for an earlier head: no merge is expected until a verify result answers
  the new `done` (the verify row shows that gap). It is received when, after that pass, a
  close says the PR is merged or a drop records a merged PR. A waiting ticket is listed with the pass.

The gap of a step is `expected - received`. Its part on tickets that have not ended (the
log does not end them in Done or Dropped) still waits: the text lists it with the URL of the
message that waits, at most 5 per step, as every list. The part on tickets that ended is only
counted: such a ticket closed another way, for example a drop without a `done`, or a merge
without a verify result. `--json` has for each step `expected`, `received`, `missing` and
`waiting` (every event).

### Outcome

A merge is not proof that the work was right. This section counts what the log and the default
branch show after the merge, and how much the owner had to do. Like every section, it counts
tickets and names no agent.

A **merged ticket** (JSON: `outcome.merged`) is a ticket with at least one close that says the
PR is merged (`merge`, `close`, `close --verified`), or with a drop whose note records a merged
PR. A merged ticket that was dropped later is still a merged ticket.

- **Came back** (text: `came back after the merge`, JSON: `outcome.came_back`): the merged
  tickets that a message opened again after such a close. The messages that open an ended
  ticket are those of the ticket log
  ([Status flow and writers](tickets.md#status-flow-and-writers)): an owner move, and from a
  coordinator a board announcement, an assignment, a reassign or a failed verify. The event is
  the first such message. A ticket counts one time. The share is of the merged tickets. A plain
  drop that was opened again does not count: that is a changed decision, not wrong work.
- **Reverted** (text: `reverted on the default branch`, JSON: `outcome.reverted`): the merged
  tickets whose merge a commit of the default branch reverts. The close note of a merge has
  the lines `pr:` and `merge-commit:`. The note of `close --verified` has no `pr:` line; its PR
  is the PR of the latest `done` before the note. A commit reverts the merge when its message
  has one of these texts:
  - `This reverts commit <sha>`, anywhere in the message, where `<sha>` is the merge commit of
    the note or its first 12 hex digits or more;
  - a line that starts with `Reverts <owner>/<repo>#<n>`, `Reverts #<n>` or
    `Reverts https://github.com/<owner>/<repo>/pull/<n>`, where this is the PR of the ticket.
    `#<n>` without a repo is a PR of the repo of the commit. A `.`, `,`, `)`, `:` or `;` after
    the reference does not matter.

  The commit and the PR are in the same repo. A former name of the main repo (`former_repos`
  of `AUTHORITY.md`) counts as the main repo, in a note and in a commit message. A ticket
  counts one time; the event is the close note, and in JSON it has the earliest commit that
  reverts the merge (`revert.sha`, `revert.at`).

  `retro` reads the commits of the default branch of each repo of the initiative with such a
  merge ([Cost](#cost)). The window of a merge starts at the latest `done` of the ticket
  before the close note, because the merge cannot be older than the delivery. Without such a
  `done`, it starts at the close note. The window of a repo starts at the earliest of these
  times.

  Each repo is judged on its own:
  - The share is of the merged tickets with a known PR or merge commit in a repo whose commits
    were read (JSON: `known`).
  - When the read of a repo fails, or its list is too long, the tickets of that repo are in
    neither number. The report prints all the same and has one line for the repo:
    `reverts not read in <repo>:` with the cause and the start of the window. For a list that
    is too long, the line names `--since`. JSON: `reverted.unread` has the repo, the reason
    and the start of the window (`since`); `reverted.read` is `true` only when this list is
    empty.
  - A ticket whose PR is in a repo that is none of the initiative is not looked up. The line
    counts such tickets (`N in a repo outside the crew, not looked up`, JSON: `outside`).

  A report without a merged ticket needs no read, and `read` is `true`.
- **Owner comments** (text: `tickets with an owner comment`, JSON: `outcome.owner.touched`
  and `outcome.owner.comments`): the tickets with at least one comment of the owner account
  without a crew header, of all tickets of the report. Only a comment after the first
  assignment of the ticket counts: the talk before it is not work on the ticket. A comment
  after the close counts, because the owner had to look at the ticket again. A command of the
  owner (`/crew ...`) is such a comment. Then the median and the 90th percentile of the number
  of these comments on a ticket that has one. The median of an even number of tickets is
  rounded down.
- **Owner wait** (text: `wait for the answer to a question to the owner`, JSON:
  `outcome.owner.wait`): for each question to the owner of the section Andon, the hours from
  the question to the first later message that closes it: a comment of the owner, or an answer
  of a coordinator with the line `withdraws: question`. The median and the 90th percentile are
  over the questions. A question that no message closed is left out; the section Andon lists
  the open ones.
- **Origin links** (text: `tickets that repair another ticket` and `tickets found during other
  work`, JSON: `outcome.origins`): the tickets by the signed `origin:` line of their latest
  assignment ([Origin links](tickets.md#origin-links)). The issue body is never read.
  - **Repairs** (JSON: `origins.repairs`): the tickets with `origin: repairs <ticket>`, of all
    tickets of the report. Of these, the count that repair a merged ticket of this report
    (`merged`), and the count that repair a ticket that is no ticket of the report
    (`unknown`): its log is not in the read (for example before `--since`), or it has no
    signed assignment. Such a repair counts in neither `merged` nor the rest. Each event is the
    assignment that signs the line, with the ticket that it names (`origin`) and `merged`
    (`true`, `false`, or `null` for unknown).
  - **Found during** (JSON: `origins.found_during`): the tickets with
    `origin: found-during <ticket>`, of all tickets of the report. Each event has `origin`.

  The text lists each ticket as `#<n> repairs #<m>` (with ` (merged)` for a merged one) or
  `#<n> found during #<m>`, with the URL of the assignment.

Known limits:

- With `--since`, a revert of a ticket that has no agent message in the period is not seen.
- A revert before the delivery is not possible. A commit whose committer date is older than
  the delivery is not seen.
- A revert that a later commit reverts again still counts.
- A merge close with no `pr:` line, no merge commit and no `done` before it gives no revert:
  the ticket is a merged ticket, but it is not in the share.
- An answer that the owner gives outside the ticket is not in the log. Such a question counts
  as open, or its wait ends at a later comment of the owner.
- A revert PR that was never merged is not counted. A later ticket that repairs the work counts
  under Origin links only when its assignment signs `origin: repairs <ticket>`.
- A repaired ticket is compared by the current name of its repo: a former name of the main
  repo (`former_repos`) is the main repo. A value of an `origin:` line that this version cannot
  read counts nowhere.

### Review modes

Each verify result was judged in one of a few ways. This section shows which kind of judgment
holds up after the merge. It adds no line to a message: the mode comes from the lines that a
verify result already carries.

Only a verify result of a coordinator has a mode, with the trust filter of
[What counts](#what-counts). The mode of a verify result is the first of these that applies:

1. **`model`**: the result has a valid stamp `unattended: <n>/<budget>`
   ([unattended coordinator](agents.md#unattended-coordinator)).
2. **`tool`**: the result has the line `coordinator-local-gate: tool-run ...`
   (`verify --run-check`, and `tick` for a Gate `checks: ...`), or it is the fail that `tick`
   writes when a check did not pass (the note starts with
   `the tool ran the checks of the Gate: check `).
3. **`ci`**: the whole note of the result is the note of `tick` for a Gate `ci`
   (`tick: Gate is CI only; evidence and CI checked by verify`): the last line of the result
   is `note: ` with this text, and the result has no other `note:` line. CI decided, and
   nothing else.
4. **`attended`**: any other result. It is the verify of an attended coordinator. crewboard
   cannot tell a person from an interactive model session, so the mode does not say which.

The order answers the question of the section: does a judgment that is not a machine check
hold up? A stamp names who decided. A stamped result that also ran the checks of the tool is
a verdict of the unattended coordinator, so it counts as `model`, not as `tool`.

Only the tool writes the notes of `tool` and `ci`, and their texts never change: `retro`
reads old messages. A text that a person or a model passes in (`--body`, `--local-run`, the
text of `say`) is refused with `text-reads-as-act`, in every config dir, when a line starts
with `the tool ran the checks of the Gate: check`, or when the whole text is the note of the
tick.

For each mode, the text and `--json` give:

- **passes** and **fails**: the verify results of that mode in the period;
- **merged**: the merged tickets of [Outcome](#outcome) whose merge relied on a pass of that
  mode. That pass is the latest verify result before the first close of the ticket that says
  the PR is merged (or a drop that records a merged PR). A fail that is
  `accepted-after-head-moved` is skipped: the result before it counts. When the result is a
  fail, or when no result comes before the close, the ticket counts in **merged without a
  pass**;
- **came back** and **reverted**: those of the merged tickets that Outcome counts as came back
  and as reverted. The section takes these numbers from Outcome and does not compute them
  again. "Came back" in Outcome is about the first merge. A revert counts under the mode only
  when the reverted merge is the first merge of the ticket. A revert of a later merge has its
  own line, `reverted after a later merge (under no mode)`, shown only when it is not 0. So the
  rows, the merged tickets without a pass and this line add up to the numbers of Outcome. Each
  repo is judged as in Outcome: when the commits of a repo were not read, or a ticket is in a
  repo outside the crew, the line `reverted counts only the repos whose commits were read (see
  Outcome)` follows.

The text names no agent and no message text. The section is left out when the period has no
verify result. `--json` has `review_modes.rows` (one row per mode: `mode`, `passes`, `fails`,
`merged`, `came_back`, `reverted`, and `came_back_or_reverted`: the merged tickets that came
back, were reverted or both, each ticket once), `review_modes.without_pass` (`merged`, `came_back`,
`reverted`) and `review_modes.reverted_later_merge`. Whether every repo was read is
`outcome.reverted.read`.

Known limits:

- A `verify` of a `ci` ticket in a headless config dir by the command itself (not by `tick`)
  has no note and no stamp: it counts as `attended`.
- A merge that relied on a pass of an earlier `done` counts under that pass.

### Rules

The owner turns a repeated fault into a rule and records it in `rules:` of `AUTHORITY.md`
([board](board.md#authority), [From a repeated fault to a rule](../../guides/lessons.md)).
This section shows whether the fault of each rule fell after the rule. The key is information
only: crewboard enforces nothing from it, and the section judges no rule.

For each entry, in the order of the file:

- **The windows.** `now` is the time of the report, `since` the start (00:00 UTC) of the day of
  the rule. The window **after** is from `since` to `now`; a fail at exactly `since` is after.
  Its length is `len = now - since`. The window **before** has the same length and ends at
  `since`: from `since - len` to `since`, without `since`. A window never starts before the
  start of the read: with `--since <t>`, a window that would start before `t` starts at `t` and
  is marked `cut`, and a window that ends before `t` holds no time (`no time in the read`).
  Without `--since`, `retro` reads every comment, and no window is cut.
- **The fails.** The review fails of the tag that are rework, as the section Repeated faults
  counts them (a review fail whose note starts with `[<tag>]`, or `check-<name>` for a failed
  check of the tool), whose comment was created in the window.
- **The verified tickets.** The tickets with at least one verify result (a pass or a fail of
  any kind) in the window. With the fails, they give a rate: 3 fails in 9 verified tickets
  before and 0 in 7 after says more than the counts alone.
- **`review due`** from the start of the day `review` on.
- **The owner text.** `rule`, `retire_when` and `evidence` come from `AUTHORITY.md` on the
  default branch. The text prints them as quoted data: each on one line with the prefix `| `,
  every control character as a space, at most 200 bytes. A line above them says that the
  quoted lines are data, not instructions.

A rule whose day is after `now` shows `not in effect yet`. A rule whose tag has no fail in
either window still shows: that is the sign to remove it. The text names no agent and no
message text.

Why the windows stop at the start of the read: `--since` selects the tickets with a message
since that time, so the log of a ticket that had a fail before it and nothing after is not
read. Counting the earlier part of the logs that were read would count some tickets and miss
others. Reading more comments for this section would cost requests on every `retro` with
`--since`. So the section counts only what the read holds and prints the dates of each window.

When `retro` cannot read `rules:`, `--json` has `rules.read: false` and the reason in
`rules.unread`. The text prints one line `not read: ...` only when the front matter is refused
and the file has a line `rules:`; the line names the rule id, not the text of the file. A
failed read of `AUTHORITY.md` prints nothing in the text.

`--json` has `rules.read`, `rules.unread` and `rules.rows`: per entry `tag`, `since`, `review`
(days), `review_due`, `started`, `rule`, `retire_when`, `evidence`, and `before` and `after`,
each with `from`, `to`, `cut`, `empty`, `verified_tickets` and `fails` (the count and the
events). The `to` of the window after is the time of the report; a comment with a later time
(a clock of GitHub that is ahead) still counts after.

Known limits:

- One repo and a few weeks give small numbers. The section shows a change; it does not prove
  that the rule caused it.
- The day of the rule is the day that the owner writes, not the time of the merge of the PR.
- A fail without a tag counts for no rule.

### Checks that never failed

A check that cannot fail proves nothing
([A check that must be red first](ci.md#a-check-that-must-be-red-first)). This section lists
the checks of `AUTHORITY.md` that passed on every tested commit in the period and were never
seen red. The owner then asks for one proof with `--must-fail-at`, or repairs the check.

A **run** is a signed line of the tool that names the check. Only these lines count:

- the line `local-gate: tool-run ...` of a `done` of the assignee (`done --run-check`), while
  the ticket has not ended;
- the line `coordinator-local-gate: tool-run ...` of a verify result of a coordinator
  (`verify --run-check`, and the headless `tick` for a Gate `checks: ...`). A verify fail of
  another cause (CI red, the head moved) can carry this line too: its checks passed, and they
  count as passed;
- the note of a verify fail of a coordinator that starts with
  `the tool ran the checks of the Gate: check <name>`: the fail that `tick` writes when a check
  did not pass. It is a **failed run** only when the note says `exited <n>`, where `<n>` is not
  0, not the code of a signal (129 to 192) and not 126 or 127 (a shell could not run or find a
  program). These are the codes that a red run of `--must-fail-at` does not take either. A
  check that the time limit stopped, or a note with such a code, shows nothing about the
  commit: it is no run.

A verify result copies the `local-gate:` line of its `done`. The copy is the run of the `done`,
so it does not count again. The trust filter of [What counts](#what-counts) applies: a line
without a valid signature, or from a sender that may not do the act, counts nowhere.

The report counts **commits**, not lines: the tested commit is the one of `clean checkout of
<sha12>` in the line, or of `on a clean checkout of <sha>` in the note. All runs of one check
on one commit are one commit: the `done` and the verify of the same head, and a second delivery
of that head. A line without a commit counts as a commit of its own; the tool always writes the
commit, so such a line is rare. For each check, the report counts the commits, the commits
with a failed run, and the commits with a **red proof**: a line of a coordinator with the clause
`; red at <sha12>` of `--must-fail-at`. The red proof of a `done` is the claim of the maker, so
it does not count; the coordinator runs the same proof with its own `verify --run-check
--must-fail-at`.

A check is listed when it ran on 5 commits or more, with no failed run and no red proof. Below
5 commits, a row of passes is what a sound check shows for careful work, so the list stays
short. The limit is a constant of the code (`NEVER_FAILED_FROM`), like the limit 3 of the
section Repeated faults.

Each repo is judged on its own, as in [Outcome](#outcome): a check of the same name runs on
other code in another repo. The repo is the repo of the PR that the message names (the ticket
repo when it names none). A former name counts as its current repo. A run in a repo that is
none of the initiative counts nowhere, as Outcome does not look such a repo up.

The text lists each such check with its commits and the URL of its latest run. A check of
another repo than the main repo has `in <repo>` after its name. The section is left out when
the period has no signed line of a check run, like the section Repeated faults. When it has
such lines and no check is listed, it has one line `none`, as the sections Rounds and Refusals
mentioned have, with the reason in brackets: no line named a check, or no check met the rule.

A **flaky fail** is a failed run whose note has the flaky clause of
[`check_passes`](ci.md#a-check-that-must-pass-more-than-once): a run of the check passed, and a
later run on the same commit exited with a code that shows a failure. The tool writes the
clause only for such a code, so a flaky fail is always a failed run. For each check with flaky fails
the section has one more line: `flaky: <name> passed and then failed on <n> commit(s)`, with the
URL of its latest run. The same fails count under the tag `flaky-check` in Repeated faults, and each one cost the
ticket a repair round. A
check is the problem there, not the work of the dev: the owner repairs the check or its host.
`--json` has `checks.rows` (every check with a run in a repo of the initiative: `repo`,
`check`, `commits`, `failed`, `red`, `flaky`, `never_failed` and the `latest` event),
`checks.never_failed_from` and `checks.unnamed`.

Known limits:

- An attended `verify --run-check` or `done --run-check` whose check fails writes nothing: the
  refusal `check-failed` stops the command. Such a failed run is not seen. A check that failed
  only there can be listed.
- A failed run of `tick` names only the check that failed. The checks that ran before it in
  the same run are not counted.
- A line that is too long names only the count of its checks (`40 checks rc=0`). It counts for
  no check. The text and `checks.unnamed` give the number of such lines.
- A line with a check name of another form than a name of `AUTHORITY.md` is not read as a line
  of the tool, and counts nowhere. The tool never writes such a line.
- `crewboard check` writes nothing, so its runs are not seen.
- A review fail with a typed tag such as `[check-tests]` is the text of a coordinator, not a run
  of the tool. It does not count here (it counts in Repeated faults).

### Suggestions

The section applies fixed thresholds to the numbers that the report already has. It sends no
request, makes no model call and writes nothing. The owner decides what to do; a suggestion
changes nothing by itself. The thresholds are constants of
[retro.rs](../../../src/retro.rs), like the 3 of Repeated faults. The code of the rules is
[retro/suggest.rs](../../../src/retro/suggest.rs).

| Kind | Fires when | Evidence it cites | What it suggests |
|---|---|---|---|
| `rule-candidate` | A tag has 3 or more review fails that are rework, on 2 or more different tickets, `rules:` was read and has no entry for the tag, and a rule can name the tag. `flaky-check` is never a candidate: the check is the fault, not the work. | The tag, the fails, the tickets. | A rule from the table of [lessons.md](../../guides/lessons.md), and a draft entry of `rules:` (below). |
| `rule-review` | An entry of `rules:` is `review due` (always, also below the sample floor of the period). Or, with 5 or more verified tickets in each window: its tag has no fail in both windows, or its rate of fails after is not lower than before. | The fails and the verified tickets of each window; the reasons. | Look at the rule again: retire it, or make it stricter. |
| `check-never-failed` | A row of [Checks that never failed](#checks-that-never-failed) (5 commits or more). | The check, the commits, the latest run. | One red proof with `verify --run-check <name> --must-fail-at <sha>`, or a repair of the check. |
| `check-flaky` | A check has flaky fails on 2 or more commits. | The check, the commits, the latest run. | A repair of the check or its host. |
| `slow-step` | A spread of 5 or more tickets, and its 90th percentile is over 48 hours (assignment to the first `done`) or over 24 hours (first `done` to the close). | The spread, the tickets at or above the 90th percentile. | Smaller tickets, or a look at the schedule of the coordinator. |
| `owner-wait` | The 90th percentile of the wait for an answer of the owner is over `owner_wait_days` of `AUTHORITY.md` (3 without the file or the key), and the questions that waited longer are on 2 or more tickets. When `AUTHORITY.md` cannot be read or its front matter is bad, the limit is not known, and this kind does not fire. | The questions over the limit, the longest wait first. | Answers in one pass per day, or a rule that removes the cause of the questions. |
| `comes-back` | In one group, 2 or more merged tickets came back, were reverted or have a ticket that repairs them (`origin: repairs`), and that is 20 percent or more of the merged tickets of the group. A group is the kind of the Gate (`ci`, `checks`, `other`, `unsigned`, as in Gates) or the repo of the ticket. | The group, the tickets, the repairing tickets. | A check or a `protected_paths` glob for that group. |
| `untagged-fails` | 3 or more review fails that are rework have no tag, they are half or more of all such review fails, and they are on 2 or more tickets. | The fails. | A tag on each review fail (step 1 of [lessons.md](../../guides/lessons.md)). |
| `mode-holds-up-badly` | A review mode has 5 or more merged tickets, and 20 percent or more of them, and 2 tickets or more, came back or were reverted (each ticket once). | The counts of the row of Review modes; no event. | A check for the Gate, or a stricter mode (for example `unattended_coordinator: verify` instead of `verify-and-merge`). |

A suggestion never suggests a permission: no `coordinator_may_merge: true`, no wider
`unattended_coordinator`, no removed check, no lower `check_passes`, no removed protected path.

How the noise stays low:

- **Sample floors.** Each kind has the minimum counts of the table. A period with fewer than 5
  tickets with a verify result gives no `slow-step`, `comes-back` or `mode-holds-up-badly`, and
  a `rule-review` only when the review is due.
- **Two tickets at least.** A suggestion that rests on fails, questions or tickets that came
  back needs 2 or more different tickets. One ticket that fails three times is a problem of
  the ticket; the section Rounds shows it.
- **One suggestion per subject.** A tag with an entry in `rules:` gives `rule-review`, never
  `rule-candidate`. A flaky check failed, so it is never `check-never-failed`.
- **A read of `rules:`.** When `rules:` was not read ([Rules](#rules)), no `rule-candidate`
  and no `rule-review`: a rule may exist.
- **The order and the cap.** The order of the table first, so one kind with many rows cannot
  push the other kinds past the cap. In a kind, the most evidence first (the first count of the
  row: the fails, the commits, the tickets), then the order of the subjects.
  The text prints at most 10 suggestions and then `... and N more (--json lists all)`. `--json`
  lists all.
- **The cut of `--since`.** A `rule-review` that rests on a window that the start of the read
  cut says so: `a window is cut at the start of the read (--since)`, `cut: true` in JSON.
- **No names.** A suggestion names tickets, tags, checks, repos, steps and modes, never an
  agent and never the owner. It copies no note text.

Each suggestion in the text is one line `<kind> <subject> (<reasons>): <counts> (threshold:
<threshold>)`, then the fixed text of what it suggests, then its first 5 events (ticket and
URL) in the order of the suggestion: for `owner-wait` and `slow-step` the longest time first. `--json` has `suggestions.in_text` (10) and `suggestions.rows`, one row per
suggestion: `kind`, `subject`, `threshold` and `counts` (objects of numbers; a key that ends
with `_h` is in hours), `reasons`, `cut`, `advice`, `events` (ticket, issue, URL and time; no
sender and no addressee), and `draft` for a `rule-candidate`.

The draft of a `rule-candidate` uses only values that `retro` can prove: the tag, the tickets
and the UTC day of the report. The rule is a fixed placeholder, so no note text goes into it.
`crewboard retro --draft-rules` prints only these drafts as YAML, to paste into the front matter
of `AUTHORITY.md` in a PR:

```yaml
# paste the entries under rules: in AUTHORITY.md; at most 50 rules
rules:
  - tag: formatter
    since: 2026-12-01  # the day of the report: write the day of the merge
    review: 2026-12-31  # since + 30 days
    evidence: "#41, #44, #47"
    retire_when: "no formatter fail in 30 days"
    rule: "TODO: the owner writes the rule"
```

`evidence` lists each ticket once, a ticket of another repo as `<owner>/<repo>#<n>`; a longer
list is cut after a whole ticket and ends with `, ...`, at most 200 bytes. The draft parses with
the parser of `rules:`. The placeholder parses too, so it does not stop a paste by itself: the
owner writes the `rule` line in the PR. `--draft-rules` prints nothing and exits 0 when no
draft exists, also with no ticket in the period. When `rules:` was not read ([Rules](#rules)),
no draft is made, and one line on stderr says so, with the reason; the exit code stays 0. It cannot be used with `--json`. `retro`
writes no file itself.

Known limits:

- A threshold is a rule for a look, not a statistical test. A wrong threshold makes noise, not
  a wrong act.
- The 90th percentile is a nearest rank, so the tickets "at or above" it are at least one.
- A ticket that repairs a ticket outside the report counts for no group.

### Classes of a verify fail

`verify` writes each `failed:` line, in the signed result and in its own answer, from a fixed
text, and `retro` reads the class from the same text ([verify_fail.rs](../../../crates/crewboard-protocol/src/acts/verify_fail.rs)).
A new failure of `verify` does not compile without a class.

| Class | The failure |
|---|---|
| `review` | The Gate check of the coordinator failed (`verify --fail`): free text. A fail without a `failed:` line is `review` too. |
| `head-moved` | The PR head is not the commit of the evidence. |
| `accepted-after-head-moved` | A `head-moved` fail that was accepted (below). |
| `ci-red` | CI is not green. |
| `ci-missing` | No CI run counts for the commit. |
| `ci-evidence` | A finding about a CI run that the evidence names. |
| `ci-unreadable` | CI cannot be read. The text of older builds (`CI cannot be read: ...`) has this class too. |
| `ci-none-undeclared` | The evidence says `ci: none`, the ticket does not. |
| `local-gate` | A local gate without its line, or on a board that needs CI. |
| `pr-closed` | The PR is closed without a merge. |
| `pr-repo` | The PR is not in a repo of the initiative. |
| `other` | A text that this build does not know. |

A fail with failures of two classes is in both classes and counts as one fail.

A fail is `accepted-after-head-moved` when both of these hold:

1. `head-moved` is its only class. A fail that also has a review text or another machine
   class stays rework.
2. The next verify result of the ticket is a pass, or the ticket closes as merged
   (`merge`, `close`, `close --verified`, or a drop whose note records a merged PR), and no
   other verify fail comes in between. A `done`
   in between does not matter: the dev agent runs it again for the new head.

Then nobody had to change the work: the head moved because somebody updated the branch, and
the change was accepted as it was. This is an artifact of the flow, not rework. A fail that
another fail follows, and a fail of a ticket that is dropped without a merged PR or still
open, stays
`head-moved`. The report shows the fails with and without the accepted ones, and the rounds
leave them out.

## Exit codes

0 with a report. 1 when no ticket is in the period ([exit codes](../../reference/exit-codes.md)).
`--draft-rules` exits 0, with or without a draft.
3 when the request budget of the account is below the reserve during a read with `--since`
([Cost](#cost)).
A bad `--since` is a usage error (64), before any request. A comment list over the page limit
is a usage error too ([Cost](#cost)): a feed of more than 400 pages (about 40000 comments of
one repo, or that many since `--since`), or one ticket with more than 5000 comments. The
text names `--since`.

## Cost

`retro` sends at most 5 requests for the login of the token, the board, `AUTHORITY.md`, the
registry issue (one more for each 100 comments after the first 100) and the agent items. Then:

- Without `--since`: one request for each 100 comments of each repo. A repo with more than
  5000 comments is read in windows
  ([Polling and rate limits](events.md#polling-and-rate-limits)), at most 400 pages.
- With `--since`: one request for each 100 comments of each repo that changed since that time,
  and one request for each 100 comments of each issue that has a crew message among them.
  Before the read of each such issue, `retro` stops with exit 3 (`request budget: ...`) when
  the account has fewer than 500 REST requests left, as the read of the whole feed does
  ([Polling and rate limits](events.md#polling-and-rate-limits)).

An edited comment of the owner account costs one more request for its editors, as in every
command that reads comments.

For the reverts of the section [Outcome](#outcome): one request for each 100 commits of the
default branch of each repo of the initiative that has a merged ticket, from the start of the
window of that repo. This read follows at most 10 pages for each repo, that is 1000 commits.
It is the only read of commits, and `retro` reads no PR. A report without a merged ticket sends
no such request. The section [Checks that never failed](#checks-that-never-failed) reads the
signed lines in the comments above and sends no request of its own. The section
[Review modes](#review-modes) reads the verify results in the same comments and the numbers of
Outcome: no request of its own. The section [Expected and received](#expected-and-received)
reads the messages in the same comments: no request of its own. The origin links of
[Outcome](#outcome) read the assignments in the same comments: no request of its own. The section [Rules](#rules) reads `rules:` from the text of
`AUTHORITY.md` that `retro` reads anyway, and the verify results in the same comments: no
request of its own, with or without `rules:`. The section [Suggestions](#suggestions) reads
only the numbers of the report and `owner_wait_days` of the same text: no request of its own.

This read is soft, and each repo is judged on its own. When the read of a repo fails, or when
the repo has more than 1000 commits in its window, the report prints without the tickets of
that repo in the count of reverts (exit code as before, nothing on stderr). The line of the
repo has the cause; for a list that is too long it names `--since` as the way to a shorter
window. Each page of this read is asked for one time: `retro` does not repeat it after a
failure and does not wait for a rate limit, as it does for the reads that the report needs.
