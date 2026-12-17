# Events and polling

Part of the [crewboard specification](README.md).

## `watch` semantics

- It reads the cursor from the agent item. It returns **every** event after the cursor
  that concerns this agent: messages addressed to it, to `all` or to its role;
  assignments; status changes of its tickets; owner messages; registry changes.
- It never waits for a specific message, file name or ticket: such a wait fails silently when the
  name changes.
- It advances the cursor only after printing the events, so a crash cannot lose them.
- Output: one block per event, human-readable by default, `--json` for programs.
- It sends heartbeats while it waits.
- Events are hints. The truth is the board plus the signed log: an agent that misses an event
  reads the state again and does not depend on the event.

## Status changes by GitHub automation

A built-in project workflow can write `Status` behind crewboard
([Built-in project workflows](board.md#built-in-project-workflows)). Without a mark, the watch
reports its write as an ordinary `status-changed`, and the coordinator cannot see that no
crewboard command made it.

1. The `creator` of a field value is not the last writer: it still names
   `github-project-automation` after an agent account set the value again. Only the issue timeline
   names the real actor: `GET /repos/{o}/{r}/issues/{n}/timeline`, event
   `project_v2_item_status_changed`, field `actor.login`. The automation shows there as
   `github-project-automation[bot]`.
2. A `status-changed` event is explained when a signed crewboard message of a trusted agent is
   on the same ticket among the fresh comments of the same cycle. The crewboard commands that
   write `Status` post such a message on the ticket (for example `take`, `done`, `block`,
   `assign`). A crewboard write without one costs one timeline read and gets no mark. The
   agent's own writes give no event at all.
3. For an event that is not explained, `poll` and `watch` read the timeline of that one issue:
   one timeline read per event, one REST call for each 100 timeline events. If the last
   `project_v2_item_status_changed` names the automation, the event text ends with
   `(by GitHub automation)`. Example: `status Blocked -> In Progress (by GitHub automation)`.
4. No mark when the actor is another account, when the timeline has no status event, or when the
   timeline has more than 50 pages (the newest events are on the pages that are not read). A
   read error leaves the event as it is and prints one line on stderr. The cycle does not fail.
5. Call cost: no call in a cycle without a status change, no call for an explained event, no
   call in a peek (`poll --quiet`) and in `resume`, which compute the same events again at each
   call. One timeline read for each other `status-changed` event, once: the next cycle has the new
   snapshot and gives no event.

## Status against the signed log

Any agent token can write the board `Status`, so crewboard detects a Done or Dropped without
proof instead of preventing it. The coordinator's cycle (`poll`, `watch`) checks the tickets that
another writer moved to Done or Dropped since the last snapshot, the tickets that another writer
moved out of Done or Dropped (set back behind a close; both are final; the agent's own writes are
in its snapshot already), and the tickets that an earlier cycle could not settle. `status` and
`audit` check every Status.

1. One read of the comment list of that one ticket (up to 50 pages), then the judgement of
   `audit` and `status` (`ticket::log::status_contradicts`). No call in a cycle without such a
   move. A ticket that the cycle changed itself is skipped. A move out of Done or Dropped waits
   in a queue (state key `setback_queue`): a cycle reads at most 5 of them, the oldest first. A
   list with more than 50 pages cannot be judged: one `notes-not-checked` event (one owner
   report), and the ticket stays under check (a false Done too). It is read again when its board
   row changes and 6 hours after the last read, not in every cycle. A Done that the owner wrote by
   hand has no signed message, so it is reported too; the note to the owner says so.
2. A legitimate command changes the field a moment before it posts its message, so a mismatch
   seen once is kept (state key `status_pending`) and judged again at the next cycle. It is
   reported when it is still there and the item has been quiet for 60 s.
3. The report is ONE signed `info` to `owner` in the registry issue, with the line
   `event=<repo>#<n>/status@c-<id>` (the repo in lower case; `<id>` is the comment id of the
   latest signed message of the ticket), and ONE `status-mismatch` event for the coordinator.
   The key is read back from the registry issue, as for the security events, so a restart or a
   lost cache repeats nothing. A board that flips between statuses gives one report; the owner
   hears again only after a new signed message on the ticket. The cycle writes nothing to the
   board.

## Polling and rate limits

- Default interval 60 s, configurable. A rate limit answer is waited out at most 3 times,
  when it asks for at most 60 s; a secondary limit answer without a time means 60 s
  ([GitHub API notes](../github-api-notes.md)).
- `monitor` runs `watch` again after an exit 3 that can end by itself, with a growing wait,
  for at least 30 minutes
  ([exit codes](../../reference/exit-codes.md#commands-that-return-1)). The unattended wake
  has its own back-off.
- GitHub has no server-side filter for "items changed since" (`orderBy` accepts only
  POSITION, and the `updated:` filter has day precision). Each poll reads **all known
  items by id** in one GraphQL query (cost 1 point for up to 100 items)
  and compares `updatedAt` locally.
- An item's `updatedAt` does not change when an issue gets a new comment. Comments come
  from `GET /repos/{r}/issues/comments?since=<cursor>&sort=updated` per repo, with
  conditional requests (ETag). A `304 Not Modified` costs 0 primary rate-limit points
  .
- The feed is read newest first (`direction=desc`), in pages of 100, at most 50 pages. A new
  comment is then on page 1, so the ETag of page 1 covers the whole feed. A reader with a
  current cursor (`poll`, `watch`) gets one page or a 304.
- A feed of more than 50 pages is read in windows. The 50 pages hold the newest 5000
  comments; let `low` be the oldest change time among them. The older comments come oldest
  first (`direction=asc`), from the `since` of the caller, until a page has a comment that
  changed after `low` or the list ends. This read goes in windows of at most 50 pages. The
  next window starts one second before the newest change time of the window before it, so
  the comments of that second are read again and none is lost at the edge. A comment that two
  reads have is kept one time, with its newer copy. The readers of the whole feed (`status`,
  `audit`, `retro` without `--since`) need this on a repo with more than 5000 comments; they
  judge every comment. The cost is one request for each 100 comments and about
  one more for each window (61 requests for 6000 comments). `status` keeps a copy of the
  feed between two commands ([The local copy of the feed](#the-local-copy-of-the-feed)).
- Two bounds stop a feed read with exit 3 (`list too long: ...`). One feed read follows at
  most 400 pages over all its windows (about 40000 comments); the read of the whole feed by
  `status` and `audit` follows at most 2500 pages (about 250000 comments). Each bound is for
  one repo: a board with two repos can read two times as much. And a window must
  move forward: more than 5000 comments with a change time in the same two seconds are an
  error. A reader with a cursor or a `--since` reads less and goes on.
- The read of the whole feed keeps a reserve of the request budget. After each 50 pages it
  looks at the REST requests that the account has left (`x-ratelimit-remaining` of the last
  answer; no request is made for this). With fewer than 500 left it stops with exit 3:
  `request budget: the read of the comment feed of <repo> stopped after <n> pages: the account
  has <n> REST requests left until <time>, and this read keeps 500 for the other commands of
  the crew (...). Nothing was changed. Run the command again after that time`. So a
  `status --check` job, an `audit` and a second large repo in one hour cannot take the
  requests that `watch`, `tick` and `verify` of the same account need. A read from a cursor
  is short and has no such stop.
- As in every list that is read page by page, a comment that is deleted or edited while the
  read runs can move another comment over a page edge. The next full read has it.
- A comment with `updated_at != created_at` was edited. Its signature then fails the
  body hash, and crewboard treats it as invalid ([Signature](messages.md#signature)). An
  edited comment of the owner is judged by its editors: REST does not name them, so the
  feed reads them with one batched GraphQL query (`IssueComment.author`, `editor` and
  `userContentEdits`, each with its user id), only when an edited owner comment is in the
  batch. Every editor must have the user id of the author. Normal runs make
  no extra call. A failed read fails the poll, so the cursor does not move.
- Writes to project items can fail with "temporary conflict". crewboard retries them
  with backoff (at most 3 times) and then reports exit 3.
- Budget: 10 agents at 60 s should stay under 2,500 points per hour of the shared limit.
  `status` shows the remaining limit.

## Size limits

crewboard reads each list whole, up to a bound. Past a bound the command stops with exit 3
and `list too long: ...`; it never works with a cut list. The bounds that a long-lived board
can reach:

- **Board items: 10000.** The item listing of the board follows at most 100 pages of 100
  items. `status`, `prune`, `approve` (only when the Agent field is full) and
  `doctor --readiness` read it. `tick` reads it at every run on a board of at most 100
  listed items, and one time in each UTC day on a larger board
  ([What `tick` reads of the board](#what-tick-reads-of-the-board)). Every ticket and every
  agent is one item, so the count grows for the whole life of a board. GitHub itself allows 50000 items in one project, archived
  ones included. Archived items do not count for the bound of crewboard. Seen on GitHub,
  2026-12:
  1. The item listing leaves out an archived item (`ProjectV2.items` returns only items
     that are not archived, unless the query asks for them). `items.totalCount` still counts
     it. crewboard reads `totalCount` in one place: `init` asks whether the board is empty,
     and a board with only archived items is not empty.
  2. A read by id returns an archived item with its field values and `isArchived: true`.
  3. A field write to an archived item fails: GraphQL error type `VALIDATION`, message
     `The item is archived and cannot be updated`.
  4. "Restore" on the page "Archived items" of the project brings the item back.

  So the owner archives items by hand on the board before it has 10000 items:
  - **Archive the item of a ticket that ended** (Status Done or Dropped, or the issue
    closed). `status`, `status --check`, `tick`, `retro`, `audit` and `prune` give the same
    output and the same exit code as before (`tick` reads such an item by id once). They find a ticket by its issue and read its
    item by id, and none of them writes to the item of an ended ticket. One effect stays: when
    the Agent field is full, `approve`, `assign` and `reassign` look only at the listed items
    to see which Agent options are in use, and an archived ticket can still carry an option.
    So they compare the item count of the project (`items.totalCount`, archived items
    included) with the size of the listing. While the count is higher, they remove no option
    and refuse with `agent-field-full`; the coordinator then runs `prune`, which reads every
    ticket by id ([Option limit](board.md#option-limit)).
  - **Do not archive agent items.** They are few, so the archive gains nothing. For an
    agent that left or was rejected, `status` only names the item in a line
    `archived agent items (not in the listing, read by id): <n> [<ids>]` and does not count
    it as missing. But when that agent joins again from its config dir, `join` writes to
    the old item, and that write fails. For an agent that did not leave, each
    heartbeat and each other write to its item fails. `status` marks such an agent below
    that line, and `status --check` counts it (`agent-item-archived`).
  - **Do not archive the item of an open ticket.** `tick` does not handle a ticket whose
    item is archived: it does not verify it or merge it. It names the ticket instead. A tick
    that reads the listing reads by id the item of each ticket of its local index that the
    listing leaves out (one request per 100 such items). A tick that reads no listing
    ([What `tick` reads of the board](#what-tick-reads-of-the-board)) has read these items
    by id already. An archived item of an open
    ticket gives one line at every tick, `archived item: <repo>#<n>: the board item <id> is
    archived (Status <status>), ...`, and one signed `info` to the owner in the registry
    issue (`event=archived-item:<item id>`, posted once for an item). An archived item of an
    ended ticket is noted in the state of the config dir and is not read again, so the
    archive of ended tickets costs one read once. The index holds the tickets that this
    config dir has seen (its scans of the open issues, its own commands). A tick that
    reads the listing makes no scan for this: a ticket that the config dir never saw gets no
    line from it. A tick that reads no listing finds such a ticket by its issue and names
    it. `status --check` is the complete check on every board. Every write to the item
    fails. `status` still shows the
    ticket, with a mark below its line, and `status --check` counts it
    (`ticket-item-archived`). `doctor --readiness` does not count it.
  - A command that merges a pull request, closes an issue or posts a signed message before
    its field write reads the item by id first and is refused with `item-archived` (exit 2)
    when the item is archived: `merge`, `take`, `block`, `ask` on a ticket in work, `done`,
    `close` in each form, `reassign`, `assign` and `verify --fail`. Nothing is merged, posted
    or written, and the text names the item and the fix. `merge` reads the item again right
    before the merge call, so an item that is archived meanwhile is refused too. A `verify`
    that passes writes no field and is not refused.
  - Each other write to an archived item (a heartbeat, `join`, `order`, `move`, a write
    after an archive between the check and the write) is refused by GitHub and ends the
    command with exit 3. The text names the item, the field and the fix:
    `GitHub GraphQL error: the board item <id> is archived, so GitHub refuses the write of
    its field <field> ("The item is archived and cannot be updated"). The owner restores the
    item on the board: project menu "Archived items", then "Restore"`.
  - The GitHub workflow "Auto-archive items" is not this. It archives by a filter and at a
    time of its own, also an item of a ticket in work, so `doctor` warns when it is on
    ([Built-in project workflows](board.md#built-in-project-workflows)).
- **`prune`: about 4900 tickets.** `prune` reads the comment list of each ticket, open or
  closed: about one REST request for each ticket. An account with 5000 REST requests in one
  hour gets a rate limit answer near 4900 tickets, before the list of the tickets reaches its
  own bound of 5000.
- **Open tickets: 5000 in one repo.** The list of the open tickets follows at most 50 pages
  of 100. The same bound holds for the open pull requests of one repo.
- **Comments of one ticket: 5000.** The comment list of one issue follows at most 50 pages.
- **Registry issue: 2480 comments**, then the owner moves it to the next issue
  ([Registry chain](board.md#registry-chain)).
- **Comment feed of a repo:** read in windows, with the bounds in
  [Polling and rate limits](#polling-and-rate-limits).

### What `tick` reads of the board

On a board with more than 100 listed items, the cost of a tick follows the number of the
tickets that did not end. It does not follow the number of items that the board ever had.

**Small board.** A board with at most 100 listed items is read whole at every tick: one item
listing, then each listed item by id. The listing is one page, so this costs 2 requests, and
the tick sees every change of the board at once. The count is the one of the last whole
read. Archived items do not count. The rest of this section is about larger boards.

**The whole read.** The first tick of a UTC day reads the whole board: one item listing,
then each listed item by id (one request per 100 items for each of the two). It is the tick
of the daily digest, which counts every item. A tick also reads the whole board when its
state does not name the day of the last whole read (a new config dir, a state of an older
version, a lost state), or when the state names another project (the node id of the project
is stored with the day). A listing past its bound stops this tick with `list too long`, as
before. The day is written only after a whole read, so each later tick reads the whole board
again until one read is complete.

**The read without the listing.** Each other tick reads these lists, each one whole or not
at all:

1. The open `crew:work` issues of each repo (one request per 100 issues), and the 30 closed
   ones that changed last (one request per repo). More than 5000 open `crew:work` issues in
   one repo stop the tick with `list too long` (exit 3).
2. The comments of each issue of these lists that the local index does not know, for the
   signed `info` message with the item id. So the tick finds a ticket that its config dir
   never saw by the issue, as `status` does. An issue without such a message is no ticket.
   The state notes it with its `updated_at`, and the tick reads its comments again only when
   that value changes (a new comment changes it). The whole read of the next day empties
   these notes. When the list has open issues without a ticket, the tick prints one line:
   ``open `crew:work` issues without a signed info comment that names a board item: <n> (...)``.
3. By id (one request per 100 ids): the items of the index tickets that did not end, and
   the items without a ticket that the last whole read found with a Status that is not
   Done or Dropped (an item that a person put on the board).

**An ended ticket** has the Status Done or Dropped and a closed issue. For a Done ticket the
owner-route check of that state of the item must also be complete
([Workflow files: the owner route](tickets.md#workflow-files-the-owner-route)). The tick
notes the item of an ended ticket in the state of the config dir when it reads it. A tick
without the listing does not read a noted item, with two exceptions: the issue is in the
list of the open `crew:work` issues, or it is one of the 30 closed ones that changed last.
Such an item is read, and the tick notes it again when the ticket has still ended. The whole
read of the next day writes the list new. The same rule holds for the archived item of an
ended ticket.

**What is read at every tick.** A ticket is read at every tick, with any Status, when its
issue is open, has the label `crew:work` and has a signed `info` message that names the
item. So a Status that a person writes by hand on such a ticket is seen at the next tick,
and an ended ticket whose issue is opened again is read again at the next tick.

**An item that is gone.** The item of each ticket with an open issue must be in the answer
of the read by id. When it is not (somebody removed the item from the project, or removed it
and added the issue again, which gives a new item id), the tick reads the whole board in the
same run and prints `the board item <id> of the open ticket <repo>#<n> is not on the board:
this tick read the whole item listing`. The index forgets that ticket, and the next tick
reads its signed `info` message again. While that message names an item that is not on the
board, each tick reads the whole board.

**A failed read stops the tick** with exit 3, before it handles a ticket and before it
writes its state. The tick never works with a part of a list. This holds also for the
comments of one issue that the index does not know: while that read fails, each tick without
the listing stops. The whole read does not need these comments.

**What waits for the next whole read** (at most one UTC day):

1. A change of the item of an ended ticket while its issue stays closed and is not one of
   the 30 closed issues that changed last. Example: a person moves a Done ticket back to
   Review by hand and does not open the issue. An account that can write the board and the
   issues can do this on purpose. The effect is that the tick does not handle that ticket
   until the next whole read; it gives the account no merge and no verify.
2. An ended ticket whose issue is opened again without the label `crew:work`. The list of
   the open issues does not name it.
3. An issue whose signed `info` message did not verify at the first read (for example its
   sender was approved later) and that did not change since. It is noted as "no ticket".
4. A ticket whose issue was closed before this config dir saw it, when the issue is not one
   of the 30 closed ones that changed last.
5. A Status on a board item without a ticket that the last whole read did not find with
   such a Status (a draft that a person adds and moves to Review). The tick only prints
   one `left for the interactive coordinator` line for such an item.

**Cost.** Requests for the board items and the search for new tickets, with one repo and
fewer than 100 open `crew:work` issues:

| Board | Each tick up to 0.29.0 | First tick of a UTC day | Each other tick |
|---|---|---|---|
| 40 items, 10 open tickets | 2 GraphQL | 2 GraphQL | 2 GraphQL (the whole board) |
| 300 items, 10 open tickets | 6 GraphQL | 6 GraphQL | 1 GraphQL + 2 REST + U REST |
| 5010 items, 10 open tickets | 102 GraphQL | 102 GraphQL | 1 GraphQL + 2 REST + U REST |

U is the number of issues in the two issue lists that the index does not know and that are
new or changed since the last tick: one read of the comments for each. A known ticket and an
unchanged issue without a ticket cost nothing. The other reads of a tick (the registry, the
agents, each Review ticket) did not change.

## The local copy of the feed

`status` judges every comment of each repo of the board: the security scan, the count of
foreign comments, and the board Status against the signed log. A read of the whole feed costs
one request for each 100 comments. So `status` keeps the comments and reads only the changes.

**The file.** One file for each repo: `<config-dir>/state/feed/<owner>.<repo>.json` (lower
case), mode 0600, written atomically (temp file, rename) under the lock `<file>.lock`. It has
a format version, the repo, the start time of the last full read, and for each comment what
GitHub gave: id, issue, author login and user id, the two times, the body, the URL and the
node id. It has no verdict and no editor of a comment. The trust state (registry, former
names, maintainers) is read from GitHub at each call, and each comment is judged again at each
call. The editors of an edited maintainer comment are read from GitHub at each call too.

**The read of the changes.** `since` is the newest change time in the copy less 21 minutes
(1260 s: where a feed read of `watch` starts before its cursor, the 60 s overlap of the cursor
plus the 20 minutes for copies). The read is newest first with the ETag of the last such read.
A feed without a change costs one conditional request (a 304, 0 rate-limit points). A comment
that comes again (an edit moves `updated_at`) takes the place of its older version.

When the answer fits on one page (fewer than 100 comments changed since `since`), it is the
complete list from `since` on. A comment of the copy that changed after `since` and that the
answer does not have was deleted, and it leaves the copy. An answer of more than one page
removes nothing: an edit or a delete during the read can move a comment over a page edge, so
a comment that is absent can still exist. And the ETag is the one of the first page: with
more than 100 comments in the 21 minutes, a 304 does not show a deletion on a later page.
In both cases the deleted comment stays until the next full read.

**Deleted comments.** GitHub does not list a deleted comment as a change, and crewboard knows
no exact count of the comments of a repo. An older comment that was deleted is therefore seen
only by a full read. Three rules bound this:

1. A copy is used for 24 hours after the full read that made it. Then the next `status` reads
   the whole feed again.
2. `status --full` reads the whole feed now.
3. `status --check` and `audit` always read the whole feed. `--check` decides with its exit
   code, and `audit` is the deep check. `audit` does not read or write the file; a full read
   of `status` writes a new copy. `audit --since <time> --recent-only` is a limited read that
   the caller asks for by name: it reads the feed from 20 minutes before that time, never the
   file, and its output names what it did not judge
   ([The limited read of `audit`](security-details.md#the-limited-read-of-audit)).

The text of `status` says which read it was, in one line:

```text
feed: cached; last full read 2026-12-14T08:00:00Z. A comment that was deleted after that time can still count; `crewboard status --full` reads all comments again
feed: read in full from GitHub
```

`status --json` has `feed`: `cached`, `last_full_read` (null for a full read) and `notes`.
With more than one repo the time is the oldest of the copies.

What a copy with a deleted comment changes in `status`, until the next full read: a deleted
foreign comment or a deleted invalid message is still counted (an alarm that is too much), and
a deleted signed message still counts for the Status of its ticket. If somebody deletes a
signed `done` and the board stays in Review, a full read shows the mismatch and the copy does
not. `status` never raised an event for a deletion: the coordinator sees a deleted note of
its own in `poll` and `watch`, from its own memory and the comment list of the ticket
([Deleted notes](security-details.md#deleted-notes)), and that check does not use the copy.

**Other limits of the copy.** Each one ends at the next full read.

- The login of an author is the one at the time of the read: a renamed account has its new
  login in the copy only after a full read.
- A full read can miss a comment at a page edge, when another comment is deleted or edited
  during the read. Without a copy the next `status` had it. With the copy it stays missing
  until the next full read. No changed file is needed for this.
- A comment that appears with an old `updated_at` is not in a read of the changes. This may
  be so for the comments of an issue that was transferred from another repo (not verified).
- A repo that was deleted and made again under the same name keeps the old comments.
- A copy without a comment is not used: the next read is a full read. When more comments
  changed since the last read than a read from a time follows (400 pages), `status` makes a
  full read and says so in the `feed:` line.

**A file that is not usable.** The file is local input, and crewboard does not trust it. A
load checks the size (at most 512 MiB), that it is a regular file, the version, the repo and
every field of every comment (ids one time, times that parse and are not after now, plain
text in author, URL, node id and ETag). One fault makes the whole file unusable: `status`
reads the whole feed, writes a new copy and names the reason in the `feed:` line. A file is
never used in part. The reason is printed in visible ASCII only (any other character is
`?`), because it can hold text of the file. A file with a read time in the future is written
over like any other file that is not usable. A copy that cannot be written is a note in the
same line, and the next `status` reads in full again.

**Who reads it.** Only the report of `status`. `poll`, `watch`, `tick`, `assign`, `take`,
`done`, `verify`, `merge`, `close`, `retro`, `audit` and `status --check` do not
(`tests/feed_copy_readers.rs`). So no crewboard command decides from the copy. A reader of
the report can: a person, or the model of a coordinator that reads `crewboard status` and
then chooses `verify` or `assign`. A reader that must be sure uses `status --full`. What a
changed file can do is in [Security](../../guides/security.md#residual-risks).

**Two commands at once.** Each one writes a whole copy. The copy of the later full read
stays, and of two copies of the same full read the one that was read later. The command whose
copy did not stay says so in its `feed:` line.

**Cost** (the fake GitHub of the tests, 6000 comments, one repo, `status --json`): the first
read on a host 71 requests (61 for the feed); with a copy and no change 11 requests (1 for the
feed, conditional); with a copy and 10 new comments 11 requests (1 for the feed). The first
read and each full read print one line to standard error for each 5000 comments
(`reading the comment feed of <repo>: <n> comments so far`). A repo with 40000 comments costs
about 400 requests for a full read: once on a new host, once each 24 hours for `status`, and
at each `audit` and `status --check`.

## Event checkpoints and `done`


A dev agent reads its events once, at the start of a wake, and then works for up to an hour. A
coordinator message that arrives during the wake is seen only at the next wake. Two measures
close the gap.

1. **Checkpoints in the skill.** Before each `git push`, before `done` and before the wake
   ends, the agent runs `crewboard poll --quiet`. On exit 0 it runs `crewboard watch --timeout 1m`
   and handles the new events first. A push is not a crewboard command, so only the skill can
   ask for the checkpoint there.
2. **The `done` check.** `crewboard done` looks for events of this agent that are not read yet:
   the feed read of `poll --quiet` with the same filter as `watch`, newer than the event cursor
   (the board `Cursor` field, or the local cursor of a headless config dir, see [Headless coordinator](agents.md#headless-coordinator)). If there
   are some, it refuses with rule `unread-events` (exit 2), names the count, the classes and each
   event (sender, kind, time, URL, and the first lines of the text as in
   [Unread messages on a ticket](#unread-messages-on-a-ticket), item 3), writes nothing, and
   says: handle the events, run `crewboard watch --timeout 1m`, then run `done` again. The check runs before the first write of `done`
   (before the heartbeat refresh too).
3. **`--override-unread`.** The flag passes the check. The signed `done` message then has a last
   line `override: unread-events (comments 123, 456)` with the ids of the unread comments. It
   also covers the unread messages of the ticket itself ([Unread messages on a ticket](#unread-messages-on-a-ticket), same flag), because those are
   a part of the same events.
4. **What counts.** Verified agent messages and owner comments that the `watch` filter delivers
   to this agent, on any ticket: coordinator messages, `answer` and other replies to an `ask`
   or a question, and owner comments that name the agent or that are on a ticket of the agent
   (the ticket of the `done`, and the tickets that the cache shows as the agent's).
   **What does not count:** the agent's own messages; old liveness traffic (pings and pongs of old coordinators);
   board-derived events (assignment and status changes); the events of the duties, among them
   `stale-work` and `ci-finished`; security events and forged or edited comments. The
   `ci-finished` event of the head that `done` names is the reason to run `done`, so it must not
   block it. The check never runs the duties, so no such event can block (test).
5. **`take` marks as read.** As for `take` in [Unread messages on a ticket](#unread-messages-on-a-ticket), the messages of the ticket of the `done` that stand
   before the agent's own ack (the `take`) count as read. The ack is found in the same feed read.
6. **No cursor.** An agent without a readable cursor never watched; the check passes.
7. **Read-only.** The check never moves a cursor, never saves an ETag, and never changes the
   state cache. `poll` (without `--quiet`) and `watch` stay the only commands that move the cursor.
8. **Cost (measured with the fake GitHub, one repo, one ticket).** One `poll --quiet` makes 6
   requests: REST 3 (`GET /users/<owner>`, the registry comments, the comment feed) and GraphQL 3
   (agent items and ticket rows). An unchanged feed is
   a 304 and costs no primary rate-limit point. The `done` check adds ONE REST read to what
   `done` reads anyway: the comment feed of each linked repo. It makes no ticket read, no PR
   read and no CI read. A refused `done` makes 5 requests: REST 3, GraphQL 2.

## Unread messages on a ticket


An example: the coordinator posted a decision. One minute later the dev agent, still inside a
wake that began before the answer, posted a report that waited for that decision. The agent reads
new events only at its next wake, so every such crossing costs one poll interval.

1. **The check.** `say`, `done`, `block` and `ask` look for unread messages on the ticket they
   post to. A message is unread when it is addressed to the sender and is newer than the sender's
   cursor ([`watch` semantics](#watch-semantics)). "Addressed to the sender" is decided by the same filter as `watch`:
   `to` is the sender, `all` (not from the sender), or `coordinator` for the coordinator. An owner
   comment counts when it names the sender (`-> agent`), and when the ticket is assigned to the
   sender. For `done`, `block` and `ask` the assignment is the `Agent` field of the loaded ticket.
   For `say` it is the cached ticket index (no extra call); a ticket that is not in the cache
   does not count as held.
2. **What does not count.** A message to another agent, a message to the owner, the sender's own
   messages, a message on another ticket, a message older than the cursor, and unsigned,
   foreign, edited or forged comments. The last ones are security events, not messages.
3. **The refusal.** Rule `unread-message-on-ticket`, exit 2. The text names each unread message:
   sender, kind, signing time and URL. It also shows the text, so the agent needs no extra
   `watch` call to read it: for the first 5 messages the first 3 non-blank lines, each cut to
   200 characters (`[...]` marks a cut line; a line `[... n more line(s) at the URL]` marks a
   cut text). Each line of the text has the prefix `    | ` (item 10). A later message gets its sender line only. It says: handle them, run
   `crewboard watch --timeout 1s` (it marks them as read), then run the command again, or pass
   `--override-unread`. The command posts nothing and changes no status.
4. **`--override-unread`.** The flag passes the check and records the override in the signed message:
   a last body line `override: unread-message-on-ticket (comments 123, 456)` with the ids of the
   unread comments. In `done` the line stands after the evidence lines; the evidence parser reads
   only `pr`, `sha`, `ci` and `ci-sources`, so the line does not change the evidence (unit test).
   The line is added only when an unread message existed. The command also prints a `note:` line.
5. **The cursor does not move.** The check only reads. A refusal and an `--override-unread` post leave the
   cursor as it was. Only `watch` and `poll` advance it, so the next `watch` still delivers the
   message.
6. **`take` marks as read.** `take` (also the resume after an answer) prints the messages for the
   agent that came before its own signed ack (sender, kind, time, first lines, URL). The check
   treats every comment up to the agent's latest own ack on that ticket as read. Messages after
   the ack follow the cursor rule. The watch cursor does not move, so `watch` still delivers
   those messages once.
7. **Only tickets.** The check applies only to an issue with a board ticket item: the ticket index
   has it, or the coordinator's signed info comment with `item=PVTI_...` is on it. The registry
   issue and every other issue are never guarded.
8. **Cost.** `done`, `block` and `ask` use the comments that they load anyway. `say` makes one
   extra read of the ticket's comments (the ticket's comment list is not loaded by `say`
   otherwise). An agent without a cursor (never watched) or with an unreadable cursor passes.
9. **A headless config dir.** A headless config dir never moves the cursor, so the check has its
   own mark there: per ticket the highest comment id and the latest update time that a refusal
   showed. The refusal shows the messages that the mark does not cover (at most 5 per run) and
   says "read these, then run the same command again". It names `crewboard mine <ticket>` for
   the full text and no URL. The same command then passes without a flag, until a newer message
   comes or an owner comment is edited. A mark counts in one model run of the unattended
   coordinator only. `--override-unread` is refused there (`headless-scope`). See
   [The model wake](agents.md#the-model-wake).
10. **Quoted text.** Each line of a message text in a refusal and in the output of `take` has
   the prefix `    | `, and a control character or a Unicode line separator in it is a space.
   So no line of a message text starts at column 0.

## Stale work


Two waits can last hours with no signal: a ticket whose CI is green for hours before it reaches
Done, and a ticket In Progress for hours with no pushed branch. The board must show both.

One table of expected times says how long each wait may last. One function finds the waits that
are over their time (late waits). One rule says who hears of a late wait. `status`, `poll`,
`watch` and the headless `tick` all use them.

1. **Waits.** Each late wait has a `since` time and an age.
   - `push` (event word `no-push`): the ticket is In Progress for longer than `push` and no branch
     `<dev_branch_prefix><agent>/<n>-...` is on GitHub ([Branches](tickets.md#branches)).
   - `done` (`green-not-done`): an open PR on such a branch has green CI (the judgement of [Evidence](tickets.md#evidence) and [Which CI runs count](ci.md#which-ci-runs-count))
     on its head for longer than `done`, and no signed `done` of the assignee names that head.
     The `since` time is when the last green part of the CI of that SHA completed.
     Not with `ci_mode: local` in `AUTHORITY.md`: there the CI of a head is no signal
     ([Local run](ci.md#local-run-ci_mode-local)).
   - `verify` (`review-not-verified`): the ticket is in Review for longer than `verify`. A ticket in Review waits
     for `verify`. A passing `verify` of the latest `done` on the CURRENT head of the open PR ends this wait: the
     verify report names that head (`head_now:`) and the PR still has it. A ticket that passed `verify` and waits
     for its merge (the coordinator holds it on purpose, or `merge` was refused for `mergeable=UNKNOWN`) is not late.
     A verify of an older head does not count: a push after the verify makes the ticket unverified again. The
     scan reads the ticket comments and the open PR list for a Review ticket that is over `verify`; a read that
     fails keeps the wait. A scan that cannot read (`poll` between two reads) raises no `verify` wait: the next
     reading scan judges the ticket, at most 5 minutes later. A wait that was told stays told. A ticket whose
     latest `done` of its assignee (the same `done` that `tick` reads; a `done` of another sender does not count) has a `protected-paths:` or `owner-route:` line has no `verify` wait: `verify` refuses it by
     design, and the `owner-merge` wait covers it. `status` shows the ticket as `verified, waiting for merge since <t>` (`--json`:
     `verified_waiting_since`; `waiting_for_verify` is then false). This is a display, not a late wait: no event,
     no note, no new table key. The headless `tick` reads no PR head: it takes any passing verify of the latest `done` as
     enough, and it tells the owner nothing of a ticket whose latest `done` has a `protected-paths:` or `owner-route:` line.
   - `take`: the ticket is Ready, assigned, and not taken for longer than `take`. Off by default (a sleeping agent is not a stall).
   - `answer`: the ticket is Blocked and its `blocked` message has no answer for longer than `answer`. On by default, after 4 hours.
   - `owner`: the ticket is Blocked and a question to the owner has no answer for longer than `owner`. On by default, after 1 day.
   - `owner-merge`: the ticket is in Review for longer than `owner`, and its latest `done` has a
     `protected-paths:` or an `owner-route:` line, so the owner merges. On by default, after 1 day (the `owner` time).
   - `heartbeat`: a running agent wrote no heartbeat for more than 3 intervals (late,
     [Fields](board.md#fields)). The `since` time is its last sign of life: the `Heartbeat` value,
     capped at the `updatedAt` of its item. If it never wrote one, it is the newer of its approval and
     its start. With no baseline at all nothing is judged. The wait of the coordinator is
     `heartbeat` at any age.
   - `dead`: a running dev agent wrote no heartbeat for more than 5 intervals. No ping and no pong
     is involved: the age of the heartbeat is the only input. The `since` time is the one of
     `heartbeat`. The interval is the heartbeat interval of the board (`heartbeat_interval` of the
     initiative file), not a key of `[late]`.
   - `wake failing` (event `agent-wake-failing`): not a wait of the table, but a finding of the
     coordinator cycle. The `Doing` field of a running agent holds the exact line
     `wake failing: <n> in a row since <since>, last <last> exit <rc>` (`<n>` at least 2,
     both times in UTC, `<rc>` 0 to 255), and `<last>` is not older than its `Heartbeat`. The
     wake of a scheduled agent writes it after the second failed wake in a row
     ([Failing wakes](../../guides/liveness.md#failing-wakes)). The coordinator gets ONE event
     (class LIVENESS, `kind: agent-wake-failing`) per streak: the `since` time of the line is
     the key in its memory. A line that is cleared or stale clears the memory. A dead agent
     gets the `dead` path instead: dead wins over failing. `status` shows the liveness
     `failing`, `status --check` names `agent-wake-failing`, and `assign` refuses the agent
     with `agent-wake-failing`. Text that is not exactly the line counts for nothing, and the
     shown text is made from the parsed values (no control characters, at most 160
     characters).
   The `since` time of a ticket in a status is the last change of its board item, as `age_s` of
   `status` shows it; for `answer` and `owner` it is the time of the question. A value that
   cannot be read gives no late wait; nothing is guessed.
2. **Table.** The optional table `[late]` of `.crewboard.toml`: `push` (default `2h`),
   `done` (`30m`), `verify` (`30m`), `escalate` (`30m`, item 8), `repeat` (`2h`, item 8), and the
   three waits for a person: `take` (off by default), `answer` (`4h`) and `owner` (`1d`, also the time of `owner-merge`). `take`, `answer` and `owner` also accept `off`, which turns the wait off; a key that is not set keeps its default. Each other value is a duration like `90`, `90s`, `30m`, `2h`; a bad
   value or an unknown key refuses the file. The older table `[stale]` (`no_push`, `green`, `review`,
   `escalate`, `repeat`) is still read and means `push`, `done`, `verify`, `escalate`, `repeat`.
   A file with both tables is refused with `late-and-stale-both-set`.
3. **`status`.** The section `late:` has a header with the number of late waits and the number of
   GitHub reads, then one line per late wait: the wait, the subject (ticket or agent), `since`, the age, the
   expected time and who is told now (`dev <agent>`, `coordinator`, `owner`, or `nobody yet`).
   The owner is named where item 8 says so; the `told` column shows the rule, not the delivery
   (the signed `info` of item 8 may be there already).
   With `--json`, the top level has `late` (a list of `wait`, `subject`, `since`,
   `age_s`, `expected_s`, `head_sha`, `pr`, `told`) and `late_github_reads`.
4. **`poll` and `watch`.** (`ci-finished` is in item 7.) One `stale-work` event (class TICKET, `kind: stale-work`) per wait and
   head SHA. The first line of the body is `stale-work: <case>` for the three old waits
   (`no-push`, `green-not-done`, `review-not-verified`) and `late: <wait>` for the others; the
   second line is `ticket: <owner/repo#n>`. The owning dev agent gets `no-push` and `green-not-done` for its own In Progress
   tickets (and `late: take` for its own Ready tickets). The coordinator gets `review-not-verified` for every ticket, and
   `late: answer`. The state cache keeps
   what was given (`<item id>|<case>` -> head SHA or `-`): a second poll says nothing, a new
   head SHA gives a new `green-not-done` event, and the entry goes when the ticket leaves the
   status of the wait. The coordinator also gets an escalated event for a dev
   wait (item 8). The state file keys `stale_seen`, `stale_checked`, `stale_tick_checked` and
   `stale_green` are read as `late_seen`, `late_checked`, `late_tick_checked` and `late_green`.
5. **Cost.** Tickets that cannot hold a wait cost nothing. `take` costs no read. `review-not-verified` costs the reads of the ticket comments (and the PR list) once per Review ticket over `verify`, in a reading scan only.
   For an In Progress ticket: one `matching-refs` read when it is over `push`; one PR list
   per repo; for the PR of the ticket the CI reads of [Evidence](tickets.md#evidence) (4 or 5) unless the green time of that
   SHA is cached; one read of the ticket comments when the CI is green long enough (`status`
   has them already); one read of AUTHORITY.md for the branch prefix. The waits `answer`, `owner`
   and `owner-merge` cost one read of the ticket comments each, and only while their time is not `off`. A wait that was given as
   an event for the current SHA is not read again. `poll` reads GitHub for the waits at most
   once per 5 minutes; between two reads it gives only `late: take`.
6. **What the agents do.** Dev, `no-push`: push, or `done`, or `block`. Dev, `green-not-done`:
   `done`, or push the rest, or `block`. Dev, `late: take`: `take`, or tell the coordinator why not.
   Coordinator, `review-not-verified`: `verify`. Coordinator, `late: answer`: answer the question, or tell the owner.
   Coordinator, escalated wait: see item 8.
7. **`ci-finished`.** A dev agent has no signal that the CI of its PR head has finished.
   Without one it waits in `gh run watch`, and a long runner queue uses up the wake. So `poll`
   and `watch` give one event `ci-finished` (class TICKET, `kind: ci-finished`) per PR head SHA.
   - **Who.** The dev agent that owns the In Progress ticket (the same PR match as for
     `green-not-done`: an open PR on a branch `<dev_branch_prefix><agent>/<n>-...`). The
     coordinator gets none, and `status` shows none. A ticket in Review gets none: its `done`
     is filed, so the next step is `verify`, and a red CI there is a merge matter ([Which CI runs count](ci.md#which-ci-runs-count)),
     not a wake of the dev. With `ci_mode: local` in `AUTHORITY.md` nobody gets it: the dev
     delivers with its local run ([Local run](ci.md#local-run-ci_mode-local)), and a check that
     runs anyway on a crew head (for example code scanning) is no proof of the tests.
   - **Fields.** The first line of the body is `ci-finished: <result>`, then `ticket:`, `pr:`
     (`owner/repo#n`) and `head:` (the full SHA). The result is `green`, `red` or `none`.
   - **Result.** The CI judgement of [Evidence](tickets.md#evidence) and [Which CI runs count](ci.md#which-ci-runs-count), not a new one. The CI is *finished* when every
     run, check and status of the head is completed. Then `green` is the judgement green, and
     `red` is any other judgement; the body names the first five reasons. A red run next to a
     queued or running one is not finished: the event waits for the last check. `none` means
     that no counted CI exists for the head (also: only information runs). GitHub needs some
     seconds after a push to register the runs, and then "no CI" looks the same. So `none` comes
     with the second "no CI" answer for the same head, one throttle period later. A run that
     shows up between the two gives its result instead. A CI source that cannot be read gives
     nothing, as in the waits.
   - **Cache and reads.** The state cache keeps `<item id>|ci-finished` -> head SHA (in
     `late_seen`). A second poll says nothing, a new head SHA gives a new event, and the entry
     goes when the ticket leaves In Progress. The reads are those of the waits (item 5): the PR
     list and the CI reads of [Evidence](tickets.md#evidence), kept for the run, so a head costs the same once for
     `green-not-done` and `ci-finished`. A head with its event is not read again. `ci-finished`
     has its own throttle, apart from the one of the waits: while the agent has a ticket In
     Progress, `poll` reads the PR list and, for a head without its event, the CI at most once
     per 60 seconds (`late_ci_checked`). A CI of ten seconds then gives its event within about a
     minute and not after the 5 minutes of the waits. The waits keep their 5 minutes. Nothing is
     read for a ticket that is not In Progress with an agent.
   - **Wake.** `poll --quiet` exits 0 for every event, so `crewboard wake` wakes the
     dev agent for this event with `CREWBOARD_WAKE_REASON=events`. No loop changes.
   - **What the agent does.** Push, then end the wake: do not wait in `gh run watch`. On
     `ci-finished green`: run `done` with the head of the event. On `red`: fix the cause and
     push (the next head gives a new event). On `none`: run `done` if the ticket declares
     `CI: none`; else check the workflow triggers. `green-not-done` stays the fallback for a
     `done` that was forgotten (`green` limit after the green time).
8. **Who hears.** One rule, `late::tells`. A wait that is over its expected time `E`
   goes to these ones:

   | Wait | Dev | Coordinator | Owner |
   |---|---|---|---|
   | `take`, `push`, `done` | at `E` | at `E + escalate`, again every `repeat` | never |
   | `verify` | never | at `E` | at `E`, when the coordinator is late (`heartbeat` or `dead`) |
   | `owner-merge`, `owner` | never | never | at `E` (default 1 day) |
   | `answer` | never | at `E` | at `E + escalate` |
   | `heartbeat` of a dev agent | never | never (shown only) | never |
   | `heartbeat` of the coordinator | never | never | at late (3 intervals) |
   | `dead` | never | the reassign to Backlog (an action, no message) | at dead (5 intervals) |

   A dev wait goes only to the dev agent first. If the dev does not act, or is not woken,
   nobody else sees it. So the coordinator's `poll` and `watch` give ONE event when a dev wait is
   still there `escalate` after its time. With the defaults, `no-push` reaches the dev at 2h and the coordinator at 2h30, and
   `green-not-done` reaches them at 30m and 60m.
   - **Keys.** `escalate` (default `30m`, the same for every wait) and `repeat` (default `2h`) in
     `[late]` (or `[stale]`). Same duration syntax and the same refusal of a bad value as the other keys.
   - **Event.** Class TICKET, `kind: stale-work`, `to` the coordinator. The first line of the
     body is `stale-work: <case>` (or `late: <wait>`), then these lines: `ticket:`, `escalated: true`, `agent:`,
     `age:`, `limit:`, `escalated after:`, and for `green-not-done` also `head:` (7 characters)
     and `pr:`. The line `escalated: true` is on its own line, so a prompt can match it. The dev's
     own event has no such line.
   - **When.** The wait holds (item 1) AND the ticket is In Progress for longer than
     `E + escalate` AND, for `green-not-done`, the CI is green for longer than
     `E + escalate`. The age of the ticket is a filter for the reads: a ticket that is too
     young for both waits costs no read.
   - **Once, and again.** The state cache of the coordinator keeps `<item id>|<case>|escalated`
     -> `<head SHA or ->|<time given>`. No event while the entry has the same head SHA and is
     younger than `repeat`. A new head SHA gives an event at once. The same wait gives one more
     event after `repeat`. The entry goes when the wait is gone (a branch is pushed, a `done`
     names the head, the CI is not green any more, no open PR) or when the ticket is not old
     enough any more or not In Progress. A read that failed neither gives an event nor removes an
     entry.
   - **Cost.** The coordinator reads with its own cache and throttle (at most once per 5 minutes),
     the same reads as the dev duty (item 5). Per due poll, for N In Progress tickets that are
     old enough: one AUTHORITY.md read, N `matching-refs` reads, one PR list per repo. Then, only for a ticket with an open PR on a crew branch:
     the CI reads of [Evidence](tickets.md#evidence) once per head (the green time is cached), and one read of the ticket comments per poll while
     the wait holds. For N = 3 candidates among 5 In Progress tickets the cost is
     1 + N + 1 reads; the two young tickets cost none. A dev and a coordinator on one host have separate caches, so both read.
   - **Headless `tick`.** `crewboard tick` logs one line per escalated wait:
     `left for the interactive coordinator: <ticket>, stale-work escalated: <case> for <age>, agent <agent>; ...`
     (`late: <wait>` instead of the `stale-work escalated` words for the waits `take` and `answer`).
     It writes nothing on the board or GitHub for these lines (the owner `info` of item 9 is the one write of the tick for late waits). It keeps its own entries (`...|escalated-tick`),
     so a line comes once per wait and head SHA and
     again after `repeat`. It has its own read throttle (`late_tick_checked`), apart from the one of `poll`. The tick resolves an old In Progress ticket that the cache does not
     know with the same scan as for a Review ticket.
   - **What the coordinator does.** Ask the agent with `say`, or `reassign` the ticket, or
     `ticket split` it when it is too big for one wake.
9. **The owner hears.** The owner column of item 8 is delivered as ONE signed `info` to
   `owner`: in the registry issue for a wait of an agent (`heartbeat`, `dead`), on the ticket for a
   wait of a ticket. The first line is `late: <wait> <subject>`. The next lines are
   `late-key: <wait>:<ticket or agent>:<since>`, `since: <utc>` and `next: <command or person>`.
   Then comes the text for a person: for the coordinator, that it shows no sign of life and that
   nobody assigns, answers or verifies until it is back, and the fix (restart the
   coordinator session, or `crewboard approve <agent> --role coordinator`); for `verify`, that
   the ticket was not verified and the coordinator is away, and the coordinator heartbeat; for
   `dead`, the report of the coordinator (`agent-dead: ...`). For `dead` the last part of the
   key is the heartbeat value that the agent was last seen with, so one dead episode has one key
   and an agent that comes back and dies again has a new one. The note
   changes no Status and refuses nothing.
   - **Who posts.** Whoever computes the wait and finds no signed `info` to `owner` with the same
     `late-key:` line in the log: the coordinator's `poll` and `watch` (the waits of tickets), the
     headless `tick` (a Review ticket that waits for `verify` while the coordinator is late), the
     coordinator when it reassigns the tickets of a dead agent, and a running dev agent in each
     cycle for a late coordinator (a dev agent never posts about itself, about another dev agent
     or about a ticket, and never does coordinator work). The coordinator never posts about
     itself. With no coordinator on the board, nothing is judged.
   - **Once.** The key holds the time since which the wait holds. A ticket that leaves Review and
     returns has a new `since`, so a new key. A coordinator that comes back writes a new
     heartbeat, so its next late period has another key. The key of a `verify` note also holds
     the baseline of the late coordinator, so a coordinator that comes back and goes away again
     on the same Review ticket gives a second note, and the same late period gives none. An
     agent that goes late and then dead gets two notes (`heartbeat` and `dead` have two keys).
     A signed `info` to `owner` with the key from any approved agent counts as posted; a plain
     comment with the same text does not.
   - **The race.** Two agents that compute the same wait at the same moment both find no note
     and both post. This duplicate is accepted and the only one: a check-then-post on GitHub
     comments cannot be atomic. On their next cycle all agents see the notes and post nothing.
   - **No wake.** The `heartbeat` note of a dev agent is no event: `poll --quiet` does not exit
     0 because of it, `watch` does not print it, and no model is woken. The agent writes one line
     to stderr.
   - **Cost.** No extra read for the agent waits: the `State` and `Heartbeat` are on the agent
     items that the cycle reads, and the approval is in the registry comments it loaded. The
     check for an earlier note reads the ticket comments (the `tick` has them already) and only
     when the owner must hear of a wait now.

## Event receipts


`poll` moves the cursor. Before it does, the wake writes the events of the poll to
`<F>.unhandled`, so a run that ends before F is written loses none: the next wake gets them at
the top of F. The wake removes `<F>.unhandled` when F is written. The poll of the events hook
(into F) and the poll at a budget stop (into `<F>.unhandled`) also write their events before the
cursor moves; when that write fails, the cursor stays and the events stay unread.

The cursor has also moved for an event that a wake with exit 0 did not act on. So
`crewboard wake` (with `--events-file F`) keeps a receipt of each event. It works for every
runtime, because it runs in the wake command of crewboard and in the CLI, not in a hook of the runtime.

1. **Delivered.** When the wake starts, the log has one line for each event that F hands to the
   wake: `event delivered to wake: <repo>#<n> <kind>`. An event without a ticket logs its kind only.
   A finished detached job logs `#<n> detached-job-finished`.
2. **Which events.** F holds the events of the first `poll`, any section that a hook appends later
   (`== Events delivered during the wake (crewboard poll, <utc>):`) and the lines of finished
   detached jobs (`detached job finished: ticket <n> ...`; only the ticket number is read, so the
   paths of the line may be absolute, as an older wake wrote them, or relative). The check reads
   all of them. It reads the blocks of the `poll` output
   (`== [n] LABEL ==`, then `from: ... to: ... kind: ...`, `where: <repo>#<n> ...`, `ts: ...`).
3. **What needs an action.** A ticket event `assignment` or `stale-work`; a message to the agent
   (not to `all`) of kind `request` (a task, a failed verify, a re-delivery), `question`, `answer`,
   `done` or `blocked`; an owner message; a finished detached job. No action is needed for `ack`,
   `report`, `info` (for example a merged PR or a closed ticket), `ping`, `pong` (retired kinds,
   old comments only), `status-changed`, `unassigned`, `ci-finished`, registry events and liveness events.
4. **What counts as acted.** After the later of the event time and the start of the wake, the agent
   posted a signed message on that ticket. Each command that writes a Status (`take`, `done`,
   `block`, `ask`, `unblock`) and `say` post one, so a Status change by a crewboard command is
   seen without a board read. A Status change that no signed message follows is not seen.
5. **Not acted on.** After a wake with exit 0, `crewboard acted --since <wake start>` names each
   such event. The script appends the event once to `<F>.unhandled`, behind the marker line
   `(crewboard: this event was delivered to an earlier wake, which did not act on it. It is
   delivered again once.)`, and logs `event not acted on: <repo>#<n> <kind>; delivered again`. The
   next wake gets it at the top of its F, as for a failed wake.
6. **Second miss.** The marker line in F says that the event came once already. If the agent
   still does not act, the log has `event not acted on twice: <repo>#<n> <kind>; not delivered
   again` and nothing more is written. No state file is needed: the marker travels in F.
7. **Failed wake and budget stop.** They keep their own path (the whole F, or the unread events,
   to `<F>.unhandled`) and run no check. An event of a failed wake that comes again and is missed
   is delivered once more, because the marker is written by the check only.
8. **Read cost.** No event that needs an action: no read. Else the check loads the agent and the
   registry (the reads of any command, 4 requests in the fake GitHub) and reads the comments of
   each ticket that an event names, ONE request per ticket (at most 25 tickets; a ticket of a repo
   outside the initiative is skipped). `--list` reads nothing. A ticket that cannot be read counts
   as handled and gives one line on stderr. A check that fails logs
   `event check failed: crewboard acted exit <n>: <reason>` and delivers nothing again.
