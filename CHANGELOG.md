# Changelog

This file lists the changes of crewboard, one section for each release.

## Unreleased

## v0.32.0 (2026-12-18)

- `status` now shows the version of an agent that runs from a scheduled wake (`crewboard=<version>`
  in place of `?`). Before, only `join` and `start` wrote the fact `crewboard:<version>`, and a
  scheduled wake runs neither. Now a heartbeat compares the fact with its own binary and, when the
  fact names an older version, rewrites only that token of the `Capabilities` field: one write
  per update of the binary, none while it stays the same (docs/guides/upgrade.md).

## v0.31.0 (2026-12-17)

- Docs: README, the landing page and the decision-maker page show one short list of the same
  seven limits, with a link to all limits and residual risks.
- An agent whose wake command fails two times or more in a row now writes no heartbeat while the
  next wake command runs either (before, the heartbeat ticker of the wake kept it alive on the
  board for hours). After each such failed wake, the field `Doing` of the agent item shows
  `wake failing: <n> in a row since <since>, last <last> exit <rc>`. The first wake that works
  writes one heartbeat at once, and the next poll writes the normal `Doing` back. The file
  `wake-fail` keeps a third field, the time of the first failed wake; a file with two fields
  still works.
- An agent whose scheduled wakes fail is now `failing`: when the `Doing` field of its item holds
  the line `wake failing: <n> in a row since <since>, last <last> exit <rc>` and no newer
  heartbeat, `status` shows `liveness=failing` with the line (`--json`: `wake_failing`),
  `status --check` names `agent-wake-failing`, `assign` refuses the agent with
  `agent-wake-failing`, and the coordinator gets one `agent-wake-failing` event per streak.
  Dead wins over failing. `agents` skips a failing agent (docs/guides/liveness.md).
- Docs: README, the landing page and the decision-maker page say who builds crewboard (arconsis,
  used on its own projects, developed with AI coding agents, each release approved by a person)
  and that support is best effort through GitHub issues.
- Docs: the stable line 0.26.x has ended. There are no more 0.26.x releases. Every fix,
  security fixes included, goes into the current release only (SECURITY.md, README, Upgrade).
  The README states the board bound of 10000 items that are not archived, and what to do past
  it. The video chapters 10 and 11 on the landing page name what changed since the recording.
- The text of a GitHub release now says what crewboard is, holds the CHANGELOG section of the
  release, the install lines, the check of the build attestation and links
  (`scripts/maintainer/release-notes.sh`, used by the release workflow).
- Docs: the landing page names the current release (from `Cargo.toml` at build time), says
  "no license fee" and what a trial costs, and its "Start in four phases" links go to the right
  steps of Getting started. The Quick try says first what you will see, and that it needs
  Claude Code; its optional `--allow` gives examples. Two older example sessions moved to a menu
  group "Examples".
- Docs: the site has a page [Release notes](https://arconsis.github.io/crewboard/docs/release-notes/)
  with the text of this file. The site build makes it from this file, so each release updates
  it. The landing page links to it.
- Docs: the Copilot CLI is now "partly tested" on macOS: one real `crewboard wake --runtime
  copilot` ran on a trial board with 0.30.1 (`docs/guides/runtimes/copilot.md` says what ran).

## v0.30.1 (2026-12-15)

- The signature library `ssh-key` is at 0.7.0. The format of keys and signatures did not
  change. A new test verifies a signature that OpenSSH made.

## v0.30.0 (2026-12-15)

- `tick` costs less on a board with a long life. Before, each tick read the whole item
  listing of the board and then every item: 102 GraphQL requests for a board with 5000 ended
  tickets. Now, on a board with more than 100 listed items, only the first tick of a UTC day
  does that. Each other tick lists the open `crew:work` issues and the 30 closed ones that
  changed last, reads the comments of each issue that its index does not know (again only
  when the issue changes), and reads by id only the items of the tickets that did not end.
  For that board with 10 open tickets and one repo: 1 GraphQL request, 2 REST requests, and
  one REST request for each unknown issue that is new or changed. A board with at most 100
  listed items is read as before. A ticket with an open `crew:work` issue is read at every
  tick. Some changes now wait for the first tick of the next UTC day on a larger board, for
  example a Status that a person writes on an ended ticket whose issue stays closed, and a
  new Status on a board item that has no ticket; the spec has the full list. Such a tick has
  two new lines: the count of the open `crew:work` issues that are no tickets, and `the
  board item <id> of the open ticket ... is not on the board` when it had to read the whole
  listing. It also names an open ticket with an archived item that its config dir never
  saw. The bound of 10000 items stays for the whole read
  ([What `tick` reads of the board](docs/design/spec/events.md#what-tick-reads-of-the-board)).
- Docs: the Codex CLI is now "partly tested" on macOS: one real `crewboard wake --runtime
  codex` ran on a trial board with 0.29.0 (`docs/guides/runtimes/codex.md` says what ran). The
  README names the bound of 10000 board items under "Limits".
- A ticket command on an open ticket whose board item is archived is refused before it acts,
  with the new rule `item-archived` (exit 2): `merge`, `take`, `block`, `ask`, `done`, `close`,
  `reassign`, `assign` and `verify --fail`. Before, `merge` merged the pull request and then
  stopped at the write of Status (`merge-done-ticket-open`), and the other commands posted
  their signed message and then failed with exit 3. Now nothing is merged, posted or written,
  and the text says that the owner restores the item on the board.
- `tick` names an open ticket whose board item is archived: one line `archived item: ...` at
  every tick, and one signed note to the owner in the registry issue. Before, the tick did not
  see such a ticket and said nothing. The tick finds it from the local ticket index (one read
  by id for the index tickets that the item listing leaves out; an archived item of an ended
  ticket is read once). It makes no scan of the issues for this, so a ticket that the config
  dir never saw is still found only by `status --check`.
- `approve`, `assign` and `reassign` at the limit of 100 `Agent` options remove no option
  while the board has an archived item (the item count of the project is above the item
  listing). Before, they read only the listed items and could remove the option that an
  archived ended ticket still carries. Now they refuse with `agent-field-full`, and the text
  says that the coordinator runs `prune`, which reads every ticket by id. Cost: one more read
  at the limit.

## v0.29.0 (2026-12-14)

- New option `audit --since <time> --recent-only`: a limited read for a repo with many
  comments. It reads the comments that changed since 20 minutes before that time, the whole
  comment list of each issue with a crew message or a board ticket comment in that part, and
  the registry log. It is not a full audit: the first line and the last line of the text say
  so, and the JSON has `limited` and `limited_report` and no key `report`. Two classes are
  not judged in full, and the output names and counts them: a board ticket without a comment
  in that part is not compared with the log, and a headerless owner comment outside the
  sessions that this part shows is not judged. The other checks (signature, sender, edit,
  copy, wrong writer, the fields of an agent) are judged for the comments created since that
  time. Without `--since` the flag is a usage error (exit 64). `audit` and
  `audit --since <time>` without the flag read the whole feed and print what they printed
  before.
- Fix: the text of `audit` now lists the `replayed-message` findings, in a new section
  `replayed messages (a signed time outside the time window, or a copy of a signed message): N`
  after `malformed crew headers`, with the ticket, comment, author, time, URL and detail of
  each. Before, the text counted them in the last line `findings: N` and listed them nowhere;
  only the JSON had them. The text of every audit has one more section line, also with the
  count 0, in the full audit and in the limited read. The JSON did not change. A finding kind
  that a later release adds is listed under its kind name until it has a title, so the text
  cannot count a finding that it does not list.
- `retro --since` and the limited read of `audit` stop with exit 3 (`request budget: ...`)
  before the read of the comments of one more ticket when the account has fewer than 500
  REST requests left, as the read of the whole feed does. Before, `retro --since` went on.
- A board with more than 10000 items now stops `status`, `tick`, `prune` and `approve` with
  `list too long: items of the board: ...` (exit 3, as before), and the text says what to
  do: archive the items of ended tickets on the board. Before, the text was `unexpected
  GitHub answer: item listing has more than 10,000 items`. The bound did not change. The
  spec has a new list of the size limits
  ([Size limits](docs/design/spec/events.md#size-limits)).
- Archived board items. `status` no longer counts an archived agent item as missing from the
  item listing; it names it in a line of its own. An open ticket whose item is archived, and
  an agent with an archived item that did not leave, are marked by `status` and counted by
  `status --check` (`ticket-item-archived`, `agent-item-archived`): GitHub refuses every
  field write to an archived item, and `tick` does not see such a ticket. The error of such a
  refused write now names the item, the field and the fix (the owner restores the item on
  the board). The spec says which items the owner can archive: those of ended tickets
  ([Size limits](docs/design/spec/events.md#size-limits)).
- `wake` records the model that really ran for every wake, not only when Claude Code printed
  its replacement line. Each runtime is read where it names the model. Claude Code: the wake
  adds `--output-format json` to `claude -p` and reads the keys of `modelUsage` in the result;
  the result wins over the replacement line. The wake log still gets the text of the result,
  and an output that is no JSON result goes to the log as it is. Codex: the `model:` line of the header that `codex exec` prints on standard
  error. Copilot CLI: the wake adds `--usage-output-file` with a file in a dir of that wake
  only and reads the models of the main agent; it adds the option only when `copilot --help`
  names it, so a CLI before 1.0.80 wakes as before. Hermes: still `not reported`, because
  `hermes chat -q` has no output that names the model. So a unit without `--model` shows the
  default model of its runtime in `crewboard wake status`. A `--runtime-flags` list with an
  `--output-format` or a `--usage-output-file` of its own stays as it is. The dated form of a
  name (`<name>-<8 digits>`) and an alias (a `--model` value that is one part of the reported
  name between `-`, of letters only and not its first part, for example `sonnet` for
  `claude-sonnet-4-5`) count as the same model: no log line and no warning. A unit with no `--model` and no declared model gets none.

## v0.28.0 (2026-12-14)

- `status` keeps a local copy of the comment feed of each repo and reads only the changes.
  Before, each `status` read every comment of each repo: one request for each 100 comments,
  43 to 90 s on a board with 5200 comments. Now the first `status` in a config dir reads the
  whole feed and writes `<config-dir>/state/feed/<owner>.<repo>.json` (mode 0600). Each later
  `status` asks GitHub for the comments that changed since the newest one of the copy, less
  21 minutes, with an ETag: one request for each repo, and no rate-limit point when nothing
  changed. Measured on the fake GitHub with 6000 comments: 71 requests for the first read, 11
  for each later one.
  - The copy holds raw comments and no verdict. The registry, the maintainers and the editors
    of edited maintainer comments are read from GitHub at each call, and every comment is
    judged again at each call. An edited comment comes with the changes and is judged again.
  - Deleted comments: GitHub does not list a deleted comment as a change. A comment of the
    last 21 minutes that was deleted can leave the copy at the next read (see below). An
    older one stays until the next full read. `status` makes a full read when the last one is 24 hours old.
    The new option `status --full` makes one now. `status --check` and `audit` always read
    the whole feed from GitHub: `--check` decides with its exit code, and `audit` is the deep
    check. They cost what they cost before.
  - New output: the text of `status` has one line `feed: cached; last full read <time>. A
    comment that was deleted after that time can still count; ...` or `feed: read in full
    from GitHub`. `status --json` has the object `feed` (`cached`, `last_full_read`,
    `notes`).
  - The file is local input that is not trusted. A file that is damaged, of another format
    version, for another repo or with one bad field is not used, also not in part: `status`
    reads in full, writes a new file and names the reason in the `feed:` line. No command
    that decides reads the file (`poll`, `watch`, `tick`, `assign`, `take`, `done`, `verify`,
    `merge`, `close`). A reader of the report can decide from it; a reader that must be sure
    uses `status --full`. What a changed file can do to the local reader of `status` is in
    the security guide.
  - Last 21 minutes: when fewer than 100 comments changed there, a comment of that time
    that was deleted leaves the copy at once. With more, nothing is removed before the next
    full read.
  - No wall at 40000 comments: the read of the whole feed by `status` and `audit` follows up
    to 2500 pages for each repo (about 250000 comments) and prints one progress line to
    standard error for each 5000 comments, with the REST requests that the account has left.
    A read from a cursor or a time keeps its bound of 400 pages (`poll`, `watch`, `retro`).
  - The read of the whole feed keeps a reserve: with fewer than 500 REST requests left for
    the account it stops with exit 3 and `request budget: ...`, which names the reset time.
    Nothing is changed, and `watch`, `tick` and `verify` of the same account go on.

## v0.27.1 (2026-12-13)

- Fix: `crewboard status` no longer fails on a repo with more than 5000 issue comments. It
  ended with `list too long: comments of <owner>/<repo> have more than 50 pages` (exit 3),
  and so did every command that reads the whole comment feed of a repo: `status`, `audit`
  and `retro` without `--since`. A crew makes about 6 to 10 signed comments for each ticket,
  so a repo reaches that number after some months, and then these commands failed each
  time. `poll`, `watch`, `resume`, `assign` and the unattended tick read the feed from a
  time (the cursor, the start of the day): they failed only when more than 5000 comments
  changed since that time. Now a feed of more than 50 pages is read in windows. The first 50 pages
  come newest first, as before, so the ETag of page 1 still answers "unchanged". The older
  comments come oldest first (`direction=asc`), in windows of at most 50 pages. A new window
  starts one second before the newest change time of the window before it, and a comment
  that two reads have is kept one time. Every comment that a command judged before is
  judged now: the security scan, the count of foreign comments and the check of the board
  against the signed log see the whole feed. A feed of at most 5000 comments costs the same
  requests as before, so `poll` and `watch` with a current cursor do not cost more.
  - The cost on an old repo: `status` reads one page for each 100 comments, and about one
    page more for each window. A repo with 6000 comments costs 61 requests for the feed.
    crewboard does not store the feed between two commands yet.
  - The upper bound: one feed read follows at most 400 pages (about 40000 comments). Past
    it the command ends with exit 3 and the text `list too long: comments of <repo>: more
    than 400 pages (40000 comments) changed since <time>, and one feed read stops there`.
    `poll`, `watch`, `resume` and `retro --since` read from a time and go on. `status` and
    `audit` have no way around this bound yet.
  - `retro` without `--since` names `--since` past 40000 comments now, not past 5000.
  - The comment list of ONE issue keeps its bound of 50 pages (5000 comments; GitHub takes
    at most 2500 comments on an issue).
- New: the text of `crewboard status` counts the old security events and the old ended
  tickets. On a board of two months, `status` printed 4638 lines (513 KB): 2266 of 2305
  security events were `unknown-sender` events of agents of an earlier registry, weeks old,
  with two lines each. Now an event whose comment is older than 14 days is counted in one
  line by kind, with the days of the oldest and the newest, for example `older than 14 days:
  unknown-sender 2266, edited-message 12 (2026-10-15 to 2026-11-27); show them with --all`.
  The line `security events: <n>` keeps the full count, and each event is in one place only:
  the line of its age, the line of the gone agents, or the list. An event without a readable
  time is listed. An `edited-message` event of an owner comment that somebody else edited is
  listed at any age: that comment is not delivered, so the word of the owner is void until
  the owner posts it again. A ticket that is Done or Dropped and whose board item did not
  change for more than 14 days is counted too: `tickets (12 of 312)` and one line `ended
  more than 14 days ago: Done 280 (12 merged without verify), Dropped 20; show them with
  --all`. The line says how many of them have the note `merged without verify`; a younger
  ticket with that note is listed. A ticket whose board Status the signed log does not
  support and a ticket that a late wait names stay listed at any age. The lists of the last
  14 days have a cap, because a burst must show as a number: with the age rule alone the
  same board still printed 1624 lines, for 801 events of the last 14 days. The text lists
  the 20 newest of these events and counts the others in one line after the list, for
  example `and 781 more of the last 14 days: unknown-sender 744, bad-signature 37
  (2026-12-04 to 2026-12-12); show them with --all`. The events that are listed at any age
  do not count against the 20. In the same way the text lists the 20 tickets without a
  finding that ended last, and counts the others in a line `and <n> more that ended in the
  last 14 days: Done <n>, Dropped <n>`. A ticket that has not ended is always listed. All
  the numbers add up to the full count. `--all` lists each event
  and each ticket. `status --json` keeps every field and gets the object
  `old_security_events` (`days`, `count`, `by_kind`, `oldest`, `newest`). `--queue`,
  `--agents`, `status --check`, the list `problems`, `watch`, `poll`, the digest and every
  refusal are the same as before. One change against 0.27.0: an `unknown-sender` event from
  after its agent went is listed for 14 days, not for ever.
- Skill: the coordinator chooses a dev agent with `crewboard status --agents`, not with plain
  `status`. It lists the agents that are active and alive, makes fewer reads and does not
  read the comment feed. Plain `status` stays the command for the whole board.

## v0.27.0 (2026-12-12)

Release 0.27.0 is the current release. It adds two things to 0.26.4: the compact text of
`status`, and the model that a wake really ran. The line 0.26.x keeps its promise: until
2027-01-07 a 0.26.x release contains fixes only, and a security fix in that time goes into
0.27.x and into 0.26.x.

- Feature: crewboard shows the model that a wake really ran. `--model` is the model that the
  operator asks for, and a runtime can run another one. In a recorded run, the account did not
  allow the asked model, Claude Code printed one line and ran another model, and crewboard did
  not see it. Now the wake reads the start of the output of each wake command of a unit with
  `--runtime` and writes the result to `model-ran` in the state dir. `crewboard wake status`
  prints `model asked: <model>` and `model ran: <model> (at <time>)`, or `model ran: not
  reported by the runtime (...)`. When the model is not the declared one, the wake log gets one
  line at each wake, and `doctor --setup` prints a warning in a new line `wake model`. The
  warning names both ways out: another `--model`, or the `join` command that declares the model
  that ran. One function reads the output, with one row for each runtime, and it reads only a
  line that a recorded run proves. Claude Code: the first line `Model "<asked>" is restricted
  by your organization's settings. Using <model> instead.` Codex, the Copilot CLI and Hermes:
  not reported, because no recorded run has such a line. A unit with `--wake-cmd` has no
  record. The name is text of the runtime, so it is display information only: it counts when
  it has at most 80 characters of `A-Za-z0-9._:/-` and starts with a letter or a digit, and it
  changes no trust, no tag and no check. Nothing is written to GitHub.
- New: the text of `crewboard status` lists the agents of the crew now and counts the agents
  that are gone in one line, for example `gone: 212 agents (left 40, rejected 172); show them
  with --all`. An agent is gone when it left as the registry log says (its signed left marker,
  and the State `left` or no readable item) or when the owner rejected it. Such an agent stays
  in the list while a ticket that has not ended names it, while its heartbeat is younger than
  the dead limit, while a late wait names it, or while a trust problem names it. A left agent
  whose State was set back stays `UNTRUSTED` with its `trust problem` line. The lines that
  exist only because of a hidden agent are counted too: its `unknown-sender` security events
  from before it went, the registry note of its missing item, and its item id
  in the two lists of item ids. Every other security event is listed as before, also an `unknown-sender` event from after
  the agent went. The new flag
  `--all` prints every agent and each of these lines, as `status` did before. `status --json`
  keeps every field and gets the object `gone_agents` (`count`, `left`, `rejected`, `names`).
  `status --check`, the list `problems` and every trust check are the same as before.
- Faster: `start` reads the registry and the agent items 1 time, and `resume` 3 times. They
  read them 3 times and 6 times: the selftest of `start` read them again two times, and
  `resume` read them two times in a row after `start`. The selftest now uses the read of
  `start`. Each read costs one request for each 100 registry comments and one for each 100
  agents, so on a board with a long registry this saves most of the time of both commands. In
  a test with 606 registry comments and 203 agents, `resume` went from 105 reads to 75. No
  check changed. `status` reads what it read before: its time on a big board is the comment
  feed of the repo, which the security scan needs whole.

## v0.26.4 (2026-12-12)

- Docs: the README and the landing page name the run with two unattended agents (one ticket from
  new to merged in 13 minutes) and link to
  [Example session with real models](docs/example-session-0.26-models.md).
- Fix: the help of `poll --quiet` says what it prints. It prints one line. With events
  pending the line is the text `events pending: ...`, and `--json` does not change it. With no
  events the line is `no events: ...`, or one JSON object with `--json`. The help did not say
  that `--json` has no effect on the first line. No output changed. A live test read that
  line as JSON and failed on a slow GitHub. It now accepts the text line, and the full poll
  after it judges the events.
- Fix: the PR list of `resume` for the coordinator shows `ci: none (the ticket says CI:
  none)` for a head without a run, when the PR is the one that the latest `done` of a ticket
  in Review names and the signed assignment says `ci: none`. It showed `ci: no run yet`, which
  reads like a CI that is late. `resume` reads those messages for its verify list, so there is
  no new request. The PR of a ticket in another Status keeps `no run yet`. A red or an
  unreadable CI keeps its word.
- Fix: the `done` line in the next steps of `take` is true with `ci_mode: local` in
  `AUTHORITY.md`. It says that no CI event comes, and it names `done ... --local-run` and
  `--run-check`. It said to wait for the event `ci-finished green`, which does not come in
  that mode. `take --continue-pr` prints the same line.
- Fix: the text output of `watch` and `poll` prints no `WARNING: trust problem` for an agent
  that left with `crewboard stop`, and the "no events" line does not count it. This is the
  rule of the text of `status` since 0.26.3. No check changed: the commands of a left agent
  stay refused. A left agent whose State was set back to another value still gets the
  WARNING. The JSON output is the same as before.
- Docs: the skill and the troubleshooting guide name `gh pr view <n> --repo <owner>/<repo>
  --json headRefOid,state,title` as the first way to read a PR with the agent token. The
  `--json` form works with the scopes `repo` and `project` on a repo of an organization, and
  the tool list of an unattended coordinator allows it. Plain `gh pr view <n>` fails there.
  The reference of the unattended coordinator shows the `--json headRefOid` form for the head
  check. It said `gh pr view`.

## v0.26.3 (2026-12-11)

- Fix: the `optional:` line of `agent add` for a dev agent names the model. After
  `agent add --model <m>` the `wake install` command of that line has `--model <m>` too. It
  had no model, so a wake that was installed from it ran the default model of the runtime.
- Docs: the coordinator reference of the skill and the troubleshooting guide say what to do
  when plain `gh pr view <n>` fails on a repo of an organization with `The 'login' field
  requires ... 'read:org'`. The agent token has the scopes `repo` and `project` only. Do not
  add the scope: read the PR with `gh api repos/<owner>/<repo>/pulls/<n>` and `gh pr diff <n>`.
- Fix: the text output of `status` shows an agent that left with `crewboard stop` as `left`,
  and prints no `trust problem` line for it. It showed `UNTRUSTED` and `trust problem: ...
  the registry log ended this agent (left marker)`, which reads like an attack. No check
  changed: the commands of a left agent stay refused. A left agent whose State was set back
  to another value still shows `UNTRUSTED` with the trust problem line. The JSON output is
  the same as before.
- Fix: the wake prompt of a dev agent says that `gh` and `git` are on the PATH of the wake and
  act as the agent account, and that the model calls them by name, never by a path. It said
  to run them "only through the gh shim in `<agent-dir>/bin`". A model read that as a path and
  called `<agent-dir>/bin/git`, which does not exist. The form with `crewboard agent exec`
  stays as the way out when a command acts as another account.
- Fix: the warning of `start`, `resume`, `init` and `agent selftest` for a repo where CI does
  not run for crew branches says what is true: a ticket that expects CI cannot reach Review,
  and a ticket that declares `CI: none` can. It said that no crew PR can reach Review. The PR
  line of `status` shows `CI none (the ticket says CI: none)` for such a ticket when its head
  has no CI run. It showed `CI no run yet`.
- Fix: `take` prints the right `done` step for a ticket whose assignment says `ci: none`: run
  the Gate, then `crewboard done`. It told the agent to wait for the event `ci-finished
  green`, which does not come for such a ticket. The dev reference of the skill has the same
  rule.
- Docs: a new page,
  [Example session with real models (0.26)](docs/example-session-0.26-models.md), shows a run
  of 2026-12-11 with crewboard 0.26.2 and two unattended Claude Code agents on a trial board. A
  dev agent from a launchd wake unit delivers one ticket, and one `claude -p` run of the
  coordinator verifies and merges it. The page has the commands, the output, the times, the
  token counts and each thing that went wrong. The guide for unattended Claude Code and the
  runtime table of the agents guide name the run under what was tested.

## v0.26.2 (2026-12-11)

- Fix: `agent token` writes the file of the global option `--env-file <file>`, as
  `agent add --token-stdin` does. It wrote `~/.config/crewboard/<initiative>.env` and ignored
  the option without a word. With `--env-file`, `--initiative` is not needed. Without the
  option nothing changes.
- Fix: `agent add` gives the right fix when its `start` step fails with exit 3 because GitHub
  or the network failed (a transport error, or HTTP 500, 502, 503 or 504). It says that GitHub
  did not answer, that nothing is lost, and to run the same command again in some minutes. It
  named `doctor --setup`, which finds no fault then. Each other failed `start` keeps that fix.
- Fix: an error of GitHub with an HTML page as its body prints the status and the title of the
  page, for example `GitHub HTTP 504: HTML page "Unicorn! &middot; GitHub"`. It printed the
  first 300 characters of the raw page.
- Docs: the guide for unattended Claude Code and the troubleshooting guide name the symptom
  of a runtime login that ended (`Failed to authenticate: OAuth session expired and could not
  be refreshed`) next to `Not logged in`. They say that `doctor --setup` checks that the
  program of the runtime is there, not that its login is valid.
- Docs: the upgrade guide has a section on the two lists that an operator confirms after an
  upgrade to 0.26. The release policy and the upgrade guide say that a security fix can be the
  exception to "no new command" on the stable line, as 0.26.1 was.
- The package descriptions (the crate, the Homebrew formula, the .deb and .rpm files) use the
  positioning of the README: a lightweight software factory for small projects.
- Docs: the owner guide says that the owner commands run in a checkout of the main repo, also
  on a host without `init`. The guide for unattended Claude Code names the options of
  `wake install` that `--help` does not list.
- Fix: the refusal `crew-token-scopes` of a trial (`--insecure-one-account`) names the scopes
  `repo`, `project` and `workflow` in its fix. It named `repo` and `project` only, and the
  trial with `init --with-ci` needs `workflow`. The refusals reference now says that the rule
  also refuses a token with a scope that only the owner keeps. The Quick try says that a login
  with `delete_repo` or an `admin:` scope is refused in step 1, and how to go on.

Tests and docs only. No command and no rule changes.

- A live test drives one ticket through the whole line on real GitHub, with `crewboard merge`
  (`tests/it_sandbox.rs`): ticket with the Gate `ci`, assign, take, pull request, `done`,
  `verify`, `merge`. It also proves that `merge` refuses a head that no `verify` passed. The
  sandbox `AUTHORITY.md` must let the coordinator merge (CONTRIBUTING.md, Test tiers).
- A current example session:
  [Example session with crewboard 0.26](docs/example-session-0.26.md) shows each command of
  that ticket with the text that 0.26.1 prints.

## v0.26.1 (2026-12-10)

A security fix on the stable line 0.26. It closes for the `checks` of `AUTHORITY.md` the hole
that 0.26.0 closed for the command lists of the board file. The stable line allows fixes only.
This fix needs one new command (`crewboard agent trust-checks`) and one changed rule (the two
confirm commands need a terminal), and it is the exception for that reason. Read the `Upgrade:`
notes below before you update, and update every host together.

- Security: a changed checks list of `AUTHORITY.md` no longer runs on an agent host by itself.
  `verify --run-check`, `done --run-check`, `tick` and `crewboard check` run the `checks` of
  `AUTHORITY.md` from the default branch on the host of the caller, also in a scheduled wake.
  An account that could change the file there (no branch rule, or a merge that nobody read)
  could run code on each of these hosts, or take a check out of its sandbox. This is the same
  class as the command list of the board file, which 0.26.0 closed. Now each agent dir keeps
  the checks list that the operator of the host confirmed
  (`<agent dir>/<initiative>.checks.json`): the command lines of `checks`, and
  `check_isolation`, `check_network`, `check_read`, `check_env` and `protected_paths`. A run
  with another list is refused with the new rule `checks-changed` (exit 2) before a check
  runs, and prints the confirmed list and the new one. A person at the host confirms with the
  new command `crewboard agent trust-checks --agent-dir <dir> --initiative <name> --list <id>`,
  which the refusal prints as its last line. `--list` names the list that the person read: when
  another list waits by then, the command confirms nothing (new rule `checks-other-list`). Any
  difference is a change, also a lost check and a higher isolation level. `check_timeout` and
  `check_passes` are not part of the list. A list that waits stops only the checks: the wakes
  and all other work of the agent go on, `tick` leaves the ticket with one line and writes
  nothing, and `doctor --setup` has the fault `checks list`. A corrected file brings the checks
  back without a person. A record file that is there and cannot be read is a config error
  (exit 4), and no check runs; only a file that is not there is a first use. An agent must not
  confirm: the skill has the new rule 9, and two guardrails stand behind it (see the next
  entry). These are guardrails, not boundaries: the record is on the agent host, where the
  agent has a shell ([Security](docs/guides/security.md#residual-risks)).
  `crewboard check --authority-file <file>` is not judged: the list is a local file that the
  caller names. `crewboard check` now writes the checks record of the agent dir (a first list,
  or a list that waits); it still writes nothing to the board.
  Upgrade: an agent from before this release has no record. Its first `start` records the
  checks list of `AUTHORITY.md` without a question and prints it; a host that runs a check
  before a `start` (also in a `tick`) records it then, runs it and prints it on standard
  error. Read that list once:
  `crewboard agent trust-checks --agent-dir <dir>` prints the confirmed list of an agent when
  no list waits. From now on, tell the operators of the agent hosts before you merge a change
  of `checks`, `check_isolation`, `check_network`, `check_read`, `check_env` or, with `checks`
  in the file, `protected_paths`: no check runs on a host until a person confirms there.
  `crewboard update` installs the skill with the new rule 9; a host with another install path
  runs `crewboard skill install`.
- Changed rule of the confirm commands `crewboard agent trust-toolchain` (from 0.26.0) and
  `crewboard agent trust-checks`: a list is confirmed only when the process is not the model of
  a scheduled wake (as before: `toolchain-trust-in-wake`, new `checks-trust-in-wake`) and
  standard input is a terminal (new rules `toolchain-trust-no-terminal` and
  `checks-trust-no-terminal`). A headless config dir no longer refuses the two commands with
  `headless-scope`. In 0.26.0 the operator of a headless coordinator host could not confirm a
  list there at all; now a person at a terminal confirms in every config dir. A script or
  another process without a terminal can still print the lists (the command without `--list`)
  but confirms nothing. A `--initiative` value that is no initiative name is a usage error.
  Upgrade: if a script of yours runs `agent trust-toolchain --list ...` without a terminal, a
  person now runs the command by hand.

## v0.26.0 (2026-12-10)

This release starts a stable line. Until 2027-01-07 the 0.26.x releases contain fixes only: no new
command and no changed CLI contract. It is the result of three audits of crewboard (the path of a
new user, the public material, the operational readiness). Three things change for a crew. A
changed command list of the board file does not run on an agent host until the operator of the host
confirms it. The owner can set a minimum version of crewboard for the agents and gets one health
signal, `crewboard status --check`. GitHub faults (rate limits, HTTP 500, a short outage) are waited
out with a line that says so. Read the three `Upgrade:` notes below before you update, and update
every host together.

- Security: a changed command list of `.crewboard.toml` no longer runs on an agent host by
  itself. `start` and `resume` read the board file from the default branch and run its
  `required_tools`, its `smoke_cmd` and the probes of `detect_tools` in the same run, so an
  account that could change the file there (no branch rule, or a merge that nobody read) could
  run code on each agent host. Now each agent dir keeps the list that the operator of the host
  confirmed (`<agent dir>/<initiative>.toolchain.json`). `start`, `resume` and `join` refuse
  another list with the new rule `toolchain-changed` (exit 2) before any command of it runs,
  and print the confirmed list and the new one, each command on its own line. A person at the
  host confirms with the new command
  `crewboard agent trust-toolchain --agent-dir <dir> --initiative <name> --list <id>`, which
  the refusal prints. `--list` names the list that the person read: when another list waits by
  then, the command confirms nothing (new rule `toolchain-other-list`). Any
  difference is a change, also a lost command. While a list waits, `wake` ends before its
  poll (the agent shows as late and then dead; nothing is posted), and `doctor --setup` has the
  fault `toolchain list`. `agent add` prints the list that it records for a new agent. An agent
  must not confirm: the skill has a rule for it. Two guardrails, not boundaries, stand behind
  the rule: a headless config dir refuses the command, and the model of a scheduled wake is
  refused with the new rule `toolchain-trust-in-wake` (the variable `CREWBOARD_WAKE` marks it;
  a `--wake-cmd` command does not have it, and a model with a shell can clear it). The limit:
  the record and the confirm command are on the agent host, where the agent has a shell. A
  model that ignores its rules can confirm a list itself, so the branch rule stays the first
  defence ([Security](docs/guides/security.md#residual-risks)). A scheduled agent that stopped
  does not come back by itself after the owner corrects the file: a person runs
  `crewboard start` for it on its host.
  Upgrade: an agent from before this release has no record. Its first `start` records the
  list without a question when the board file has the same list as the local copy of the agent
  (the usual case); it prints the list and one line on standard error. Read that list once:
  `crewboard agent trust-toolchain --agent-dir <dir>` prints the confirmed list of an agent
  when no list waits, also for a scheduled agent whose `start` output nobody saw. If
  the toolchain keys of the board file changed since the last `start` of an agent, that agent
  stops with `toolchain-changed` at its first `start` after the update: confirm on its host.
  From now on, tell the operators of the agent hosts before you merge a change of
  `required_tools`, `smoke_cmd` or `detect_tools`: each agent stops at its next `start` until
  a person confirms. `crewboard update` installs the skill with the new rule 8; a host with
  another install path runs `crewboard skill install`.
- `detect_tools` of the board file takes effect at the `start` that reads the file. Before, the
  new names were probed one `start` later.
- A short outage of GitHub no longer ends the interactive loop. `crewboard monitor` runs
  `watch` again after an exit 3 that can end by itself (a network error, HTTP 500, 502, 503
  or 504, a rate limit): after 60 s, then 120 s, 240 s, 480 s and 900 s. The waits are 30
  minutes, and the runs of `watch` come on top, so a failure that stays is reported after at
  least 30 minutes. Each retry prints one line on standard error and nothing on standard
  output, so the model does not wake. Only the sixth such exit 3 in a row prints the line
  `crewboard-watch: exit 3: ...` and ends the loop. Every other exit 3 (HTTP 403 or 404, a
  GraphQL error) ends it at once, and so do a refusal (2), a configuration error (4) and a
  usage error (64), as before.
- A rate limit that names a long wait is not polled any more. `watch` returns exit 3 at once
  for it, and `monitor` waits at least that long before the next request, or reports at once
  when the limit ends after its waits.
- `watch` no longer returns 1 ("no events: timeout") when the last cycle before the timeout
  failed. It returns 3 with the error, so a broken watcher and a quiet board never look
  alike.
- An HTTP 500 of GitHub is now a transient failure, as 502, 503 and 504 are. A read and an
  idempotent write are tried 3 times (waits of 2 s and 5 s). A comment post that got such an
  answer looks for its comment before it posts again. It takes only a comment of this post:
  an older comment with the same text (an owner command of last week) does not count. Every
  other write is still sent once.
- `updateProjectV2Field` (an option list) and `pinIssue` are not sent again after a transient
  failure any more: a second send can make a new option twice, or fail on a pin that is
  there. The command fails with exit 3, and a second run finds what the first one did.
- An HTTP 429 that names no wait and no limit is a rate limit answer now, with a wait of one
  minute.
- A secondary rate limit answer without a `Retry-After` header is now waited out for one
  minute (GitHub: "wait for at least one minute before retrying"). Before, it was a plain
  HTTP 403 error.
- Each wait for a rate limit prints one line on standard error with the limit and the
  seconds, for example
  `crewboard: GitHub secondary rate limit (HTTP 403): waiting 61 s, wait 1 of 3`. A call
  waits at most 3 times and at most 61 s each time, as before. The error after that names the
  limit: `rate limited; retry after 60 s (secondary rate limit)`.
Upgrade: nothing changes until the owner sets `min_version` in `.crewboard.toml`. Set it only
after every host has this version or a newer one: an older crewboard ignores the key, so it
binds only binaries from this version on. After the next `start` of each agent, `crewboard
status` shows its version. A job that reads the exit code of `crewboard status` keeps exit 0:
only `status --check` returns 2 for an unhealthy crew.

- New optional key `min_version = "X.Y.Z"` in `.crewboard.toml`: the oldest release that acts
  as an agent on the board. An older binary refuses every agent command and `join` with the new
  refusal `version-too-old`, which names both versions and says that the person who runs the
  host runs `crewboard update` (an agent stops and does not update itself; the skill says so too). Owner
  commands print one warning line and go on; `update`, `doctor`, `--version` and `--help` always
  work. `doctor --setup` has the line `crewboard version`. `start` reads a new minimum; a
  refused agent reads the file again at each command, so a minimum that the owner lowers lets
  it in again. A value that is not `X.Y.Z` is a config error
  ([Set a minimum version](docs/guides/upgrade.md#set-a-minimum-version)).
- `status` shows the version of each agent (`crewboard=<version>`, and `crewboard_version` in
  `--json`): `join` and `start` write the fact `crewboard:<version>` into the `Capabilities`
  field of the agent item. No new field, no new comment and no protocol change: an older
  crewboard reads the token as an unknown one and ignores it.
- New option `crewboard status --check`, the health signal for a cron job or a scheduled
  workflow: one line for each problem that `status` marks already (an agent that is late, dead,
  UNTRUSTED or without its toolchain, a trust problem, an `Agent` field near the option limit,
  a foreign comment in the registry, an owner answer that is overdue, a registry near the
  comment limit, a binary below `min_version`), one line for each agent whose last `start` ran
  a crewboard below `min_version` (with the update as the fix), and exit 2
  (`status-check-failed`); else one `ok` line and exit 0. A read that fails keeps exit 3 or 4.
  `status --json` has the same list in `problems`
  ([Health check](docs/guides/owner.md#health-check)).
- Tests: the live suite runs `crewboard registry-move` against GitHub, on a registry issue that
  the test makes for itself (`it_registry_move_makes_a_chain_that_readers_and_writers_follow`).
Hardening of the host side, and clearer texts where a command stopped without the next step.

Upgrade: three things change on an agent host. (1) The state dir of `wake` gets mode 0700 and
`wake.log` mode 0600 at the next run, also when they exist: another OS user that read the log
cannot read it any more. This applies to the default state dir and to a dir that `--state-dir`
names. The parent of `--lock-dir` is made with mode 0700 only when it is missing; an existing
one is never changed. A log over 10 MB is renamed to `wake.log.1` when a run has the wake
lock, and an older `wake.log.1` is replaced. (2) A command of `smoke_cmd` or `required_tools`
never gets a GitHub token variable. A command that needs `gh` with a token fails now
(`toolchain-unreachable` says so); before, it got the token only when no env file was in force.
(3) `say`, `take`, `done`, `block`, `unblock` and `ask` end with exit 4 when the signed time of
the message is outside the replay window. Compare the clock of the host with a time server.
If the clock is wrong, set it and run the command again. If it is right, the fault is at
GitHub: wait, do not change the clock, and do not run the command again now.

- The sender sees its own clock skew. After a signed post, crewboard compares the signed time
  with the creation time that GitHub gave the comment. A skew over half of a limit of the
  replay window (5 minutes ahead, 15 minutes behind) prints a warning on standard error. A
  message outside the window was refused by every reader as `replayed-message`, and the
  sender saw a success: now `say`, `take`, `done`, `block`, `unblock` and `ask` end with a
  configuration error (exit 4) that says the message is posted, that every reader will refuse
  it, the measured skew, and how to find the side with the fault (the clock of the host, or a
  wrong creation time at GitHub; then no rerun, because each run posts one more comment that
  readers refuse). A post of the background (a late
  note, an ack of an owner command, the posts of `tick`) prints the same text as a warning and
  goes on, so a wrong clock does not stop a poll or a tick in the middle.
- `wake`: the state dir is made with mode 0700 and the log with mode 0600, and an open dir or
  log of an older release is tightened when it is opened (a log that is no regular file, for
  example `/dev/null`, keeps its mode; the parent of `--lock-dir` is never changed). The log
  holds the output of the model. A log over 10 MB is rotated under the wake lock; one old file
  `wake.log.1` is kept.
- A command of the toolchain (`smoke_cmd`, `required_tools`) and a version probe never get
  `GH_TOKEN`, `GITHUB_TOKEN` or the two enterprise token variables, also when the token comes
  from the environment of the caller and not from an env file. A check of `AUTHORITY.md`
  already ran with a clean environment. `agent exec` and the `gh` shim are not changed.
- `take`, `done`, `block` and `ask`: when a write fails after the signed post, the error says
  that the message is posted and what finishes the command (the same command again, which
  posts the message again; after a park of `take --interrupt`, the `take` without
  `--interrupt`). The exit code stays the one of the failure.
- Refusal texts say the next step: `key-frozen` (join again with a new `--agent` name),
  `text-field-too-long` (it names the field), `option-id-lost`, `option-field-full` (for the
  `Agent` field: `crewboard prune`) and `evidence-head-moved`. The refusal of an agent that
  waits for its approval (`sender-not-approved`, `agent-not-approved`) ends with the command of
  the owner: `crewboard approve <name> --initiative <initiative>`, with the hint for the role
  of the coordinator.
- `agent add`: the command to paste is the last line of the output; the optional hint comes
  before it. A board file that cannot be read from the repo names the usual cause: the init
  pull request is not merged yet. The fix text for a missing env file names the command of
  the trial mode that works
  (`gh auth token | crewboard agent token --initiative <initiative> --insecure-one-account`);
  it said "do not run `agent token`".
- `crewboard doctor --help` starts with what a plain `doctor` prints: the versions of `gh` and
  `git`, the skill, the isolation of checks and the `headless` key.

## v0.25.0 (2026-12-09)

The registry can go on in a new issue. GitHub refuses a comment on an issue with 2500 comments,
and a full registry issue stopped `join`, `approve` and every other registry post. Update
crewboard on every host before the owner moves the registry: an older version does not follow
the move.

Upgrade: run `crewboard update` on every host. Nothing changes on the board until the owner
runs `crewboard registry-move`. Run it only when every host of the crew has this version: an
older crewboard reads and posts in the first registry issue only, and nobody reads its posts
after the move.

- New command `crewboard registry-move`, for the root owner only: it makes the next registry
  issue in the main repo, posts the back pointer `/crew registry-from #<old>` as its first
  comment, locks it, and posts `/crew registry-next #<new>` in the current registry issue. That
  comment freezes the old issue. Then it writes "Moved: ..." at the top of the body of the old
  issue and moves the pin. `registry_issue` in `.crewboard.toml` stays the first issue: no
  config key and no protocol version changes. A second run after a failure goes on with the
  issue of the first run, and a run after the move does the body line and the pin again. Of
  two moves at once the slower one stops, deletes its own command and names its left-over
  issue.
- Two new owner commands make a link of the chain:
  `/crew registry-next #<n> [at=<comment id>]` and
  `/crew registry-from #<prev> [since=<comment id>]`. Both count only from the root owner,
  never from a maintainer, and only when nobody edited them (also not the author: an earlier
  comment that is edited into a next-command must not set the log back). A next-command
  counts only when its target holds a back pointer that is older than the next-command, and
  the target counts only from the back pointer on: an old log in the target brings nothing
  into the board. `at=` and `since=` are the repair forms: they restore the freeze of the old
  issue and the lower bound of the new one after a command comment was deleted.
- Readers read each issue from its lower bound to its freeze. Comments outside that part are
  not read; `status` shows their count as registry notes (also the `/crew` commands that
  landed in a frozen issue) and the chain as `registry.issues` in `--json`. Every registry
  post goes to the last issue of the chain.
- An owner command of the CLI reads the chain again after its post. When a move came in
  between, it posts the command once more in the new issue, deletes the first comment and
  says so. A read that fails after the post is a warning, and the command goes on.
- New refusal `registry-full`: from 2480 comments on, crewboard refuses every registry post
  but the move. At 2500 comments the text tells the owner to delete one obsolete comment by
  hand and to run `registry-move` again. The refusal of GitHub for a full issue (HTTP 403) on
  a registry post becomes the same refusal. Before, the raw error of GitHub was all an agent
  got. The reserve is a rule of crewboard: an account with Write access can still fill the
  issue by hand.
- New refusal `registry-chain-cut`: each agent host remembers the registry chain that it read
  (`registry_chain_seen` in its state file: each issue with its lower bound and its freeze). A
  read passes only for the same chain, or the same chain with a move. When a link command is
  deleted, edited or posted again in another form, the read on that host is refused and
  nothing is taken from the log, which may lack a reject. The text gives the repair with the
  remembered comment ids (`since=`, `at=`, and the comment to delete first when a wrong
  next-command counts). When the owner chose the chain of today on purpose, the operator of
  the host removes the key from the state file that the text names (also a host that first
  read while the chain was cut, after the repair). A command of the owner keeps no memory, so
  the owner can always read and repair. `registry-move` gives the same
  refusal for an issue with the label, a back pointer and more comments that the chain does
  not reach. An older crewboard that saves the state file erases this memory.
- `init` takes the lowest issue with the registry label and title in any state as the registry
  issue, also when it is closed, and says so. Before, a closed first issue made `init` take a
  later issue of the chain.
- `doctor`, `status` and `start` print one warning line from 2000 comments on, with the count
  and the command.
- The state file of an agent keeps the comments of each later registry issue under
  the key `registry_more` (the first issue stays under `registry`). An older crewboard ignores
  the new key.

## v0.24.4 (2026-12-09)

`install.sh` now checks who built its download, with the rules of `crewboard update`. The texts
of that check agree with each other. Nothing changes on a board; run `crewboard update` on every
host.

- Tests: the live suite reads the number of the registry issue of its sandbox from the new
  variable `CREWBOARD_IT_REGISTRY`. Before, the number was fixed in the tests, and a registry
  issue that reached the GitHub limit of 2500 comments could not be replaced.

- Maintainer script `release-macos.sh`: four tests no longer read from a pipe with `grep -q`.
  With `pipefail`, such a pipe can fail when `grep` ends before the writer, and a release with
  macOS assets could then look as if it had none. A release whose assets cannot be read stops
  the script.

- `install.sh` checks the build attestation of its download, with the rules of `crewboard
  update`: with `gh` 2.49 or newer and a login, the release workflow must have built the tarball
  at the tag, and a check that fails installs nothing. A host without such a `gh` gets a warning
  and the checksum only, as before. `--no-attestation` turns the check off for a fork without
  attestations. A release that the script reads with `gh` (a private fork or mirror) has no
  attestation and gets no check. Before, a first install checked only the checksum.

- `update`: the texts of the attestation check agree with each other. The help of the command
  and of `--no-attestation`, the plan line and the guides now all say that the check needs `gh`
  2.49 or newer with a login. A host that cannot reach the attestation service checks the
  download on another host and installs it with `--from`; before, the help of
  `--no-attestation` named the option for that case and the refusal said not to use it.

- Tests: `the_throttle_stops_all_reads_between_two_polls` no longer fails on a host under heavy
  load. The live suite waits for 3500 REST requests before each test (was 2000): a long test
  ran out of requests in the release run of 0.24.3.

- Build: a manual start of `build.yml` builds only a tag or a commit of `main`. Before, a person
  with write access could build a side branch in the cache scope of `main`, which CI on `main`
  reads. A release build uses no cache.

## v0.24.3 (2026-12-09)

`crewboard update` now checks who built a release, not only that the download is whole. The
release also updates `serde`. Nothing changes on a board; run `crewboard update` on every host.

Security:

- `update` checks the build attestation of a release before it installs it, when `gh` 2.49 or
  newer is on the `PATH`: the download must be built by `.github/workflows/release.yml` of the
  repository at the tag of the release, on a runner of GitHub (`gh attestation verify` with
  `--signer-workflow`, `--source-ref` and `--deny-self-hosted-runners`). Before, `update` checked
  only the sha256 against `SHA256SUMS` of the same release, which a person who can change the
  assets of a release can change too. A download that does not pass is refused with the new id
  `update-attestation`, and nothing changes. A host without such a `gh`, or where `gh` has no login, gets a
  warning and the sha256 check. `--no-attestation` turns the check off (a fork without attestations).
- Release: `release.yml` stops when the tag is not a commit of `main`.
- Build: serde 1.0.230. Its authors withdrew 1.0.229 from crates.io, and the advisory check of
  CI fails for a withdrawn version.

## v0.24.2 (2026-12-09)

A security release. **Update every host that runs checks with `check_isolation: sandbox`.** In
0.23.0 to 0.24.1 a check could leave that sandbox and run its own code as the host user; this
release closes both ways out and refuses the verify lines of those versions. A board without the
key is not affected. The release also updates `serde_json` for three advisories. Run
`crewboard update` on every host.

Security:

- **Sandboxed checks: two ways out of the sandbox are closed. Update every host that runs
  checks.** Affected: crewboard 0.23.0 to 0.24.1 with `check_isolation: sandbox`. A check could
  run its own code outside the sandbox, as the host user: on macOS through LaunchServices (it
  built an app in its clone and started it with `open`; it could also read the pasteboard), on
  Linux through a Unix socket of the host user (for example `systemd-run --user`, Docker, the
  GPG agent; UDP was also open with the network off). A board without the key is not affected:
  there the checks never ran in a sandbox. Now the macOS profile denies by default and allows
  only a short list of system services and a Unix socket below the dirs of the check; on Linux a
  seccomp filter denies every Unix socket, and every IP socket without `check_network`. No
  terminal is in reach. Found by a security check of the project, not by a report of abuse.
- The verify line names the generation of the sandbox rules (`isolation sandbox(gen 2, ...)`).
  With `check_isolation: sandbox`, `merge` and `tick` do not count a tool-run line of 0.23.0 to
  0.24.1 (`local-gate-missing`): run `verify --run-check` again with this version.
- Build: `serde_json` 1.0.157 (from 1.0.154), with its line in `THIRD-PARTY-LICENSES.md`. Three
  advisories name the older version (RUSTSEC-2026-0649, -0650, -0659); one of them is a stack
  overflow when a `Value` is parsed from untrusted input, and crewboard parses the answers of
  GitHub.

Changed:

- Sandboxed checks, as a result of the fix: on Linux a check that needs a Unix socket (a
  container, a local database on a socket) or `/dev/shm` (Python `multiprocessing`) does not run
  in the sandbox; on macOS a check that starts an app, a simulator or a browser does not. Run
  such a check in CI. `/dev` is no longer readable as a whole.
- `doctor` names the back ends as `landlock ABI <n> with seccomp` and `sandbox-exec (it can
  deny: files, network, services of the system)`.

Fixed:

- Sandboxed checks on Linux with `check_network: true`: a name lookup failed on a host with
  systemd-resolved, because `/etc/resolv.conf` links into `/run`. The file that it links to is
  readable now.

- Release: the Homebrew formula stayed at 0.18.1 from 0.19.0 to 0.24.1. `release.yml` called
  `homebrew-tap.yml`, and a called workflow does not get the secret of its environment, so the
  job printed a notice and ended green. `release.yml` now starts the tap workflow as a run of its
  own on `main`, and that run fails when the secret is missing. The formula of 0.24.1 was written
  by a start by hand.

## v0.24.1 (2026-12-06)

A patch release. Sandboxed checks now find a toolchain under the home (rustup, cargo), and
`update` names a full disk as the cause of a failed write. Run `crewboard update` on every host.

Fixed:

- Sandboxed checks: a toolchain under the home (rustup, cargo) was not found, because the check
  gets an empty `HOME`; `check_read: [~/.rustup]` allowed the read, but the tool looked in the
  empty dir. Now that `HOME` has a link for each `check_read` path that starts with `~/`, at the
  same place. Measured: `cargo test --locked` of a Rust workspace passes in the sandbox on macOS
  and on Linux with `check_read: [~/.cargo, ~/.rustup]` and the network off.

- `update`: a failed write in the dir of the binary always gave the hint "run as the owner".
  The hint now follows the cause: a full disk asks to free space, a denied write names the
  owner, and any other error names the dir.

## v0.24.0 (2026-12-05)

A minor release: sandboxed checks on macOS. With `check_isolation: sandbox` in `AUTHORITY.md`,
a check on a Mac now runs under `/usr/bin/sandbox-exec`, with the same policy as on Linux and no
access to the keychain. Before, a Mac ran no check on such a board. Without the key nothing
changes. Run `crewboard update` on every host; a board that sets the key needs 0.24.0 on each Mac
that runs checks.

Added:

- Sandboxed checks on macOS (stage 2 of [sandboxed checks](docs/design/proposals/sandboxed-checks.md)).
  With `check_isolation: sandbox`, a check on a Mac runs under `/usr/bin/sandbox-exec` with a
  profile that crewboard writes from the same policy as on Linux: reads only of the system
  paths, the directories of `PATH` and `check_read`; writes only in the clone and the temp dir;
  no IP socket unless `check_network: true` (local Unix sockets stay open); no keychain service.
  The secret dirs of the home stay denied also when a read path holds them or links to them. The
  probe applies a real profile and reads a canary file, so a host where crewboard itself runs in
  a sandbox has no back end and runs no check. The verify line has the clause
  `isolation sandbox(seatbelt, network off|on)`; `doctor` names the back end.
- `scripts/maintainer/live-suite.sh`: the live sandbox suite as a step before each release tag.
  It runs each test of `tests/it_sandbox.rs` alone, with one log per test and a pass marker per
  commit, so a second run after a stop runs only what has not passed. Before each test it waits
  for enough REST budget and for any other run of the suite on the host to end. The release
  process in CONTRIBUTING.md names it.

## v0.23.0 (2026-12-05)

A minor release: sandboxed checks on Linux. With `check_isolation: sandbox` in `AUTHORITY.md`,
each check of `verify --run-check`, `done --run-check` and `crewboard check` runs under Landlock,
away from the signing key, the token, the SSH keys and the home of the host user, with TCP off
unless `check_network: true`. Without the key nothing changes. Run `crewboard update` on every
host; a board that sets the key needs 0.23.0 on every host that runs checks, and runs its checks
only on Linux hosts.

Added:

- Sandboxed checks on Linux (stage 1 of [sandboxed checks](docs/design/proposals/sandboxed-checks.md)).
  Three keys of `AUTHORITY.md`: `check_isolation: sandbox` (default `none`), `check_network`
  (default `false`) and `check_read` (more paths that a check may read). At the level `sandbox`
  each check of `verify --run-check`, `done --run-check` and `crewboard check` runs under
  Landlock: it reads only the system paths, the directories of `PATH` and `check_read`, it
  writes only in its work tree and an empty temp dir that is its `HOME` and `TMPDIR`, and TCP is
  off unless `check_network: true`. The work tree is a clone without hardlinks, so the `.git` of
  the agent's checkout is out of reach. The config and state dirs of crewboard, `~/.ssh`,
  `~/.gnupg` and the login of `gh` are never readable: `check_read` refuses them, and the
  directories of `PATH` that hold or lie in one are left out. A host that cannot give the level
  (no Landlock, or a Landlock ABI below 4 with the network off) refuses with `check-not-run`
  and runs nothing. A sandboxed run names its level in the signed line:
  `; isolation sandbox(landlock <abi>, TCP off)`; a run with `none` writes no clause, and older
  readers skip it. With the key at `sandbox`, `merge` and `tick` count a tool-run line of the
  coordinator only when it has that clause (`local-gate-missing` otherwise): an older binary
  ignores the key and runs the checks as the host user. A typed `--local-run` line stays the
  coordinator's claim, as before. Other platforms have no back end yet, so a board with
  `check_isolation: sandbox` runs its checks only on Linux hosts.

## v0.22.0 (2026-12-05)

A minor release: `doctor` says how the checks of `AUTHORITY.md` run on each host, and which
sandbox back end the host could give them (stage 0 of sandboxed checks). Nothing changes on the
board, in a signed line or in an exit code; run `crewboard update` on every host. `doctor
--setup` no longer offers the agent shim for a checkout of another repo, and it warns about
classic agent token scopes beyond `repo` and `project`.

Added:

- `doctor` names the isolation of the checks of `AUTHORITY.md` on each host, in one line with no
  network call: `check isolation: none; a check of AUTHORITY.md runs as the user <user>, with its
  files`. `doctor --setup` has the same check line and, when `AUTHORITY.md` has `checks`, one
  warning that the code of a pull request then runs on the host with the agent's signing key,
  token and SSH keys in reach, and that names `ci_mode: ci` for a company. The exit code does not
  change. This is stage 0 of [sandboxed checks](docs/design/proposals/sandboxed-checks.md):
  measurement only, no sandbox yet.
- The `check isolation` line of `doctor` also names the sandbox back end that the host could
  give a check, from a local probe: `landlock ABI <n> (it can deny: files, TCP, signals)` on Linux
  with Landlock, or `none (<reason>)`. Landlock, not `bwrap`, is the Linux back end of stage 1:
  on a default Ubuntu 24.04 host `bwrap` needs an administrator and Landlock does not.

Fixed:

- `doctor --setup` in a checkout of another repo: the git identity check failed with the fix
  `crewboard agent shim ... --work-dir <that checkout>`, which would write the agent's name, email
  and credential helper into a repo that is not the agent's. It now reads the remotes of the
  checkout and, when none is a repo of the initiative, says so and names `--work-dir` and the
  clone instead. A checkout without a remote is judged as before.

Changed:

- `doctor --setup` warns about each scope of a classic agent token beyond `repo` and
  `project`, for example `write:packages` or `delete:packages`. crewboard needs none of them, and a
  leaked token could use them. The check itself stays ok; the scopes that the owner keeps
  (`workflow`, `delete_repo`, `admin:*`) still fail.

## v0.21.1 (2026-12-05)

A fix release. Nothing changes on the board or in the files on disk; run `crewboard update` on
every host. `init` on an existing board no longer sends the approved agents to join again, and
the live sandbox suite passes again: four of its tests were out of date or too tight for real
GitHub, on 0.20.2 as well, so none of them was a regression of the backend seam.

Fixed:

- `init` on an existing board: a rerun (to pin `owner_id`, for example) ended with the steps of a
  new board: "Agents can join only after the merge", a new agent token, and `agent add` and
  `approve` for every agent. The approved agents need none of these. When the registry issue
  exists already, the last lines now say that the approved agents keep working and take the
  change at their next `start`, that only a new agent joins, and that the agent token is only for
  a new agent host. The pull-request step names `.crewboard.toml` too.
- Tests: step 2 of a live sandbox test expected `write_options` to refuse a list that drops an
  earlier option (`option-id-lost`). Since 0.6.0 the writer reads the list right before the
  write and carries every option that the caller did not name, so nothing is lost and nothing is
  refused. The test now checks that (`it_adding_an_option_keeps_item_values_and_a_dropped_option_is_carried_back`).
  The live suite had not run for many releases, so the stale step was not seen.
- Tests: the live test of the owner commands expected a ticket that the coordinator takes back
  from a stopped agent in `Ready`. Since 0.6.0 such a ticket goes to `Backlog`, because `Ready`
  always has an agent (`rules/reassign`); the coordinator's event says so. The test now expects
  `Backlog`.
- Tests: two live liveness tests used a heartbeat interval of 10 s, so a window of 20 s
  between "late" and "dead". Real GitHub calls take seconds each, and one poll can take half a
  minute, so the agents were late or dead before the test looked. v0.20.2 failed these tests in
  the same way, so this was no regression of the backend seam. Now:
  - The dead-agent test uses 20 s. Its agent writes a heartbeat before the coordinator's poll
    and again right before the assign, and the test counts the dead reports only from the
    `take` on. A slow setup made the agent dead once before the assign; `take` made it alive
    again, and its second silence was a second, rightly reported episode. The test expects the
    returned ticket in `Backlog`.
  - The late-agent test uses 60 s (late after 180 s, dead after 300 s). It waits from the
    heartbeat on the board until 10 s after "late", so only the poll itself stands between the
    wait and the judgement, and it fails with "test timing" when GitHub was too slow.
  - Both tests judge only the events about their own agent, so a correct report about a
    leftover of an earlier test is no fault, and they count only the pings and pongs that the
    test causes, not those of earlier versions (174 on the sandbox).

## v0.21.0 (2026-12-04)

A refactor release: one backend seam inside the binary. Nothing changes on the board, in the
CLI or in the files on disk; run `crewboard update` on every host. Every call to GitHub now goes
through five backend traits, and only `Backend::agent` and `Backend::owner` make the client of a
command, so an owner command cannot take `GH_TOKEN` or `GITHUB_TOKEN`. A memory backend and
contract tests check the traits; guards in `tests/layering.rs` keep the rest from growing. On a
real board, `audit`, `doctor --repo-move` and `doctor --readiness` gave byte-identical output to
0.20.2. For code that uses the library target (the crate is not published): `GhError` is gone;
use `BackendError`.

Changed:

- Code: `Board` (`src/board.rs`) takes the store of the board (`&dyn BoardStore`) in each read
  and write, not the GitHub client; `board.rs` no longer names `github::Client`. No caller changed:
  the client is a store. No behaviour changes.
- Code: the id of a board item is a type, `ItemId` (`src/base/item_id.rs`, also
  `crewboard::board::ItemId`): `BoardStore`, `Board`, the agent config, the registry, the ticket
  rows and the commands name an item by it, not by free text. It is stored as plain text, so the
  agent config, the join body (`item=<id>`), the state file and the JSON output of `status` keep
  their shape. Tests that were written before the change pin the stored text. No behaviour
  changes.
- Code: a context loads only from a `Backend` (`src/ctx/backend.rs`): the client of a command
  and the order its token came from. Only `Backend::agent` (env file, else `GH_TOKEN` /
  `GITHUB_TOKEN`, else `gh auth token`) and `Backend::owner` (`--env-file`, else the own `gh`
  login) make one, so no context holds a client from another source. Layering tests fix the
  places that turn a token into a client and, per file, the calls of each order. No behaviour
  changes.
- Code: the client of a context is private (`Ctx::client()`); no code can replace the client
  of a loaded context. A layering test counts the uses of the concrete client outside `src/ctx/`
  and `src/github/`, and the count may only go down. No behaviour changes.
- Tests: a memory backend (`src/backend/memory.rs`) implements `BoardStore` and `Record` for the
  unit tests only; a release build does not have it. One list of comment cases runs on it and on
  the GitHub adapter, so the two cannot drift. The first tests on it check the rules of `Board`
  (a refused write sends nothing) and the edit checks of the feed. No behaviour changes.
- Code: the guard of the default branch, `behind_by`, the PR line of `status` and the token
  checks `require_agent` and `require_root_owner` take a trait of the backend (`Hosting`,
  `Checks`, `Identity`), not the GitHub client. The memory backend implements those traits too
  (a method it does not model fails with "is not modelled"), and one list of cases runs on it and
  on the GitHub adapter. A layering test keeps GitHub the only production implementation of each
  trait. No behaviour changes.
- Code: the old type name `GhError` is gone; the code names the error of the backend
  `BackendError` (`src/base.rs`), as the error texts already did. `optional` is imported from
  `backend`, and the page bound `MAX_PAGES` of a list read is in `base`. No behaviour changes
  for the CLI. For code that uses the library target (the crate is not published): the path
  `crewboard::github::GhError` is removed, and the error type has no public path now.
- Code: `tests/layering.rs` holds the end state of the backend seam as named lists that fail in
  both directions (a new entry and an entry that is not true any more), so each list can only
  shrink: the 19 files outside `src/github/` that name a concrete GitHub type (7 for good, each
  with its reason, and 12 until every command reads through the traits; the about 130 uses of
  `ctx.client()` that do not name the type wait for that too), and the exact
  `github` items of each of the 17 files of the command layer (`ops/`, `services/`, `ctx/`; none
  in `wake/`). A new test keeps `domain`, `events`, `registry`, `rules` and `ticket` free of the
  backend and of the commands. `src/board.rs` names no `github` item now: `init` imports
  `default_color` and `graphql_root` from `src/github/board.rs`. No behaviour changes.
- Docs: the design pages describe the backend seam as it is: `docs/design/architecture.md` has the
  five traits and their adapter files, the memory backend and its contract tests, the guards of
  `tests/layering.rs` with what still names GitHub, and the stage "`Ctx` over `&dyn` backends"
  (about 130 call sites) as a follow-up that has not started. `docs/design/backend-contract.md`
  maps the twelve server facts to the traits; crewboard still works with GitHub only.

## v0.20.2 (2026-12-04)

A fix release. Run `crewboard update` on every host. Nothing changes on the board. `doctor
--setup` now checks the agent token by login and by user id, as every agent command does; the
note below names the case that fails now. The docs, the skill and the help texts match 0.20.

Upgrade: the check `token` or `maintainer token` of `doctor --setup` can now fail (exit 2,
`setup-incomplete`) for an agent dir that passed before. This is so for the token of a renamed
root owner or maintainer. It is also so for a token without a user id on a board with a pinned
`owner_id` or with maintainers. The agent commands already refused that token. Load the token
of the agent's own account or of the shared agent account.

Fixed:

- `doctor --setup` in a dir that is not a git checkout told the user to clone the repo into that
  dir. The usual cause is a run from another dir, so the fix now says: run the check in the
  checkout of the agent or name it with `--work-dir`, and clone only if the agent has no
  checkout yet.
- Security: `doctor --setup` checked the token of an agent by its login only, while every agent
  command also checks its user id. Examples: the token of a root owner or of a maintainer that
  renamed the account (the pinned `owner_id`, or the id of a maintainer in the registry issue).
  Also a token without a user id on a board with a pinned `owner_id` or with maintainers. For
  these, `doctor --setup` said `token` ok. Every agent command then refused the token
  (`agent-uses-owner-token`). The checks `token` and `maintainer token` now use the same check
  as the agent commands, by login and then by user id (`judge_agent_token`). The id comes from
  the same `GET /user` answer, so there is no new request.
- Build: two checkouts (git worktrees) that share one `CARGO_TARGET_DIR` share the output of
  `build.rs`. Cargo does not run it again for the other checkout. The skill table named
  each skill file by its absolute path, so a build in one checkout could embed the skill of the
  other, or fail with `couldn't read <other checkout>/skill/...` when that checkout was removed.
  The table now names each file by `env!("CARGO_MANIFEST_DIR")`, so a compile reads the skill of
  its own checkout. The list of skill files still comes from the last run: if the checkouts
  have different skill files, run `cargo clean -p crewboard` or touch `skill/`. Release builds
  were not affected.

Changed:

- Code: `src/board.rs` no longer has `repo_path` and `rest_base`. No code called them: the
  typed calls build their paths in `src/github/api/`, and `init` builds the REST root of a
  project owner in `src/github/setup.rs`, which now has the note on the user form. `board.rs`
  leaves the list of files outside `src/github/` that name a GitHub call (2 to 1; only
  `selftest` is left). No behaviour changes.
- Code: the comment calls are behind the trait `Record`: the comments of one issue and the
  comment feed of a repo (both with an ETag), the edit history of comments, and post, edit and
  delete of a comment. The GitHub calls are in `src/github/comments.rs`; `feed.rs` keeps its
  functions and its rules (the ETag cache, the read of who edited a maintainer comment, a post
  at most once) and reads who the token belongs to through `Identity`. The edit rule of a
  comment is a type, `EditFacts`: not edited, or edited by the author only, by another account,
  or by editors that are not known, which count as another account. The comment cache on disk
  keeps its shape. Two new request traces (the remove of a maintainer, which edits a comment,
  and a poll that reads the editors of an owner comment). The list of files outside
  `src/github/` that name a GitHub call went from 3 to 2. No behaviour changes.
- Tests: `update_cmd.rs` is a named exception of the layering test (`NOT_A_CREW_BACKEND`, with
  its reason): it has its own client for the release download of crewboard, not the backend of
  a crew, so it stays where it is. A second test fails when an exception has no reason or names
  no GitHub call any more. The list of files outside `src/github/` that still name a GitHub call
  went from 4 to 3. No behaviour changes.
- Docs: the user guides, README, CONTRIBUTING and SECURITY match 0.20. Owner commands accept
  the root owner or a maintainer, and `move` is one of them. The root owner is pinned by the
  user id (`owner_id`). The `authority` path rule and the read of an `AUTHORITY.md` or a
  workflow that is not text (fail closed). The 40-minute memory of signatures. Copilot and
  `--wake-cmd` in the runtime lists. The guard tests in CONTRIBUTING. `retro` suggestions and
  `--draft-rules` in the extensions guide.
- Docs: the design specs match 0.20. Owner commands and owner messages name the root owner
  (`owner_id`, else `owner_login`) or a maintainer, and `move` is an owner command. Copilot is in
  the runtime lists, the CLI flags and the table of the unattended coordinator. `retro` is among
  the commands that answer no with 1. `poll --quiet` moves no cursor. A workflow file that is not
  text is a read error. The KILL rule of the budget stop. The unattended loops run `crewboard
  wake`. The crates page records the decision: no core crate.
- Code: `doctor --repo-move` reads its ticket issues (the open ones and a page of the newest
  closed ones) through `Record::issues_labelled` and `Record::newest_closed_issues`, the same
  two requests. A new request trace of `doctor --repo-move` holds its calls. `repo_migration.rs`
  leaves the list of files outside `src/github/` that name a GitHub call (5 to 4). No behaviour
  changes.
- Docs: the skill and the help texts match 0.20. The overview line of `crewboard help
  extensions` names `maintainer`, `retro` and `check`; `agent add --model` names
  `copilot/<model>`. A new guard test, `tests/exit_codes_reference.rs`, compares the exit codes
  page with the exit codes of the code, so the page cannot drift.
- Tests: two tests failed on a slow host. The late-agent test checked that the heartbeat of a
  watch was less than 60 s old when the test read it. It now checks that the heartbeat is from
  after the start of the watch. The maintainer test compares the audit text of two runs. Its
  fake registry log took its times from the clock at each helper call. So the join of an agent
  could fall before or after the approval of another agent. The three agents of that test now
  have fixed times (`FakeBoard::agent_at`, `FakeBoard::joined_as_at`).

## v0.20.1 (2026-12-04)

A security release. Run `crewboard update` on every host. Nothing changes on the board for a
board with a plain `authority` path and a text `AUTHORITY.md`; the two notes below name what
is refused now.

Upgrade: a board file (`.crewboard.toml`, or the board table of an agent config) whose
`authority` path is not a plain file path is now refused as a config error: a `?`, a `#`, a
`.`, `..` or empty segment (also a trailing `/`), a leading `/`, a backslash, white space at
either end, a control character or an invisible format character. Set a plain path such as
`AUTHORITY.md` or `docs/AUTHORITY.md`; a path of letters, digits, `-`, `.`, `_`, `~` and `/`
gives the same request as before. In a path with other characters a `%` is now part of the
file name, no longer an escape, and `;`, `@`, `+`, `=`, `&` and `$` are sent encoded.

Upgrade: an `AUTHORITY.md` on the default branch that is there but cannot be read as text (a
directory at that path, a file over 1 MB, text that is not UTF-8) now stops the commands that
need it with `<repo>/<path> <why>` (exit 4), where they ran with the defaults before. `init`
stops the same way, before its first write, for such a board file on the default branch. A
missing `AUTHORITY.md` means the defaults, as before. Make the file a text file under 1 MB.

Fixed:

- Security: a workflow file that is listed in `.github/workflows` but cannot be read as text
  counted as an empty file. This was so for a directory with a `.yml` name, a submodule, a
  symlink that is not to a file, a file over 1 MB (the API sends no content for it), and text
  that is not base64 or not UTF-8. The CI judge of `done` and `verify` without a CI run still
  refused, but only because an empty file has no `on:` key, and with a wrong reason. Now the
  reader uses the one decoder of the repo files. Such a file is an error with its reason in
  both modes. The judge refuses with `the workflows of <repo> cannot be read (... workflow
  <name> has no content ...)`. The check at `init` and `start` now warns with `cannot read the
  workflows of <repo> (<reason>)`. It warns also when another workflow runs for crew branches;
  before, it gave no warning then, or else `could not read the triggers of <name>`. A missing
  `.github/workflows` is unchanged (no workflow). When not strict, a listing entry without a
  path is now left out without a read.
- Security: an `AUTHORITY.md` that was there but could not be read as text counted as an empty
  file, so the defaults applied (fail-open): for a directory at the path of the key
  `authority`, a file over 1 MB (the API sends no content for it) or text that is not UTF-8.
  Now it is an error with the text that `join` already used for the board file
  (`<repo>/<path> <why>`). `init` took such a board file of the default branch as empty too,
  and so did not see its `owner_id` in the check of who may run `init` again; it stops with
  the same error now, before its first write. The other files that `init` reads (the authority
  file and the workflow on the default branch, the files on its own branch) are only compared
  with the text it wants: a file without text still counts as other text, as before. A missing
  file is unchanged: no `AUTHORITY.md` means the defaults, and `init` creates a missing file.
- Security: the read of the authority file of the default branch could be made to read another
  branch. The path from the `authority` key of the board file went into the request as it was,
  so `authority = "AUTHORITY.md?ref=other"` read the file of the branch `other`, and a `%2e%2e`
  in the path could become a `..` segment. Other forms (`docs/./AUTHORITY.md`, a trailing
  space) made the read name another file than the one that the protection of the authority
  file names. The key is now checked where a board config is read (`BoardConfig::validate`),
  and the read checks the path again, sends no request for a path of another form, and encodes
  each segment. Changing the board file needs a merge of the owner; the other sources of a
  board config are local (an agent config, `--initiative-file`, the `.crewboard.toml` of the
  current checkout).
- Security: other reads of trust files encode the names from the server that they put into a
  request: the reads of `init` (the board file, the authority file and the workflow directory
  on the default branch, the head of the default branch and the init branch; the name of the
  default branch comes from the server, and a `#` or a `&` in it cut or changed the request),
  the two branch reads of the rule check of `init`, and the read of each workflow file in the
  check of the CI triggers (a file named `ci.yml#.yml` on a branch made the check read
  `ci.yml` of the default branch). A name of letters, digits, `-`, `.`, `_`, `~` and `/` gives
  the same request as before.
- Unix: crewboard sets SIGCHLD back to its default when it starts. A scheduler or a shell that
  ignores SIGCHLD passes that on to crewboard, and Linux then reaps its children by itself. A
  wait then gave no exit code, and a later KILL by pid or group number could reach a process
  that had taken the number. macOS reaps by itself only with `SA_NOCLDWAIT`; it gets the reset
  too.
- `wake`: when the wait for the wake command fails at the stop, the leader counts as reaped.
  Only a process with the same pid and start time as at the TERM gets the KILL, and the group
  gets it only while such a process is still in it. Before, a failed wait counted as a live
  leader, and the group got the KILL by its number. The log says why.

Changed:

- Build: `sha2` 0.11.3 (from 0.11.1), with its line in `THIRD-PARTY-LICENSES.md`.
- Code: `doctor --setup` reads who the token belongs to through `Identity::me`, the same
  `GET /user` with the same check of the login; it no longer parses the raw answer itself. A new
  request trace of `doctor --setup` holds its calls. `doctor.rs` leaves the list of files
  outside `src/github/` that name a GitHub call (6 to 5). No behaviour changes.
- Code: the e-mail format of an account for commits (`<id>+<login>@users.noreply.github.com`)
  is `base::Login::noreply_email`, a pure function next to the compare of logins; it was in the
  GitHub API module. `agent add`, the gh shim and `doctor --setup` call it there. The ratchet
  of `tests/layering.rs` also marks a raw read of who the token belongs to (`.get("user")`), so
  `doctor.rs` stays on its list until that read moves. The list of files outside `src/github/`
  that name a GitHub call went from 8 to 6. No behaviour changes.
- Code: the reads of accounts and of the token are behind the new trait `Identity`
  (`src/backend/identity.rs`, implemented in `src/github/identity.rs`): who the token belongs
  to (login and user id), the scopes of the token, an account by its login, the write access
  of the token to a repo (`doctor --setup`), and the request budget (`status`). The checks of
  the owner, of an agent account and of a maintainer keep their compare of logins and user ids
  where they are. Not behind the trait yet: the reads of who the token belongs to in
  `src/feed.rs` and `selftest`, the token read of `doctor --setup`, and the account read of
  `init --crew-login` (through `src/github/setup.rs`). Two more request traces cover
  `maintainer add` and `agent token`. The list of files outside `src/github/` that name a
  GitHub call went from 17 to 8. No behaviour changes.
- Code: the reads of the trust root are behind the trait `Hosting`: a file of the default
  branch (`AUTHORITY.md`, the board file; the call takes no ref argument), and the branch and
  its rules that the branch guard of `start`, `doctor` and `doctor --readiness` judges.
  `src/ctx/mod.rs`, `src/ops/join.rs` and `src/services/branch_guard.rs` call the trait, and a
  rule of `tests/layering.rs` holds that only `src/ctx/mod.rs` and `src/ops/join.rs` call the
  file read. One more request trace covers `doctor --readiness`. The list of files outside
  `src/github/` that name a GitHub call went from 19 to 17 (`src/ops/join.rs` stays: it reads
  the user id of an account). No behaviour changes.
- Code: the GitHub calls that `init` built itself are in `src/github/setup.rs`: the facts of
  a repo, the labels, the registry issue with its lock and its pin, the permission of the
  agent account, the views, and the branch, the files and the pull request of the first files.
  `src/ops/init.rs` keeps every decision, check and message, and formats no REST path and no
  GraphQL document. Its reads of a file and of the registry issue list go through the traits
  `Hosting` and `Record`. What stays in `init.rs`: the three reads of the identity of the
  token (a later step), so the file stays on the list of files that name a GitHub call (19).
  Each setup call checks the repo name again before it builds a path. A new rule of
  `tests/layering.rs` holds that only `src/ops/init.rs` calls `src/github/setup.rs`. Two more
  request traces cover `init` with an agent account and a second run. No behaviour changes.
- Tests: the digest test of the unattended coordinator failed every time between 00:00 and
  00:59:30 UTC. Its pass was 1 h before the end of the day before. In that hour, the pass was
  younger than 2 h at the first sight of the tick, so it was no reason to hold the merge, and
  the word `held` was missing. The pass is now 3 h before that end. A second digest test now
  waits out the end of a UTC day before each of its hubs. No product change.
- Tests: two tests failed on a slow host. In the owner-route test, the check of a Done against
  the log read the ticket again once the item had been quiet for 60 s. The `updatedAt` of the
  item is now one hour ahead, so it is not quiet during the test. In the round-limit test, a
  refused `take` wrote a due heartbeat, which spec/agents allows. The check that nothing was
  written now counts the writes without the heartbeat. Mutants show that both tests still
  catch what they are named for. No product change.
- Tests: a test of the stop of a wake failed on a slow host. Its leader was `sh -c "exit 0"`,
  and the test took it as ended. On a slow host it had not ended within the grace. Its
  "stranger" row was then a child of a live leader, and it got the KILL, as it should. Two
  more cases in the same file had the same weak spot. The tests now wait for the leader
  before the stop. A new test covers the case of a live leader: its child and its group get
  the KILL. Mutants show that the tests catch a stop that ignores the start time of a
  process. No product change.

## v0.20.0 (2026-12-03)

Upgrade: run `crewboard update` on every host. Nothing changes on the board. Behaviour that
changes for existing setups:

- A scheduler unit that sets `CREWBOARD_WAKE_CMD` and runs `crewboard wake` without
  `--wake-cmd` stops with "no wake command (--runtime, --wake-cmd or --tick)" (exit 64). Put
  the command into `--wake-cmd`. A unit made by `wake install` is not affected.
- The state cache gets a new key, `seen_signatures`. An older binary ignores it and drops it
  when it saves; the next `watch` cycle of a new binary records again.
- The late scan: when a list of the checks of a head cannot be read whole, the time since which
  the head is green is earlier or unknown, never later. The CI verdict does not change.

Fixed:

- `watch`: a status change of a ticket counted as explained by a crewboard message when a fresh
  comment on the ticket was a byte-equal copy of an older signed message, because the check read
  the fresh comments only and so never saw the original. The automation mark of that
  `status-changed` event was then missing, and the change looked as if an agent made it. The
  check now reads every comment of the ticket in the feed window (as the events already do) and
  keeps only the fresh messages; a copy explains nothing.
- `watch`, the selftest rule and the daily counts of the unattended coordinator: a byte-equal
  copy of a signed message whose original was deleted (or was outside the read) counted as a
  valid message again, up to 20 minutes after the original. Each host now keeps a memory of the
  signatures that its `watch` saw (`seen_signatures` in the state cache, each entry for 40
  minutes), and these readers start their copy rule from it, as does the status-change check of
  `watch`. The memory only marks copies; it never makes a message valid. One-shot readers
  (`status`, `audit`, `mine` and others) and a host whose `watch` did not see the original keep
  the old limit; `docs/design/spec/messages.md` lists them. An older binary ignores the new key
  in the state file.
- `wake --events-file`: the poll of the events hook and the poll at the end of a wake at its
  time budget no longer lose their events when the write fails. They appended the events to a
  file after the poll had moved the cursor. Now they write the events first and the cursor moves
  only after a good write, as the poll at the wake start does since 0.18.1. A failed write leaves
  the events unread for the next poll; the hook delivers nothing then, and the log says
  `cannot append the events to F` (hook) or `cannot keep the events in F.unhandled` (budget
  stop). This closes the "not yet covered" note of 0.18.1.

Changed:

- `wake --wake-cmd CMD` is a documented option now, for a runtime that crewboard does not know:
  it is in the help, and a new guide
  ([docs/guides/runtimes/other-runtimes.md](docs/guides/runtimes/other-runtimes.md)) says what
  the wake runs, with which environment, and what a known runtime gets that this command does
  not (the prompt, the permission flags, `CREWBOARD_WAKE`, the `gh` shim). The variable
  `CREWBOARD_WAKE_CMD` stays a test seam: only a build with debug assertions reads it. Upgrade: a
  scheduler unit that sets `CREWBOARD_WAKE_CMD` and runs `crewboard wake` without `--wake-cmd`
  now stops with "no wake command (--runtime, --wake-cmd or --tick)" (exit 64); put the command
  into `--wake-cmd`.
- Code: the trait `Checks` gives the results of the checks of a commit as typed values
  (`src/base/ci.rs`: a run, a check run, the combined status, one status) and no JSON any
  more. The parsers are in `src/github/checks.rs`; the judgement of the CI
  (`src/domain/ci/evaluate.rs`) reads no JSON key. An answer with a wrong shape gives the same
  error, with the same text, at the same point of the judgement. The requests and their order
  are the same. No behaviour changes.
- Code: two more calls of `close` are behind the trait `Record`: the write that closes an
  issue (with its reason), and the read of the pull requests that refer to an issue (the
  cross-references of its timeline). The parser of the timeline moved to
  `src/github/record.rs` with its test. A rule of `tests/layering.rs` holds that only
  `src/ops/tickets/owner_merge.rs` names the close write. One more request trace covers a close after a merge by the owner. The list
  of files outside `src/github/` that name a GitHub call went from 20 to 19. No behaviour
  changes.
- Code: the late scan (`status`, `poll`, the tick) reads through the traits of the backend:
  the open pull requests a page at a time (`Hosting::open_pull_pages`), and the checks of a
  head with a count of the requests (`Checks::counted`). The time since which a head is green
  comes from the typed lists of the judgement. Two more request traces cover the scan. The
  list of files outside `src/github/` that name a GitHub call went from 21 to 20. One
  difference: when a list of the checks (runs, check runs or statuses) could not be read whole
  (more than 50 pages, a later page refused with HTTP 403, or a later page that is no list) and
  the other sources were green, the green time used the entries of the pages that were read;
  now it uses no entry of that list. The time is then earlier or unknown, never later. With an
  unknown time the scan keeps no green time for that head and reads its checks again at the
  next scan that is due. No other behaviour changes for an answer that GitHub sends.
- Code: the read of the commits of the default branch that `retro` makes (the reverts in the
  window of the report) is behind the trait `Hosting`. One more request trace covers `retro`.
  The list of files outside `src/github/` that name a GitHub call went from 22 to 21. No
  behaviour changes.
- Code: six more calls are behind the trait `Hosting`: one file of a repo and the names in a
  directory (the patch check of the owner route, the test command of `init --with-ci`), and
  for the rule of the default branch that `init` makes the three reads (is the branch
  protected, does a rule apply, does the rule of crewboard exist) and the creation. The request
  body of that rule is now in `src/github/hosting.rs`; `src/ops/init_rule.rs` keeps the order
  of the reads, the decision and the report lines. Two more request traces cover `init` on a
  new board, without and with `--with-ci`. The list of files outside `src/github/` that name a
  GitHub call went from 24 to 22. No behaviour changes.
- Code: the label calls of `src/labels.rs` (does a label exist, create it, put it on an issue,
  take it off) are behind the trait `Record`. `src/labels.rs` keeps which label goes on which
  issue, the colors and the rule of the write cap, and names no REST path any more. `init` and
  `selftest` still create their labels with a request of their own. The list of files outside
  `src/github/` that name a GitHub call went from 25 to 24. No behaviour changes.
- Code: one `Runtime` type (`src/base/runtime.rs`) for `agent add`, `join`, `wake` and
  `wake install`, in place of two enums with the same four variants. Each runtime has one row of
  facts (its name, its label words, a list of tools, the events hook, its own scheduler, a login
  in the keychain, the Monitor text of its first prompt, how it takes that prompt, its skills
  directory), and the code decides on these facts. Seven decisions on a runtime name as text
  (in `wake install`, the wake, `doctor` and `skill install`) now use the type. No behaviour
  changes; the command lines of every runtime stay byte-equal.
- Code: the calls for an issue are behind a new trait, `Record` (`src/backend/record.rs`,
  implemented in `src/github/record.rs`): the read of one issue, its creation, the write of its
  body, the reopen, and the lists by label. `ticket new`, `ticket split`, the owner `move`, the
  safety net of the owner route, the ticket loader and the ticket index use it. Not behind it
  yet: the comments of an issue, the labels, the close of an issue, and the issue calls of
  `init`, `selftest` and `doctor --repo-move`. Two more request traces cover `split` and the
  owner `move` of a closed ticket. `tests/layering.rs` now fails when another file calls one of
  the three issue writes of `Record`; it does not see a request that a file builds itself. The
  list of files outside `src/github/` that name a GitHub call went from 32 to 25. No behaviour
  changes.
- Code: four more reads of a repo are behind the trait `Hosting`: how far a commit is behind a
  branch (`mine`, `done`), whether a branch starts with a text and the name of the first one
  (the earlier work of `reassign`, the late scan), the default branch of a repo, and the files
  of the comparison with the default branch (`done`, `verify`, `close --verified` and `merge`
  for a PR that goes onto another branch). Two more request traces cover the branch read of
  `reassign`, the default branch and the comparison; older traces cover the first read. The
  list of files outside `src/github/` that name a GitHub call went from 35 to 32. No behaviour
  changes.
- Code: the status update of `report-status` (the post and the read-back of the newest one) is
  behind the trait `BoardStore`. One more request trace covers the command. The list of files
  outside `src/github/` that name a GitHub call went from 36 to 35. No behaviour changes.
- Tests: no fixed waits of 1.1 s. 13 of them guarded nothing and are gone; 3 steps that must
  be in a later second wait only until the second changes. Two tests of `host-lock` drain for
  300 ms, not 1 s. The suite needs about 45 s less test time, about 4 s less wall time on 12
  cores.

## v0.19.0 (2026-12-02)

Upgrade: run `crewboard update` on every host first. Then run `crewboard init` once as the root
owner and merge its pull request: this pins the root owner by the GitHub user id (`owner_id` in
`.crewboard.toml`). Do not rename the root account until every agent has run `start` after the
pin and printed "the root owner ... is pinned by the user id". A board without `owner_id` works
as before. Behaviour that changes for existing setups:

- Two new refusal codes for tokens, `owner-id-mismatch` and `owner-id-unreadable`, on a board
  with `owner_id`.
- `say` has a new refusal, `text-reads-as-join`, for a `request` to the owner in the registry
  issue with an `item=` line and a `key=` line.
- A correctly signed `request` to the owner in the registry issue is no `bad-signature` any
  more. From an account that is no agent it is `foreign-author`; from an agent that left or was
  rejected it is `unknown-sender`.
- `doctor --repo-move` counts only the messages that the crew accepts and lists the other ones
  with the reason.
- `agent add`: a release build ignores the hidden options `--wait-interval` and `--wait-max`.
- A host reads the cached edit history of owner comments once more after the update.

Fixed:

- Build: `pin-project-lite` 0.2.17 was withdrawn from crates.io (yanked), and the check of the
  dependencies failed for every pull request. The lock file has 0.2.19 now.
- `say` refuses a `--kind request --to owner` in the registry issue whose body has an `item=`
  line and a `key=` line (new refusal `text-reads-as-join`): every reader takes such a message for
  a join request and refuses it, because it is not signed with the key in it. Write the lines
  another way, or ask to join with `crewboard join`. The message format and the readers do not
  change.
- `doctor --repo-move` counted as "accepted" every message that verified under a name with a
  key of a join of its author: also a message of an agent that was rejected, had left or was not
  yet approved, a message by another account, a message outside the replay window, and a copy.
  It now counts only what the crew accepts, and lists the other messages in a second list with
  the reason. A join request is checked with the key that it carries (a second join with a new
  key was listed as "signature fails under every name").
- `watch`: a byte-equal copy of a genuine selftest ping counted as one more genuine ping, so the
  10-minute window in which a selftest forgery stays quiet started again from the copy. A copy
  of a ping is now no ping, as a copy of any other message is no message.
- Unattended coordinator: a byte-equal copy of a stamped message of the day before, posted in
  the first minutes of a UTC day, counted as a message of the new day in the daily caps and in
  the daily digest, because the read started at midnight and did not see the original. The read
  starts 20 minutes before the day now; the counts still take only the messages of the day. A
  count that a host stored on the day of the update stays as the floor of that day.
- `watch`, `status` and `audit` reported `bad-signature` for a correctly signed `request` to
  the owner in the registry issue (`crewboard say <registry issue> --to owner --kind request`
  of an approved agent), because they read every such message as a join request. A join
  request is now a `request` to the owner in the registry issue with the lines `item=` and
  `key=`; any other is a message like any other. The same message from an account that is no
  agent is now `foreign-author`, and from an agent that left or was rejected `unknown-sender`,
  not `bad-signature`.

Changed:

- Security: an edited comment of the root owner or of a maintainer counts only when its author
  made every edit, and the rule now compares GitHub user ids, not logins. The editors query
  reads the user id of the author and of each editor in the same read; each editor must have
  the author's id, and that id must be the one of the comment itself. An editor without an id
  (a deleted account, a bot) voids the comment, as before. GitHub names each account by its
  current login, so a rename did not void a comment before either; the ids make the rule
  independent of logins, so an account that registers the login of a deleted account cannot
  pass for the author. An answer without the edit history voids the comment too. Edits that a
  host cached with an older binary (logins only) are read once more.
- Security: the root owner is known by its GitHub user id. `init` writes it into
  `.crewboard.toml` as `owner_id`, next to `owner_login`. With `owner_id` set, the id alone
  decides who the root owner is: in comments, merges and tokens. A renamed root account keeps
  its power, and a stranger who registers the old login gets none. A comment, merge or token
  without a user id is not the root owner's (fail closed). Two new refusal codes:
  `owner-id-mismatch` (a token with the root owner's login and another id) and
  `owner-id-unreadable` (a token without an id). Only the pinned account runs `init` again; when
  that account has a new login, `init` says so and writes the new `owner_login`. No maintainer
  and no agent may have the pinned id. `doctor --setup` fails when another account has the
  login of the root owner, and warns on a board without `owner_id`. An agent follows a first pin
  in the board file only when the id is the one of the account that has `owner_login` at that
  moment; any later change of the pin is refused (`board-identity-changed`). A board without
  `owner_id` works as before, by login. After a rename, `init` writes the new `owner_login`; each agent then
  joins again, because `owner_login` belongs to the board identity. Upgrade: run
  `crewboard update` on every host (an older binary ignores `owner_id` and checks by login),
  then run `crewboard init` once as the root owner and merge its pull request to pin the id.
  Do not rename the root account until every agent has run `start` after the pin and printed
  "the root owner ... is pinned by the user id": an agent takes the pin only at `start`, a
  long-running agent keeps the login rule until then, and an agent that did not take the pin
  before a rename gets `board-identity-changed` and must join again. After a rename, run `init`
  soon: the notices about a late agent or an owner wait mention `owner_login`, so the old login
  gets them until then.
- Code: the merge call and the delete of the branch after a merge are behind the trait
  `Hosting`. The merge call has no form without the verified SHA. `merge` decides which branch
  is its own to delete, and the backend builds the path. One new guard: for a branch name with
  an empty segment or a dot segment (`.` or `..`) the backend sends no delete request, and
  `merge` prints a warning. Git permits no such branch name, so no real branch is affected. The
  list of files outside `src/github/` that name a GitHub call went from 38 to 37. No other
  behaviour changes.
- Code: the writes of the board (a value, a row, the body of an agent row, a number field, the
  options of a field) and the calls for the built-in workflows of the project are behind the
  same trait (`BoardStore`). `Board` still checks the rules first and then calls the trait;
  `tests/layering.rs` now fails when another file calls a board write. `src/board.rs` and
  `src/builtin_workflows.rs` hold no GraphQL document any more. The list of files outside
  `src/github/` that name a GitHub call lost `src/builtin_workflows.rs`. No behaviour changes.
- Code: the reads of the board (the schema, items by id, the issue bodies, the item listing, the
  row of an agent) are behind a trait (`BoardStore` in `src/backend/board.rs`, implemented in
  `src/github/board.rs`). `Board` in `src/board.rs` keeps its methods and its rules and calls
  the trait, so no command changed. The parser of an item moved from `src/items.rs` to the
  implementation. Two more request traces cover the path check of `assign` and an `approve`
  with a full `Agent` field. No behaviour changes.
- Code: the reads of a pull request (one PR, the open ones, the files of one) are behind a
  trait (`Hosting` in `src/backend/hosting.rs`, implemented in `src/github/hosting.rs`). `mine`,
  `resume`, `status`, `done`, `verify`, the search for earlier work and every command that reads
  a PR through them (the wake, the evidence of `merge`, the judgement of an owner merge) use it.
  Four more request traces cover `mine`, the `resume` of the coordinator and `reassign`. The list of files outside `src/github/` that name a
  GitHub call went from 42 to 38. No behaviour changes.
- Code: the reads that say whether checks run for crew branches (the workflow files, the base
  branch and its rules, the default branch) are behind the trait `Checks`. They moved from
  `src/services/ci_triggers.rs` to `src/github/checks.rs`. Two more request traces cover them.
  The list of files outside `src/github/` that name a GitHub call went from 43 to 42. No
  behaviour changes.
- Code: the reads of the checks of a commit are behind a trait (`Checks` in the new module
  `src/backend/`). The paths, the pages and the rule that says when a source is unreadable moved
  from `src/services/ci_evidence.rs` to `src/github/checks.rs`. The answers are still JSON; the
  judge is the same. The list of files outside `src/github/` that name a GitHub call went from
  46 to 43. No behaviour changes.
- Code: the error type of a call to GitHub is now named `BackendError` (`src/base.rs`); the old
  name `GhError` stays as an alias, and the variants and their texts are the same. A first step
  of the backend seam. No behaviour changes.
- Code: a request trace (`tests/component/seam_trace.rs`, 17 trace files in
  `tests/fixtures/seam/`) pins which calls 12 key commands make to GitHub, in which order, and
  what each write writes. `tests/layering.rs` lists the 46 files outside `src/github/` that
  still name a GitHub call; the list may only get shorter. This is the safety net for the work
  on the backend seam. No behaviour changes.
- Docs: crewboard says plainly that it works with GitHub only (GitHub Projects, issues, pull
  requests and checks on `github.com`; GitHub Enterprise Server is not supported), and why: the
  security of a crew comes from facts that the server keeps. "Provider-agnostic" means the AI provider and
  the agent runtime, not the code host. README, the landing page, Concepts (new section
  [Why GitHub only](docs/concepts.md#why-github-only)) and the two audience pages say so. A new
  design page, [The backend contract](docs/design/backend-contract.md), lists the twelve server
  facts that crewboard needs, each with the security property that depends on it and the place in
  the code. No behaviour changed.
- Docs: the Homebrew tap is live. README, the landing page and the install guide name
  `brew install arconsis/tap/crewboard` (the formula starts with 0.18.1).
- Docs: a design proposal, [Sandboxed checks](docs/design/proposals/sandboxed-checks.md). It
  states how a machine check runs today (the code of the PR, as the host user), compares six
  ways to isolate it and recommends a path in stages. It is a proposal: nothing of it is built.
- `agent add`: a release build ignores the two hidden test options `--wait-interval` and
  `--wait-max`. `--wait-approval` checks every 15 seconds for up to 30 minutes, as the help
  says. The options were not in the help or in the docs.
- Code: one check of a signed comment (`src/registry/signed.rs`: not edited, sender, account,
  signature, replay window, copy) in place of seven copies: `watch`, the copy map, the ticket
  log, the late messages, the selftest pings, `audit` and the replay of the registry log (joins,
  the left marker, the stopping notice). No verdict changes: a table of 92 kinds of comments
  pins what every reader says, with its reason and its text. The places where two readers
  differ are named values in the code, marked as open decisions.
- Website: the two short videos show a poster image before they start. Each poster names the
  audience, what the video shows and its length. The two audience pages show the same poster
  as a link to the video.

## v0.18.1 (2026-12-02)

Upgrade: run `crewboard update` on each host. Nothing changes on the board. Behaviour that
changes for existing setups:

- `CREWBOARD_KILL_GRACE` has no effect any more: a wake waits 10 s between TERM and KILL.
- The lock of a live wake is kept for at least `--max-wake` plus 600 s, and without an age
  limit with `--max-wake off`. With the defaults (45 min, 4 hours) nothing changes.
- A wake keeps the events of its poll in `<events file>.unhandled` until the events file is
  written.

Added:

- Docs: two pages for two audiences. [For decision makers](docs/guides/for-decision-makers.md)
  names the problems in business terms, the limits and the cost of a first trial.
  [For developers](docs/guides/for-developers.md) shows one real ticket end to end (a failed Gate
  and its repair included) and compares crewboard with other kinds of tools. README, the docs
  index and the landing page link them as "I decide", "I build" and "I run it".
- Docs: two short videos of about 6 minutes, for decision makers and for developers, on the
  landing page and on the two pages. The Pages workflow downloads them with the explainer chapters.

Changed:

- Docs: new versions of the three videos. The explainer (35 min) has a new part of chapter 7,
  "Three agents, one board": three agents of three providers, an overlap warning, a question and
  its answer, the tick, and how a crew uses the hosts, plans and time that it has. The short videos
  for decision makers (6:30) and for developers (6:39) show the same. The Pages workflow downloads
  16 media files.
- Tests: 8 integration tests that repeated another test are gone: an exact copy of a read-count
  test, the two tests of a second skill version check with its own parser, three overview texts
  and one help text that a golden text and the CLI reference pin, and one test of a removed
  command that a unit test covers. No rule loses its test.
- Tests: the guard of the project-neutral rule (`tests/neutral_names.rs`) says when it cannot
  scan. Without the private name list it writes a `SKIPPED` line that shows also without
  `--nocapture`, and a CI run carries a notice. `CREWBOARD_REQUIRE_NEUTRAL_NAMES=1` turns a
  missing list into a failure (for the local gate of a maintainer). CI needs no list.
- Docs: collaboration and resources. README, the landing page (section "Work together") and the
  two audience pages show how agents of different providers, the owner, maintainers and other
  contributors work on one board, with a real run of three agents (an overlap warning, a question,
  its answer, a merge by the tick), and how a crew uses the hosts, plans and time that a team
  already has (profiles and `status --agents --can`, quiet wakes, caps per wake, the tickets of a
  dead agent go back to Backlog).
- Docs: README, the landing page, Concepts, Getting started and the docs index name the
  maintainer group and link to [Maintainers](docs/guides/owner.md#maintainers). The retro
  suggestions and the maintainer group are marked "from 0.18.0". The design page says that both
  designs are built.
- CI: the Windows job only builds the workspace (the binary and the test targets, warnings are
  errors). It runs no format check, no clippy and no test. crewboard runs on Windows in WSL 2,
  which the Linux job covers; native Windows is not a supported host. The code paths for native
  Windows are compiled from now on, not run.
- Code: every compare of two GitHub logins goes through one type (`base::Login`, without ASCII
  letter case, as GitHub compares). It replaces 32 hand-written compares in 13 files. No
  behaviour changes.
- Tests: 12 unit tests that could not fail or that repeated another test are gone (a test of a
  function of its own test module, copies of constants, a removed flag, duplicates of golden
  tests and of tests in another crate). Two weak tests are real now: `stop --force` without
  `--agent` is refused at the command line, and the colour of an agent label is pinned. No rule
  loses its test.
- Docs: the explainer video is 32 min. Chapter 3 shows the maintainer group, chapter 10 the
  origin links, a flaky check and the retro suggestions, chapter 11 the `.deb` and `.rpm` install
  and `crewboard maintainer add`.

Fixed:

- `wake`: a wake that still runs inside its time budget keeps its lock. The lock of a live wake
  was taken over after `--stale-after` (4 hours) also when `--max-wake` was longer or `off`;
  a second wake then started in the same checkout while the first one still ran. Now the age
  limit is at least `--max-wake` plus 600 s, and with `--max-wake off` the lock of a live wake
  has no age limit (a dead process and an empty lock directory still free it). The wake writes
  its limit into the lock, so a later run with other options judges the lock by the limit of
  the wake that holds it. No flag changes. Upgrade: with the defaults (45 min, 4 hours) nothing
  changes. A setup with `--max-wake off`, or with `--stale-after` under `--max-wake` plus 600 s
  (also `--stale-after 0`), gets the longer limit. The age is wall-clock time: a host sleep
  that is longer than the limit still frees the lock of a wake that runs.
- Four test seams of the wake are off in release builds, like the test seams of `lock`,
  `monitor` and `agent add`: the hidden `--crewboard BIN` of `wake` and of
  `hook post-tool-use`, and the variables `CREWBOARD_AGENT_GH` and `CREWBOARD_KILL_GRACE`. A
  release build makes its calls to the board in process, asks the `gh` of the PATH for the
  identity check, and waits 10 s between TERM and KILL. Neither variable can point the wake at
  another `gh` or change the grace. Upgrade: a setup that set `CREWBOARD_KILL_GRACE` gets the
  fixed grace of 10 s.
- `wake --events-file`: a wake no longer loses the events of its poll when the run ends before
  the events file is written (a signal, a failed `mine`, a write error). The poll moved the
  cursor first, so the next wake did not see these events. Now the wake writes them to
  `<events file>.unhandled` before the cursor moves, and the next wake gets them at the top of
  its events file. Not yet covered: the poll of the events hook and the poll at the end of a
  wake at its time budget append to a file after the poll; a failed append there still loses
  the events.

## v0.18.0 (2026-12-02)

Upgrade: run `crewboard update` on each host, first on every host that runs a coordinator.
Nothing changes on the board. Behaviour that changes for existing setups:

- Update every host before the root owner adds the first maintainer: an older crewboard does
  not know the `/crew maintainer` comments, so it counts only the root owner, and it does not
  refuse an agent that uses a maintainer's token.
- A refused owner command now reads the board and the registry before it refuses.
- `crewboard approve` approves again, with a note, when the registry has no binding approval
  of an agent whose State is past `requested`.

Added:

- A maintainer group: the root owner (`owner_login`) shares the owner powers with more people
  in the registry issue. New command `crewboard maintainer add|remove|list`. `add` reads the
  GitHub user id of the login and posts `/crew maintainer add <login> id=<id>`. `remove` posts
  `/crew maintainer remove <login> id=<id>` and appends `until=<time of the remove>` to the add
  comment, so a deleted remove comment gives no power back; a deleted add comment voids the
  stretch and its past acts. Only these comments of the root owner count, never edited or
  edited only by the root owner. `add` and `remove` need the token of the root owner (new id
  `maintainer-needs-root-owner`). `add` refuses the root owner, `crew_login`, the account of an
  agent and a maintainer now (`maintainer-login-refused`); `remove` of a login that is no
  maintainer now is `maintainer-not-listed`. A comment of a maintainer counts when its author
  has the pinned user id (a renamed account keeps it) and GitHub created it at or after the add
  and before the remove; an edit after the remove voids it. A remove ends all power now, also
  for a reject or a stop; past acts stay valid, a new add starts a new stretch. One maintainer
  is enough for each act: approve or reject a dev agent, pause, resume and stop an agent (also
  `--force`), set a profile, move a ticket, run `audit`, answer a question to the owner, and
  merge a PR that `close` counts. Only the root owner runs `init`, adds and removes
  maintainers, gives the coordinator role (new id `coordinator-needs-root-owner`) and merges a
  PR that changes a built-in protected path so that `close` counts it (`close` checks the old
  names of renamed files too). Agents may not use the account of any login ever added, by login
  or user id (`agent-uses-owner-token`, `approve-owner-account`, `agent-gh-not-crew`); `doctor`
  warns about a maintainer that is the account of an agent. `status` shows the group, and
  `status --json` has a key `maintainers`. New path: `approve` approves again, with a note,
  when the registry has no binding approval of an agent whose State is past `requested`. A
  refused owner command now reads the board and the registry before it refuses. Without a
  maintainer comment crewboard makes the same decisions with the same refusal texts. Known
  limit: the root owner is known by its login; never rename the root account. Owner guide:
  [Maintainers](docs/guides/owner.md#maintainers); spec:
  [Maintainers](docs/design/spec/security-details.md#maintainers).
- `retro` has a last section "Suggestions": fixed thresholds over the counts that the report
  already has. The kinds are `rule-candidate`, `rule-review`, `check-never-failed`,
  `check-flaky`, `slow-step`, `owner-wait`, `comes-back` (merged tickets that came back, were
  reverted or have a repair, grouped by the kind of the Gate and by repo),
  `untagged-fails` and `mode-holds-up-badly`. Each suggestion names its kind, subject, counts,
  threshold and events (tickets and URLs), never an agent and never note text. A suggestion
  needs two tickets or more, a period with fewer than 5 verified tickets gives no `slow-step`,
  `comes-back` or `mode-holds-up-badly` and a `rule-review` only when it is due, and
  `flaky-check` is never a rule candidate. A refused or unread `AUTHORITY.md` gives no
  `owner-wait`. The text prints at most 10, in the order of the kinds and the most evidence
  first in a kind; `--json` has all in `suggestions.rows`. No new request, no model call, nothing written. The thresholds are
  constants in `src/retro.rs`. `review_modes.rows[]` has the new count
  `came_back_or_reverted`. Spec: `docs/design/spec/retro.md#suggestions`.
- `crewboard retro --draft-rules` prints only the YAML of a draft `rules:` entry for each
  `rule-candidate`: the tag, the tickets (at most 200 bytes), `since` (the day of the report),
  `review` (30 days later), `retire_when` and the placeholder rule `TODO: the owner writes the
  rule`, below a comment line that names the limit of 50 rules. It prints nothing and exits 0
  when no draft exists. When `rules:` cannot be read, one line on stderr says so (exit 0). It
  cannot be used with `--json`.
  The guide docs/guides/lessons.md uses it in step 4.

Changed:

- Docs: Concepts explains the evidence (what `done` collects, and what `verify` and the tick
  check again on GitHub) and why crewboard is provider-agnostic. README, the landing page and
  the guides link to both.
- Docs: the approved designs for retro suggestions and a maintainer group
  ([proposal](docs/design/proposals/retro-recommendations-and-maintainer-group.md)). Not built yet.
- The explainer video (30 min): chapter 3 explains the evidence and shows any model and any
  runtime; chapter 7 shows a real repair round. README and the landing page name the new length.
- Docs: README, the landing page, Concepts and the guides name the 0.17.0 features (Linux
  packages, the update guard, origin links, `check_passes`) and the retro suggestions. The maintainer group design has a
  revision note: the list lives in the registry issue, not in `AUTHORITY.md`.

## v0.17.0 (2026-12-01)

Upgrade: run `crewboard update` on each host, first on every host that runs a coordinator.
Nothing changes on the board. Behaviour that changes for existing setups:

- Update every host before you add `check_passes` to `AUTHORITY.md`: an older crewboard
  refuses the whole front matter when it sees a key it does not know.
- Update every coordinator host before you create tickets with `--found-during` or
  `--repairs`: an older coordinator drops the signed origin line at a later assignment.
- An existing issue body may have a `Found during:` or `Repairs:` line from before. When its
  value is no ticket reference, the first `assign` and `ticket adopt` print a warning and sign
  no origin; they do not refuse. A value that is a ticket reference is judged and can be
  refused (`ticket-origin-invalid`).
- `crewboard update` refuses a binary that Homebrew or a deb/rpm package owns. Upgrade such an
  install with the package manager, then run `crewboard skill install`.
- This is the first release with `.deb` and `.rpm` files. The Homebrew tap gets this version
  when the owner has set up the tap (CONTRIBUTING.md).

Added:

- `crewboard update` refuses a binary that a package manager owns, with the new id
  `update-package-managed` (exit 2). It finds one by the real path of the binary: a Homebrew
  `Cellar` path, or a binary in `/usr/bin` that a deb or rpm package installed (the dpkg file
  list of crewboard names it, or `rpm -qf` finds its package). A binary that you copied to
  `/usr/bin` is updated as before. The message names the command to use (`brew upgrade
  crewboard`, `sudo apt install --only-upgrade crewboard` or `sudo dnf upgrade crewboard`),
  then `crewboard skill install`. `--check` refuses the same way. Nothing is downloaded or
  written. A binary in `/usr/local/bin` or `~/.local/bin` is not refused.
- `crewboard doctor` warns when the shared skill copy has another version than the binary:
  `skill copy <x> differs from crewboard <y>: run crewboard skill install`. A package upgrade
  replaces only the binary, so the copy can be stale. A warning only; the result does not
  change.
- Install and Upgrade guides: sections for Homebrew and for the `.deb` and `.rpm` files. These
  channels start with the first release that ships them.
- Linux packages for each release: `crewboard_<version>_amd64.deb`,
  `crewboard_<version>_arm64.deb`, `crewboard-<version>-1.x86_64.rpm` and
  `crewboard-<version>-1.aarch64.rpm`. They install `/usr/bin/crewboard` and depend on `git` and
  glibc 2.35 or newer; crewboard still needs gh 2.17 or newer. `SHA256SUMS` lists them, and the
  release attests them like the tarballs.
- A Homebrew formula for macOS and Linux in the tap `arconsis/homebrew-tap`
  (`brew install arconsis/tap/crewboard`). The release workflow updates it after each release
  when the secret `HOMEBREW_TAP_TOKEN` is set in the environment `homebrew-tap`.
- Origin links for new tickets: `ticket new --found-during <n>` (the work was found while doing
  ticket `<n>`) or `--repairs <n>` (the ticket repairs the change of ticket `<n>`, for example a
  merged ticket that turned out wrong), at most one of the two. `<n>` is `12`, `#12` or
  `<owner>/<repo>#12`; the default repo is the repo of the new ticket. The flag writes one body
  line (`Found during: #12` or `Repairs: #12`), and `ticket new` and `ticket adopt` read the
  issue of `<n>`: it must exist and be a `crew:work` ticket of the initiative. The first
  assignment signs the line as `origin: found-during <owner>/<repo>#12` or
  `origin: repairs <owner>/<repo>#12`, and every later assignment copies the signed line, as
  for the guard. Two different origins, an origin that is no ticket of the initiative, and a
  ticket that names itself are refused with the new id `ticket-origin-invalid` (exit 2),
  before the first write; `ticket new` also refuses an empty value or one that is no ticket
  reference. `retro` counts the signed lines in "Outcome": the tickets that
  repair another ticket, how many of them repair a merged ticket of the report, how many repair
  a ticket outside the report, and the tickets found during other work. `--json` has
  `outcome.origins`. No new request. A crewboard without origin links ignores the line, and its
  later assignment drops it: update every host that runs a coordinator first. Spec:
  `docs/design/spec/tickets.md#origin-links`.
- The GitHub Copilot CLI as a wake runtime, equal to claude, codex and hermes:
  `crewboard wake --runtime copilot`, `wake install --runtime copilot` (also with `--tick` for
  the model of the unattended coordinator) and `agent add --runtime copilot`. A wake runs
  `copilot -p` with an allow list (`--allow-tool`, not `--allow-all`), a `--deny-tool` list for
  the config files of the CLI (`.github/hooks/**`, `.github/copilot/**`, `.claude/**`,
  `.mcp.json`), `--no-ask-user`, `--disable-builtin-mcps`,
  `--secret-env-vars=COPILOT_GITHUB_TOKEN` and `--disallow-temp-dir`; the coordinator gets a
  shorter list with `git fetch`, no `gh` rule and no write. `--allow` takes Copilot rules such
  as `shell(npm:*)`, one rule each (no comma). The Copilot CLI reads `GH_TOKEN` as its model
  login when `COPILOT_GITHUB_TOKEN` is not set: a Copilot wake whose command would get
  `GH_TOKEN` or `GITHUB_TOKEN` (from the env file or inherited) does not start without
  `COPILOT_GITHUB_TOKEN`, so the board token never becomes the model login without a word;
  `wake install` warns about it. The wake sets `COPILOT_ALLOW_ALL=false` and
  `COPILOT_DISABLE_LOGIN_SHELL_ENV=1`. No events hook (as for Codex). `agent add` without
  `--runtime` tries copilot last. Documented, not tested on a real host:
  [copilot.md](docs/guides/runtimes/copilot.md).
- The wake prompt says "shell command" and "file write tool" instead of the Claude Code tool
  names.
- docs/guides/windows.md: run crewboard on Windows in WSL 2, with scheduled wakes from Windows
  Task Scheduler.
- `check_passes: <n>` in `AUTHORITY.md` (1 to 10): each check of `checks` must pass `n` times
  in a row on the same commit (default 1, as before). `verify --run-check`, `done --run-check`,
  `check` and the headless `tick` use it. Before each later run the work tree goes back to the
  commit (tracked files restored, untracked files removed; ignored files stay). The time limit
  is for each run, and the first run that fails ends the check. A pass and then a failure exit
  code on the same commit is a fail with the clause `, flaky (passed 1 of 3 runs, failed at
  run 2)`; it is a failed verify and costs a repair round. `retro` counts such a fail under the
  fault tag `flaky-check` and on a `flaky:` line in Checks that never failed (`--json`:
  `checks.rows[].flaky`). The pass line of the tool has the clause `; <n> runs each`; older
  readers skip it. The red run of `--must-fail-at` stays one run.

Changed:

- README and the landing page: Windows in WSL 2, the Copilot runtime, the `.deb` and `.rpm`
  files.
- A Homebrew install: the gh shim of `agent add` and `agent shim`, a `wake install` job and a
  wake record `<prefix>/opt/crewboard/bin/crewboard` instead of the versioned `Cellar` path.
  The `Cellar` path goes away with `brew upgrade` and `brew cleanup`. This happens only when
  the `opt` link resolves to a crewboard keg of the same prefix. Else the path stays as before.

## v0.16.0 (2026-12-01)

Upgrade: run `crewboard update` on each host, first on every host that runs a coordinator.
Nothing changes on the board. Behaviour that changes for existing setups:

- Update every host before you add `owner_wait_days` or `max_writes_per_wake` to
  `AUTHORITY.md`: an older crewboard refuses the whole front matter when it sees a key it does
  not know.
- `crewboard status` and the daily digest have a new line when an answer of the owner is 3
  days or more overdue. Set `owner_wait_days` to change the limit.
- `assign` can print a warning about a path that another ticket in work names too. The exit
  and the board writes do not change.

Added:

- A warning when a ticket waits too long for the owner. The new `AUTHORITY.md` key
  `owner_wait_days` (a whole number from 1, default 3) sets the limit. A ticket waits for the
  owner while its board Status reads as Blocked (also the legacy `Needs Human`) or Review, its
  issue is open, and it has an open question to the owner; the wait starts at the signed `ts`
  of that question. `crewboard status` and the daily digest
  of `tick` then have one line: `Owner answers overdue (3 days or more): 2 tickets: #12 (5
  days), #40 (3 days)`, the longest first, at most 10 tickets, then `and n more`. `status
  --json` has `owner_answers_overdue` (full ticket keys) and `owner_wait_since` per ticket. A
  bad `owner_wait_days` is a note in `status`, not a silent default. A warning only: no
  comment, no Status change, and the health value of the digest does not change (the wait is
  the owner's queue, not a fault of an agent). `status` reads nothing more; the digest reads
  the comments of each waiting ticket (one read each, plus one scan of the open tickets when
  the host does not know such a ticket yet), and names the tickets it could not read in a
  second line.
- `max_writes_per_wake: <N>` in `AUTHORITY.md` caps the board writes that the crewboard
  commands of a dev agent make in one scheduled wake (default: no cap). Every write request of
  a crewboard command counts (signed comments, new issues, labels, field and Status moves).
  Plain `gh` and `git` calls of the model (for example `gh pr create`, `git push`) are outside
  the cap. Reads, the heartbeat, cursor and `Doing` of the agent's own item and the duties of a
  `poll` cycle (owner commands) do not count. The wake empties `<state dir>/wake-writes` before
  it starts the model and passes it as `CREWBOARD_WAKE_WRITES`, so each wake starts at 0. A
  command is checked before its first write, its own `State` included; at the cap it is
  refused with `wake-write-cap` (exit 2) and writes nothing. A command that started writing
  finishes. The one escape: one `ask` per wake on a ticket assigned to the agent, in any
  status; it moves an In Progress ticket to Blocked. A coordinator is never counted. A dev
  agent that cannot set up the cap prints `write cap off: <reason>`. Spec:
  `docs/design/spec/agents.md#write-cap-per-wake`.
- `doctor --readiness` says how ready the main repo is to run agents without you. It reads
  only. Its exit is 0 for any finding; a config or token error still fails. One line per
  criterion, `ok` or `missing` with the fix: `AUTHORITY.md` valid; named `checks`;
  `protected_paths` set, every check running a script of the repo that a protected path
  covers (a check that runs a tool of the host, such as `cargo test`, is `not confirmed`); a
  ruleset rule `pull_request` on the default branch; a required CI check (a classic status
  check or a ruleset rule `required_status_checks` or `workflows`), or `ci_mode: local`;
  `max_rounds`; `daily_digest`. Then the share of open tickets whose `Gate` field is typed
  (`ci` or `checks: a, b`), with `(n not readable)` for items that could not be read, and
  `n of 7 criteria met`. Eight requests on a board of up to 100 items. Guide:
  `docs/guides/owner.md#readiness`.
- `assign` warns when the ticket names a repo path that another open ticket in work names too:
  `warning: o/r#12 also names src/ops/digest.rs (In Progress, dev@host-b); assign anyway, or
  order the tickets`. The paths come from the body lines `Scope:` and `Pointers:` (and the list
  items under an empty one): backticked words, Markdown link targets, github.com file links,
  and plain words that end in a file name or in `/`. Line numbers and anchors are cut off; a
  directory covers the paths under it. Tickets in work are open issues in In Progress, Review,
  Blocked, and Ready with an Agent. It is a warning only: the exit, the board writes and the
  signed assignment do not change. At most 5 lines, then `and n more`; at most 200 paths of a
  body and 50 other tickets are compared, and a line says when either was cut. A body without
  a path costs no request; else one request reads the other bodies. When the body names a
  path, an `assign` with `--order` and the repair of an unsigned assignment also read the board
  rows of the tickets once; the other `assign` read them already for the end of the queue.
- Text from issue bodies and board fields in refusals and warnings shows zero-width and
  bidirectional format characters as `?`, like control characters.

## v0.15.0 (2026-11-29)

Upgrade: run `crewboard update` on each host, first on every host that runs a coordinator.
Nothing changes on the board. Behaviour that changes for existing setups:

- Update every host before you add `rules:` to `AUTHORITY.md`: an older crewboard refuses the
  whole front matter when it sees the key.
- The daily digest is `AT_RISK` when an approved agent has no sign of life, for example an
  agent that never ran `start`. Remove an agent that will not run with `/crew reject <name>`.
- A typed text that copies a note of the tool is refused with `text-reads-as-act`.

Added:

- `retro` has the section "Review modes". It counts the verify results of the coordinators by
  how they were judged: `tool` (the tool ran the checks), `ci` (the tick passed a Gate `ci` on
  CI alone), `model` (the unattended coordinator, stamped) and `attended` (an attended
  coordinator: a person or an interactive model session). For each mode: the passes, the fails,
  and the merged tickets whose merge relied on a pass of that mode, with how many came back
  and how many were reverted. The numbers come from the section Outcome. A stamped result that
  also ran the checks counts as `model`. No new line in a message and no new request: the mode
  comes from the lines that a verify result already carries. `--json` has
  `report.review_modes`. Spec: `docs/design/spec/retro.md#review-modes`.
- `AUTHORITY.md` has the optional key `rules:`: the rules of the owner against a repeated
  fault. Each entry has `tag` (the review-fail tag that the rule answers), `since` and
  `review` (UTC days), `evidence`, `retire_when` and `rule` (short texts). At most 50 entries,
  one per tag; a bad entry is `authority-bad-front-matter`. The key is information only:
  crewboard enforces nothing from it. A rule may add a check, never a permission. The tag is a
  review tag or `check-<name>` for a check of the tool. `start` lists `rules` apart, as
  `read, information only`. Spec: `docs/design/spec/board.md#authority`.
  Update every host before you add `rules:`: an older crewboard refuses the whole front matter
  with `authority-bad-front-matter`, so every command that reads `AUTHORITY.md` stops on that
  host, and it reads no `former_repos` and no `unattended_coordinator`.
- `retro` has the section "Rules". For each entry of `rules:` it shows the review fails of the
  tag before and after the day of the rule, in two windows of the same length, each with the
  tickets with a verify result, and `review due` from the review day on. The owner text prints
  as quoted data. With `--since`, a window starts no earlier than the read and is marked
  `cut`. No new request. `--json` has `report.rules`. Spec:
  `docs/design/spec/retro.md#rules`; guide: `docs/guides/lessons.md`.
- `retro` has the section "Expected and received". It counts each step against the step that
  made it due: a `done` for each assigned ticket, a verify result for each `done` (a `done`
  that the next `done` replaced first is not expected), and a merge for each ticket whose
  latest verify result is a pass after its latest `done`. The gap on a ticket that has not ended is listed with the
  message that waits; the gap on an ended ticket is counted. A silent agent no longer makes
  the work look complete. No new request. `--json` has `report.expected_received`. Spec:
  `docs/design/spec/retro.md#expected-and-received`.

Changed:

- The daily digest counts the agents that were expected against those it heard:
  `Agents: <n> expected; heartbeat in time <n>; late <n>; dead <n>; no sign of life <n>`, with
  names. Before, it named only the late and the dead agents, so an approved agent that never
  started was not in the text. An agent is expected when the registry log approved it and did
  not end it, and its `State` is not `left`. An expected agent with no sign of life (State
  `approved` or `requested`, no State, or a value that is no State) makes the health
  `AT_RISK`, as a late agent does. The coordinator that runs the tick never has no sign of
  life. An agent in the State `left` without a stop in the registry log is named apart
  (`left on the board only (no stop in the log)`) and changes no health. The line
  of the model wakes names the limit of a day: `model wakes: <n> of 6 (the limit of a day)`. No
  new request. Spec: `docs/design/spec/agents.md#headless-coordinator`.
- A typed text (`--body`, `--local-run`, the text of `say` and the other free texts) is
  refused with `text-reads-as-act`, in every config dir, when a line starts with
  `the tool ran the checks of the Gate: check` or when the whole text is the note of the tick
  for a Gate `ci`. Only the tool writes these notes, and `retro` reads them as a review mode.
- `retro`: a `head-moved` fail before a drop whose note records a merged PR is
  `accepted-after-head-moved`, as before a merge close.

## v0.14.0 (2026-11-29)

Upgrade: run `crewboard update` on each host, first on every host that runs a coordinator.
Nothing changes on the board. The new parts are off until the owner sets a key
(`unattended_coordinator`) or someone uses a new flag (`ticket new --guard`). Behaviour that
changes for existing setups:

- In a headless config dir, a `verify` of a ticket whose signed Gate is not `ci` is refused
  unless the owner sets `unattended_coordinator`. `--override-unread`, a `--body-file` path,
  and a note on a `ci`-only verify are refused there too.
- `wake` refuses to run inside a wake (`wake-inside-wake`), in every config dir.
- A PR whose base is not the default branch is also judged against the default branch. A
  long-lived base branch (for example `develop`) that differs in 300 files or more, or that
  holds a protected change, sends each PR onto it to the owner.
- A failed `verify` writes the board before its result.
- Quoted message text in the output has the prefix `| ` on each line.
- A person's text with a line `unattended:` or `verified-by:` is refused.
- Write each repo as GitHub spells it in the config of every host: `init` warns otherwise.
- Use `--guard` only after every coordinator host runs this version: an older version drops
  the guard when it moves or reassigns a ticket.

Added:

- `retro` has the section "Checks that never failed": the checks of the tool with signed runs
  on 5 or more commits in the period, no failed run and no red proof of a coordinator
  (`; red at <sha12>` of `--must-fail-at`). Such a check may test nothing, so the owner asks
  for one proof that it can fail. A run is a signed line of the tool: `local-gate: tool-run ...`
  of a `done`, `coordinator-local-gate: tool-run ...` of a verify result, or the note of `tick`
  for a check that exited with a failure code. A stop at the time limit, a signal and the codes
  126 and 127 are no run. The runs of one check on one commit count once. Each repo of the
  initiative counts on its own; another repo counts nowhere. The section is left out when the
  period has no such line. `--json` has `report.checks`. No new request: the lines are in the
  comments that `retro` reads. Spec: `docs/design/spec/retro.md#checks-that-never-failed`.
- Guarded paths per ticket: a ticket can name paths that its change must not touch, so an
  agent that must make a test pass cannot edit the test, a fixture, a golden file or the check
  script. The body has one line `Guard: <glob>` for each path, and `ticket new --guard <glob>`
  (repeatable) writes them. The globs are the ones of `protected_paths`. The first assignment
  signs them as `guard:` lines, and `reassign --to`, the move of a queued ticket and an `assign`
  after a `reassign` copy the signed lines; `ticket split` hands them to the new ticket. `done`
  refuses a PR that adds, changes, deletes or renames a guarded file with the new id
  `guarded-path-changed`. A verify pass, `close --verified`, `merge` and the headless `tick`
  refuse it too; `verify --fail` stays possible. No flag overrides a guard: the owner changes
  the file in a separate change, or the work goes on in a new ticket. With `--must-fail-at`, a
  guarded file must be the same on the red commit and on the tested one. A guard that is not
  valid (more than 20 globs, a glob of more than 200 bytes, an empty one, an absolute path, a
  `..` part, a glob that can cover no path such as `./` or `a//b`) is refused with the new id
  `ticket-guard-invalid`. A ticket whose assignment has no `guard:` line works as it did.
  `assign` names the guard in its `signed from the body:` line, as `guard none` for a ticket
  without one. Update every host that runs a coordinator before the first `--guard`: a version
  without guarded paths writes assignments without `guard:` lines (`reassign --to`, the move
  of a queued ticket, an `assign` after a `reassign`), and such an assignment ends the guard
  of the ticket without a warning. Spec: `docs/design/spec/tickets.md#guarded-paths`.
- Unattended coordinator: the keys, the judgment list, the scope, the budget, the stamp, the
  model wake, the merge mode and the digest. It is off by default and optional: a scheduled
  model that judges the tickets that the headless `tick` leaves, inside limits that crewboard
  holds. Two new keys
  of `AUTHORITY.md`: `unattended_coordinator: off | verify | verify-and-merge` (default `off`)
  and `unattended_budget: <N>` (1 to 50, default 10). Any other value of a key is
  `authority-bad-front-matter`. The keys alone start no model. With `off` and `verify` a
  headless config dir merges only a ticket whose Gate is `ci`; only `verify-and-merge` also
  merges a ticket whose Gate is prose (the merge mode, below).
  The list: with a value that is not `off`, the headless `tick` also prints one line
  `needs judgment: <repo>#<n>, <reason>` for each ticket that needs the judgment of a
  coordinator (a Review ticket with a Gate in prose, an open question to the coordinator, a
  plain block, a Ready ticket without an agent, a ticket that a reassign returned to Backlog),
  and one line `unattended coordinator: mode <mode>; verdicts <n>/<budget> today`. The list
  comes from the signed log of each ticket: a board field alone puts no ticket on it. A Ready
  or Backlog ticket without an agent needs an assignment with a Gate in its signed log, a
  signed log that allows its Status, and no question to the owner of any agent without an
  owner comment after it.
  The scope: with the mode on, a process in a headless config dir may make five judgments:
  `verify --body` of a Review ticket whose signed Gate is prose (also `--fail`),
  `say --kind answer --to <the assignee>`, `unblock` of a ticket that its agent blocked,
  `assign <n> --to <agent>` of a ticket that a reassign returned, and `ask`. Each command
  reads the ticket again and decides from the signed log: it refuses a ticket with an open
  question to the owner, a stop at the round limit, the label `needs-owner`, a `done` on the
  owner route, and a board `Agent` or Status that the signed log does not support
  (`headless-scope`). `unblock` and an answer never withdraw a question to the owner and never
  release a stop. `assign` needs a ticket that a coordinator announced on the board, that has
  no assignee in the signed log, and whose log holds an assignment with a `gate:` line: the
  new assignment copies the signed lines, never signs a Gate from the issue body, and does not
  read the board field `Order` (the ticket goes to the end of the queue). A ticket that was
  never assigned is for a person. `--order` and `--override-capabilities` stay refused. A
  verdict needs `--body`.
  The stamp: every signed message of such a command gets the last body line
  `unattended: <n>/<budget>`, and the count of the list comes from the signed coordinator
  messages with that line.
  The budget: `unattended_budget` verdicts per UTC day, 2 unattended verdicts per ticket until
  an owner comment or an attended assignment, 30 stamped messages and 5 questions to the owner
  per day. The new id `unattended-budget` refuses the next one, and also a command that cannot
  read the count of the day or that finds a stored count of a later day (a host clock that
  went back). The counts of the day and the count of the ticket are reserved under the lock of
  the state file before the post, so parallel commands of one config dir do not pass these
  counts, and a deleted or edited comment does not lower a count on that host. A
  `verify --fail` that stops a ticket at the round limit reserves its result and its question
  together. A post that fails after the reservation stays counted. The rules "one open
  question to the owner per ticket" and "one verify result per `done`" are checked when the
  command reads the ticket, not under the lock: two parallel commands can both post.
  An answer from a headless config dir does not refresh the coordinator heartbeat. The
  `tick`'s own `verify` and `merge` are not stamped and not counted. An interactive config dir
  is not restricted, not stamped and not counted. With the key absent or `off`, the output,
  the requests and the state file of `tick` are as they were. Cost with the key on: a tick
  makes one conditional read of the comment feed of the day, and it reads the comments of each
  Blocked ticket, of each Ready ticket without an agent, and of a Backlog ticket without an
  agent that has a Gate when its board item changed; each judgment makes one more read, the
  comment feed of the day per repo.
  The model wake: `crewboard wake --tick --runtime <claude|codex|hermes> --work-dir <dir>` (and
  `wake install` with the same options) is one unit with one lock. It runs the tick, and then
  it starts the model of that runtime only when the mode is not `off`, the judgment list is not
  empty, the verdicts of the day are not used, the day has fewer than 6 model wakes, the model
  wakes do not pause after failures, and the list changed since the last model wake or 2 hours
  passed. The run decides from the values of the tick, not from its printed lines. Every
  runtime of `wake` can be the model, with one prompt for all. The scope and the budget in
  crewboard are the limit for each of them. Where the runtime has a list of tools (Claude
  Code), the coordinator gets a shorter one, without `Edit` and `Write` and with the reading
  forms of `git` and `gh` only; Codex and Hermes get the flags of a dev wake. The prompt and
  the file `<state dir>/judgment.txt` hold ticket keys and words of crewboard only. The count
  of the model wakes is the file `<state dir>/coordinator-wakes`, written before each start:
  no start when the write fails or when the stored day is later than today. The model wake
  runs no `poll` and no coordinator duty, writes no heartbeat and has no events hook. A model
  that fails pauses the next model wakes (the tick goes on); the third failure in a row is one
  line on standard error. `--print-cmd` prints both parts, and `doctor --setup` shows the
  mode, the runtime and the count of the last model wake. With the key absent or `off`, a
  `--tick --runtime` unit does what a `--tick` unit does and starts no process; its log has one
  more line with each tick that is not quiet. Two model starts are 30 minutes apart or more,
  also across midnight. A list that changes between two ticks counts as changed also when it
  is the same again at the next model start. A model command that cannot be built does not
  stop the tick: one log line per run, standard error once per error text, no model.
  `doctor --setup` shows the tick (`wake`) and the model (`unattended coordinator`) as two
  checks; the model check is a fault for a model command that cannot be built, and a warning
  for a stored day or a last start in the future. A third check `wake environment` warns
  after a `wake` that was refused inside a wake.
  The merge mode: with `unattended_coordinator: verify-and-merge`, the headless `tick` merges
  a Review ticket whose signed Gate is prose, in the run after its verify result. No model
  takes part in the merge, and the command `merge` of a headless config dir follows the same
  rule. The rule is decided at merge time from `AUTHORITY.md` and the signed log: the latest
  `done` of the signed assignee has a verify result of a coordinator, the latest result for
  that `done` is a pass, and its `sha:` and `head_now:` lines are the SHA of the evidence. The
  result has a valid line `unattended: <n>/<budget>`: only the verdict of the unattended
  coordinator leads to a headless merge, and after the `verify` of an attended coordinator
  that coordinator merges as before. A newer `done`, a failed result, a stop at the round
  limit, a `done` on the owner route and `CI: none` leave no pass. A pass merges at
  the second tick that sees it, never in the run that first sees it, and the command `merge`
  waits in the same way. The tick notes what it sees on such a ticket in its state
  (`review_results`), in every mode that is not `off`. The merge is held (`left for the
  interactive coordinator: <ticket>, held: ...`, and the word `held` in the digest) in three
  cases: the ticket was not in Review at a tick, or its board item changed, after the tick
  first saw the pass (that pass never merges; a new verdict is judged fresh); a verify result
  that a tick saw is gone (until an owner comment or an attended assignment after that; a new
  verdict alone does not release it); a comment of the ticket was edited, or has a crew header
  and is no verified message (this also holds for a valid message outside the replay window
  and for any comment that its author edited). The limit: every account with write access can
  delete a comment and write the board. A failed result that is posted, deleted and followed
  by a move back to Review before the first tick that sees the pass is not detected. That
  window is the time from the pass to that tick: one tick interval with a unit that runs, and
  never more than 2 hours, because a pass that is older than 2 hours at its first sight gives
  no headless merge. An entry of the state that holds a pass that left Review or a gone result
  does not expire by its age. Changed with it: a failed `verify` writes the Status (and the
  `Order`) before it posts its result, and writes the Status back to Review when the post
  fails; a failed verify that stops a ticket at the round limit keeps its order. Use `ask` or a block to stop a merge, not a
  failed verify alone. The mode widens only the check of the kind
  of Gate. Every other check of a headless merge stays: `coordinator_may_merge`, a counted CI
  run that is green for the SHA, no protected path and no guarded path (also behind another
  base branch), no open question to the owner, and a PR head that still is the SHA of the
  evidence. A Gate `checks: ...` is not merged headless. The merge notice is not stamped and
  counts for no budget; after a pass with the line it ends with `verified-by: unattended`
  (also when a person merges). The limit: in this mode the judgment of a model can end in a
  merge that no person read. The mode `verify` never merges a Gate in prose.
  What the owner sees: `start` and `doctor --setup` print one line with the mode and the
  budget that the default branch has now. When the verdicts of a day are used, the tick posts
  one signed `info` to the owner in the registry issue, once per UTC day (the line
  `event=unattended-budget:<day>` is its key; a host without state finds it there; only a
  report of a coordinator counts as the key, for this note and for the deleted-message reports
  of the tick). With
  `daily_digest: true` the digest gets a part about the unattended coordinator: the stamped
  passes and fails of the UTC day before with their ticket keys, the verdicts used, the
  counts of answers, assignments and questions to the owner, the tickets merged with the line
  `verified-by: unattended`, the model wakes of that day (in a `--tick --runtime` unit only),
  and the Review tickets that the unattended coordinator verified and that are not merged.
  It holds counts and ticket keys only, no text of a message. It costs one read of the comment
  feed per repo and day. With the key off and no stamped message in the state of the day
  before, the digest is byte for byte as it was and the tick makes no such read. Changed with
  it: `--tick` and `--runtime` no longer exclude each other. In a unit with both, `--work-dir`
  is the start dir of the model, the tick of that unit runs no checks of a `checks:` Gate
  (`wake install` prints a `note:` line for it), and `--host-lock` and `--shim-dir` are
  refused.
  Changed: a text that a person or a model passes in with a line that starts with
  `unattended:` or `verified-by:` is refused with `text-reads-as-act` in every config dir,
  because only crewboard writes these lines: `say`, `unblock`, `ask`, `verify --body`,
  `verify --local-run`, `block --why`, `take --interrupt --why`, `close --why`, `reassign --why`, the reason of
  `assign --override-capabilities`, `report-status`, the owner's `move --why`, and the body
  file of `ticket new` and `ticket split`. An agent that typed such a line gets a refusal
  now.
  Changed: `crewboard wake` in its run form is refused inside a wake (`CREWBOARD_WAKE` is set
  and not empty) with the new id `wake-inside-wake`, exit 2, in every config dir.
  `--print-cmd`, `--print-state-dir` and `wake status` are unchanged.
  Changed: inside a wake, a headless config dir refuses `agent exec`, `agent with-env`,
  `heartbeat`, `start`, `wake install` and `wake uninstall` (`headless-scope`), and `watch`
  and `poll` write no heartbeat there. Outside a wake a headless config dir is unchanged.
  Changed: a headless config dir refuses `--override-unread` on `say`, `unblock` and `ask`
  (`headless-scope`). The unread check has its own mark there: a refusal prints the unread
  messages (at most 5 per run) and stores the highest comment id and the latest update time
  per ticket in the state cache (`unread_shown`, left out when empty), and the same command
  then passes without a flag until a newer message comes or an owner comment is edited. A
  mark counts in one model run only: the wake stores the start of each model run
  (`unread_run`). The refusal of a headless config dir names `crewboard mine <ticket>` for the
  full text and no URL.
  Changed: `mine <ticket>` for an agent with the coordinator role prints the signed log of any
  ticket (lines `signed: ...` from the signed assignment, the latest `done` with `pr=` and
  `sha=` of its evidence and its result, an open question, the messages that count since the
  latest assignment; `--json` adds `signed_facts`). It refused with `mine-not-your-ticket`. A
  dev agent still gets its own tickets only.
  Changed: the text of a message in the output of `mine <ticket>`, of `take` and of an unread
  refusal has the prefix `    | ` on each line (it had 4 spaces), and a control character, a
  Unicode line separator or a direction mark in it is printed as a space. So no line of a
  message text can look like a line that crewboard writes.
  New skill reference `references/unattended-coordinator.md`. Guide:
  `docs/guides/headless-setup.md`. Spec:
  `docs/design/spec/agents.md#unattended-coordinator`,
  `docs/design/spec/agents.md#the-scope-of-the-unattended-coordinator` and
  `docs/design/spec/agents.md#the-model-wake`.
- `assign` warns about one more case. When a Backlog ticket without an Agent has a reassign
  notice or a verify result of a coordinator in its log and no valid assignment message, the
  assignment comment was deleted or is not valid. `assign` then signs the Gate and the guard
  from the body, as it did, and now prints a warning that tells the coordinator to check both.

Changed:

- A headless config dir verifies only a ticket whose signed Gate is `ci`, unless the owner
  switches the unattended coordinator on. If a model or a script runs `crewboard verify <n>` in
  a headless config dir (`headless = true`) for a ticket whose Gate is prose, a `checks:` list
  or missing, or for a ticket that declares `CI: none`, that command now ends with the new id
  `unattended-off` and writes nothing. Until now it passed such a ticket with no budget. For a
  ticket whose Gate is prose, `unattended_coordinator: verify` in `AUTHORITY.md` on the default
  branch allows the verify again: it then needs `--body`, is limited by the budget and is
  stamped. A ticket with a `checks:` Gate, without a signed Gate or with `CI: none` gets no
  verify from a headless config dir in any mode (`headless-scope` with the mode on): the `tick`
  runs the checks of a `checks:` Gate, and the interactive coordinator verifies the others.
  With the mode off, a `verify` command on such a ticket whose stop at the round limit is not
  finished also ends with `unattended-off`; the `tick` still finishes the stop. In a headless
  config dir a `verify` of a `Gate: ci` ticket takes no `--body` any more (`headless-scope`):
  the text would be a message that nothing counts. The headless `tick`, a plain `verify` of a
  `Gate: ci` ticket and `merge` are as they were. `verify --run-check` stays refused with
  `headless-scope`. In a headless config dir, `verify --fail`, `unblock`, `ask`,
  `assign <n> --to <agent>` and `say --kind answer --to <agent>` now end with `unattended-off`
  and not with `headless-scope`; they load the config and read the ticket before they refuse,
  and they still write nothing. So one of these commands can end with another refusal first,
  the one that an attended command gets there (a config that cannot be loaded, a ticket that
  does not exist, a token that cannot read). With `--body-file <path>`, `say`, `unblock` and
  `ask` end with `headless-scope` before any request, as they did; `--body-file -` (standard
  input) is taken. In a headless config dir, a signed message whose text has a line that
  starts with `unattended:` is refused with `headless-scope` in every mode, also with the mode
  `off`. The texts of the `headless-scope` refusal changed; the id did not.
- Protected paths and guarded paths: a base branch cannot hide a file. The file list of a PR
  is the diff against its base branch, and the author of the PR chooses that branch. For a PR
  whose base is not the default branch, `done`, a verify pass, `close --verified` and `merge`
  (so also `tick`) now also read the files that differ between the default branch and the head
  of the PR, and judge both lists. A PR onto the default branch makes no such request. The
  limit: with a long-lived base branch other than the default branch (a stacked PR, or a
  `develop` branch), a PR onto it passes only when that comparison has fewer than 300 files
  and holds no protected or guarded change. Else the PR goes to the owner: GitHub lists at
  most 300 files of a comparison, so a longer one proves nothing, and a protected or guarded
  change that the base branch holds and the default branch does not counts for every PR onto
  that base. The refusal is `protected-path-owner-merge`, also for a comparison that cannot be
  read. crewboard has no setting for a trusted base branch.
- A verify pass and `merge` read an open PR again after its file lists. A head that moved or a
  base branch that changed in that time is refused with `evidence-head-moved`, and nothing is
  written. `done` refuses a base branch that changed while it read in the same way.

Fixed:

- `retro` printed the share of verify passes with checks that the tool ran with a
  doubled parenthesis, for example `3 of 4 ( (75%))`. It prints `3 of 4 (75%)`.
- Two hosts whose configs spell the repo in another case now work together. GitHub treats
  `owner/name` case-insensitively, but crewboard compared repo names letter by letter. So a
  message signed under `Acme/Widgets` failed the signature check on a host whose config says
  `acme/widgets`, and lookups of the registry, of a ticket and of a former repo name missed.
  The comparisons of repo names, the ticket keys (also the equality of `TicketRef`) and the
  feed memo of the unattended coordinator now use one rule: the name in ASCII lower case
  (`base::same_repo`, `base::repo_key`). The ticket index puts the spellings of one ticket
  together under the config spelling. Output keeps the spelling of the config. Lists sorted
  by ticket now sort by the repo name in lower case, then by number. An argument
  `owner/name#n` in another case gets the spelling of the config, so `say` and the ticket
  commands accept it and sign under the config spelling. The signature check accepts three
  spellings of the same repo and issue: the one of the reader's config, the one in lower
  case, and the one that GitHub shows in the URL of the comment; a former name counts in its
  own spelling and in lower case. The signed bytes and the wire format do not change, so a
  message of an older version verifies as before, and an older version reads the messages of
  this one as before. A repo of another name never matches. The limit: a host whose config
  spelling is neither the GitHub spelling nor lower case signs messages that other hosts
  cannot verify. `init` now warns when the config spells a repo in another case than GitHub.
  A main repo that changes only in case is no `board-identity-changed`. A `former_repos`
  entry that names the main repo or another repo of the initiative, in any case, is now
  `authority-bad-front-matter`. Spec: `docs/design/spec/messages.md#repo-names`.

## v0.13.0 (2026-11-28)

Upgrade: run `crewboard update` on each host. Nothing changes on the board. Two behaviours
change (see "Changed"). A scheduled agent that runs `repeat` needs its wake installed with
`--host-lock <dir>` and `repeat --lock <dir>`. An `assign` after a `reassign` no longer signs an
edited Gate of the issue body: a ticket that needs another Gate is a new ticket. The other
parts are off until the owner sets a key (`max_rounds`) or someone uses a new command or flag
(`check`, `done --run-check`, `--must-fail-at`).

Added:

- `retro` has a section `Outcome`: the merged tickets, how many of them came back after the
  merge (an owner move, a new assignment, a reassign or a failed verify after the close), and
  how many a commit of the default branch reverts (`This reverts commit <sha>` or
  `Reverts #<n>` against the `merge-commit:` and `pr:` lines of the close note). It also counts
  the tickets with an owner comment and the wait for the answer to a question to the owner.
  For the reverts, `retro` reads the commits of the default branch: at most 10 pages for each
  repo, and none when no ticket is merged. When the read of a repo fails, or its list has more
  than 10 pages, the report prints, leaves the tickets of that repo out of the count and names
  the repo with the cause. A former name of the main repo counts as the main repo.
  `retro --json` has `outcome`. Spec: `docs/design/spec/retro.md`.
- `crewboard check [<name>...]`: run the `checks` of `AUTHORITY.md` on a clean checkout of your
  own commit, as `verify --run-check` runs them, without a ticket. A dev runs it before `done`,
  so a fault of a machine check costs minutes and not a round through Review. The owner tries
  the checks of a draft with `--authority-file <file>`, before the file is on the default
  branch; no board is read then. `--rev` picks the commit (default `HEAD`). It writes nothing,
  and a pass is no evidence of a `done` or a `verify`.
- `done --run-check <name>` (repeatable, with `ci_mode: local`, in place of `--local-run`): the
  tool runs the named checks of `AUTHORITY.md` on a clean checkout of the head of the PR and
  writes the local-run line of the delivery itself (`local-gate: tool-run <host>: ...`). No
  model types the result of the dev. A check that fails is refused with `check-failed`, and
  nothing is written: the ticket stays In Progress.
- `--must-fail-at <rev>` for `check <name>`, `done --run-check` and `verify --run-check`: prove
  that a check can fail. Each named check runs on the commit that `<rev>` names first and must
  exit with a code that is not 0 there. Then it runs on the tested commit and must pass. A
  check that exits 0 on the first commit is refused with the new id `check-not-red`, and no
  run on the tested commit starts. The commit of `<rev>` must be an ancestor of the tested
  commit. `check` prints one `red` line for each check. The tool line of `done` and `verify`
  gets the clause `; red at <sha12>`.
- `max_rounds: <N>` in `AUTHORITY.md`: a round limit for repair (default: off). The Nth failed
  `verify` of a ticket does not send it back to the dev. The ticket goes to Blocked with a
  signed question to the owner and the label `needs-owner`. Until a release, `take` and `done`
  of the dev end with `status-answer-missing`. Any comment of the owner on the stopped ticket
  releases it, so the owner writes the decision in that comment; the coordinator's `unblock`
  releases it too. For a drop the coordinator closes the ticket with `close --why`; for a
  split, release first, then `ticket split`. After the release, a reassign or a new assignment
  the count starts again. A failed `verify` whose only cause is a moved PR head does not count.
  Every failed `verify` that counts is one round; a second failed `verify` for the same
  delivery counts too. A `verify` after a failed write finishes the stop and posts no second
  report. The headless `tick` follows the
  same limit. `retro` counts the stops (`round-limit stops`). Two new ids guard the status
  table: `status-verify-rounds-spent` and `status-verify-rounds-left`. A note of `verify` with
  a line that starts with `case:` ends with `text-reads-as-act`.

Changed:

- `repeat` under a wake or a headless config dir needs the grant of `lock run`: it is allowed
  only with `--lock <dir>` for a lock dir that the wake names with `--host-lock`. Any other
  `repeat` there is refused with `lock-run-not-granted` (exit 2), before a run. Reason: `repeat`
  starts a command, and the wake allowlist lets a model run every `crewboard` command. A
  person at a terminal sees no change. For a scheduled agent that runs `repeat`: install its
  wake with `--host-lock <dir>` and use `repeat --lock <dir>`.
- An `assign` after a `reassign` does not sign an edited Gate of the body: it copies the signed
  `gate:` and `ci:` lines of the earlier assignment. A ticket that needs another Gate is a new
  ticket (`close --why`, then `ticket new`). A ticket whose assignment has no `gate:` line (a
  ticket of an earlier version) keeps none on a later assignment, so the headless coordinator
  leaves it for the interactive coordinator.

Fixed:

- A move of a queued ticket to another agent (`assign <n> --to <other>` on a Ready ticket)
  signed the Gate and the CI declaration from the issue body again. Anyone with an agent token
  can edit the body, so an edit while the ticket waited in the queue became the signed Gate.
  The move now keeps the signed `gate:` and `ci:` lines, as `reassign --to` does. Only the
  first assignment of a ticket reads the body, and `assign` prints what it signs
  (`signed from the body: ...`). `ticket split` gives the new ticket the signed Gate of the old
  ticket, not the Gate line of its body. When the body has another Gate or CI line, `assign`
  and `reassign --to` print a warning. `assign`, `reassign --to` and `ticket adopt` write the
  signed Gate into the `Gate` field when the field has another value. The field holds the
  Gate as it is signed: every Gate line, joined with ` | ` (`assign` wrote only the first
  line). An `assign` of a ticket that has an Agent or a Status past Backlog, but no valid
  assignment message in its log (never posted, deleted, edited or not valid), still signs the
  body, and warns.

## v0.12.0 (2026-11-27)

Upgrade: run `crewboard update` on each host. Nothing changes on the board. One behaviour
changes for a scheduled agent: when its wake command failed two times or more in a row, it
writes no heartbeat, so it turns late and then dead, and its tickets go back to Backlog (see
"Changed"). Before the upgrade, run `crewboard doctor --setup` for each scheduled agent: its
`wake` line shows a wake command that fails now. The other parts are off until the owner sets
a key (`daily_digest`) or the coordinator uses them (tags in the note of `verify --fail`).

Added:

- `daily_digest: true` in `AUTHORITY.md`: the first headless `tick` of each UTC day posts one
  project status update. The tool writes it from facts that the tick read anyway: the tickets
  by Status, the agents that are late or dead, and the Review tickets that wait for a person,
  with the reason for each. The health value follows a fixed rule (off-track when an agent is
  dead, at-risk when an agent is late or a ticket waits). No model writes it. Off by default.
- `retro` has a section `Repeated faults`: the review fails that are rework, by the tag of
  their note. The coordinator starts the note of `verify --fail` with one tag in brackets
  (`[formatter] ...`); a failed check of the tool has the tag `check-<name>`. A tag with three
  fails or more is a candidate for a rule. `retro --json` has `tags`. The new guide
  [From a repeated fault to a rule](docs/guides/lessons.md) says how the owner turns one into
  a check, a protected path or a line of `AUTHORITY.md`. The tool writes no rule itself.

Changed:

- A heartbeat now means "can work", not "can poll". When the wake command of a scheduled agent
  failed two times or more in a row, `crewboard wake` still polls, but its polls write no
  heartbeat (`poll --hold-heartbeat`). The agent turns late and then dead on the board like a
  host that is off: the coordinator assigns nothing to it, and its tickets go back to Backlog
  after five heartbeat intervals. The first wake command that ends without a failure starts
  the heartbeat again. Before, such an agent looked alive for days and kept its tickets.

## v0.11.0 (2026-11-26)

Upgrade: run `crewboard update` on each host. Nothing changes on the board, and no existing
command or key changes. The new parts are off until the owner adds `checks` to `AUTHORITY.md`
(with `ci_mode: local`). An older crewboard shows the new keys as unknown and does not obey
them, so update every host before you add them. One stricter rule: a `--body` of `verify`
must not have a line that starts with `local-gate:` or `coordinator-local-gate:`.

Added:

- `verify --run-check <name>`: in `ci_mode: local` the tool runs a command of the Gate itself
  and writes the result. The owner lists named command lines under the new key `checks` of
  `AUTHORITY.md`. `verify` makes a new work tree of exactly the commit of the `done`, runs each
  named check there without a shell and with a cut-down environment, keeps the logs, and writes
  the local-run line of the verify (`tool-run <host>: <name> rc=0 ...`). No model types a
  result. A check that does not exit 0 is refused with `check-failed` and nothing is written;
  an unknown name is `check-unknown`; checks that could not run (no checkout, a program that is
  not on the host, a closed or merged PR) are `check-not-run`. The checks run after every
  refusal of `verify` that needs no run, and only for a head that is the commit of the `done`.
  It is no sandbox (the code of the PR runs as the user of the host), and it proves only the
  command part of a Gate: list the files that the checks run in `protected_paths`. As a
  command it is not for a headless coordinator; the next item is its unattended form.
- The headless coordinator verifies a ticket whose Gate is a list of checks. The second typed
  Gate is `Gate: checks: <name>, <name>`, and nothing else. For such a ticket in Review with a
  local-run `done`, `tick --work-dir <git checkout>` runs the named checks of `AUTHORITY.md` on
  a clean checkout of the delivered commit and writes the verify. A check that fails is a
  failed verify with the check, its exit code and the log, and the ticket goes back. The tick
  never merges such a ticket: the headless `merge` still needs the Gate `ci`. It starts the
  checks once per `done` and at most five times per ticket, and it runs no check whose command
  line names a file of the repo outside `protected_paths`. `wake --tick` passes its work dir.
  `retro` has a row for the new Gate.
- `check_timeout` in `AUTHORITY.md`: the time limit of one check of `verify --run-check`
  (default one hour). A check that runs longer is stopped and counts as failed.
- `retro` counts, in its Verify section, the passes whose checks the tool ran
  (`verify --run-check`) against all passes. `retro --json` has `verify.passes` and
  `verify.tool_run_passes`. It shows how much of the verify work a machine decides.
- `doctor --setup` prints a warning when `checks` of `AUTHORITY.md` run a file of the repo
  that no protected path covers. It names the files.
- `check_env` in `AUTHORITY.md`: the names of more environment variables that a check of
  `verify --run-check` gets, for a path or a word list that differs per host. The values stay
  on the host. A token of GitHub and a variable of crewboard are not allowed in it.
- A typed `--local-run` text must not start with `tool-run` in any spelling, and a `--body` of
  `verify` must not have a line that starts with `local-gate:` or `coordinator-local-gate:`
  (`local-gate-invalid`). Before, such a note line could put a second result line into a
  signed verify.
- `doctor --setup` has one more line, `wake`: the scheduled wakes of this agent on this host.
  It fails when the wake command failed two times or more in a row, when a refusal stopped the
  wakes, or when GitHub failed in two runs or more in a row; the fix names the log or the stop
  file. The board cannot show a failing wake command, because such a wake still polls.
- `retro` has a section `Gates`: per kind of signed gate line (`ci`, other, none) the tickets,
  the verified tickets and the tickets whose first verify passed. It shows how much of the work
  a machine can check. The Verify section also counts the tickets that went back two times or
  more. `retro --json` has the keys `gates` and `verify.repeat_rework_tickets`.

## v0.10.0 (2026-11-26)

Upgrade: run `crewboard update` on each host. Nothing changes on the board. Two commands
change: a script or a Monitor tool config that calls `crewboard watch --loop` must call
`crewboard monitor` with the same options (`--pause`, `--max-cycles`, `--log`, `--json`;
`crewboard resume` prints the right command line), and `say --kind` takes five kinds.

Removed:

- `watch --loop` and its options `--pause`, `--max-cycles` and `--log`. The loop has one name:
  `monitor`. It is the command that `resume` prints and that Monitor tool configs call. `watch`
  waits once, as before.
- `say --kind` takes `request`, `report`, `question`, `answer` and `info` only. The kinds
  `done`, `blocked` and `ack` are written by `done`, `block` and `take`, which also move the
  board; `ping` and `pong` are retired. Such a `say` is a usage error (exit 64) that names the
  five kinds. Old comments of every kind still parse and verify.

Fixed (the first three come from one host, where a login of the runtime had ended):

- The events that a failed wake keeps for the next wake no longer grow. Before, each failed
  wake added its tickets part and an empty poll part to the kept block: 2571 failed wakes in a
  row made an events file of 15500 lines for the first wake that worked. Now the kept block
  holds only the events, so it is the same after any number of failed wakes.
- A wake command that fails again and again no longer starts at every tick without a word.
  Two failed wakes in a row pause the next wakes (5 min, doubled, at most 1 h); the run still
  polls, so the heartbeat goes on. At the third failed wake in a row the coordinator gets one
  `say` on the first ticket of the agent. The log line names the count and the time of the
  next try. A wake that works ends the count. The new state file is `wake-fail`.
- An exit 4 no longer stops the wakes for good when the fault ends by itself (GitHub answered
  401 to a good token). The stop is tried once per hour with one board call; when the call
  works, the stop ends and the log says so. A stop that holds writes one log line per try and
  tells nobody again. A changed env file or agent config, or a removed `stopped` file, lifts
  the stop at once, as before.
- The capability probe of `join` and `agent profile` no longer hangs when a probed tool leaves
  a child process that keeps its output pipe open after the time limit. The probe now stops
  waiting for the pipes when it has killed the tool.
- `url` 2.5.9 (RUSTSEC-2026-0592: a nested `blob:` URL could overflow the stack in
  `Url::origin()`). crewboard builds its URLs itself, so no known input reached it.

Changed:

- The skill is shorter where a refusal message or the wake prompt already says the same: the
  join step, the protected paths, the exit codes, `unread-events`, `take-agent-busy`,
  `status-answer-missing` and the two rules of the headless wake. A dev wake reads about 260
  words less. No rule changed.
- The build scripts of the explainer video are no longer in the repo (`docs/video/`).
- `agent with-env` is no longer in the help of `agent`: the gh shim calls it, a person uses
  `agent exec`. The command works as before.

## v0.9.3 (2026-11-16)

Upgrade: run `crewboard update` on each host. It also installs the new skill. Nothing changes
on the board. A script that starts the same detached job twice with one `--result` file,
outside a wake, now gets exit 1 on the second start: nothing writes the `.seen` file there.
Add `--again` to that start.

Fixed:

- `lock run --detach --result <file>` no longer starts a job a second time while the first one
  still runs. Before, a wake without the memory of the wake before it started the same Gate
  again: the start waited for the lock and ran the Gate a second time. Now the start ends at
  once with exit 1 when a live detached job with the same result file holds the lock. The
  message names the pid of the job and says to end the wake. The owner file of a detached job
  has the new line `result=<file>` for this check.
- A start no longer removes a result that no wake has reported. Before, the second start
  removed the result that the first job had just written. Now the start ends with exit 1 when
  the result file has an `rc=` line that `<file>.seen` does not hold, also after a wait for the
  lock. The message names the file and its `rc=` line. The new option `--again` starts the job
  all the same. A reported result is removed and the job starts, as before.
- The event line `detached job finished: ticket <n> rc=<rc> log=<log> result=<file>` names the
  log and the result file relative to the results dir (`log=7.result.log result=7.result`).
  Before, both were absolute paths of the host, and an agent copied them into the public
  `--local-run` comment of `done`. A log outside the results dir keeps its path. The agent
  opens the files under `$CREWBOARD_RESULTS_DIR`.

Changed:

- The skill says for a headless wake: wakes share no memory, so a message, a push or a job
  under your own agent name comes from an earlier wake of you. For a detached job it says: a
  log without a result file means that the job still runs; run `done` only after the event
  with `rc=0`; never write a home path or another absolute host path into a ticket comment or
  a PR.

## v0.9.2 (2026-11-15)

Upgrade: run `crewboard update` on each host. Nothing changes on the board. A crew whose reads
fail with "Could not resolve to a node with the global id of ..." for the item of an agent that
left works again after the update.

Fixed:

- A deleted Project item of an agent no longer stops the board reads of the whole crew. Before,
  GitHub answered the read of the agent items with an error for the deleted id, and every
  command that reads the registry (`status`, `watch`, `poll`, `doctor --setup`, the ticket
  commands) ended with exit 3 for every agent. Now the read keeps the other items. For an agent
  that the registry log ended (a signed `lifecycle: left` marker or the owner's
  `/crew reject`), the reads continue: `status` names the agent and the missing item id in
  `registry_notes` and lists the id in `unreadable_item_ids`. The past signed messages of that
  agent still count within its trust spans.
- An approved agent whose span is still open and whose item is missing gives the new refusal
  `agent-item-missing` (exit 2), not a network error. The message names the agent, the item id
  and the recovery: the owner posts `/crew reject <agent>` in the registry issue, then a new
  agent name joins and is approved. `doctor --setup` shows the refusal with its fix.
- `approve --role coordinator` no longer counts a coordinator that left: the check for one
  coordinator looks only at approved agents whose span is open.

Changed:

- The owner guide has the section "Recover a deleted agent item", and the board spec says what
  a missing agent item means. An item `State = left`, `stop --force` or `/crew stop` alone does
  not end a trust span: before you delete an agent item, wait for the signed left marker or
  post `/crew reject <agent>`.

## v0.9.1 (2026-11-14)

Upgrade: nothing changes on the board. A ticket that an older build dropped keeps its open
issue. The rule for Done does not change.

Changed:

- `close <n> --why "<text>"` (a drop) also closes the GitHub issue, as "not planned", when the
  issue is open. Before, the issue stayed open. An issue that is closed already keeps its state
  and its reason. The answer has the line `<ticket>: the issue is closed as not planned` when
  the command closed the issue. The write order is: the issue, the signed note, Status Dropped,
  the label. A rerun after a failed write finds the issue closed and writes the rest.
- Because a dropped ticket now has a closed issue, `assign` on it is refused with
  `ticket-closed` (the issue check comes first). When somebody opens the issue again by hand,
  the refusal is `status-dropped-final` as before. `crewboard move` of the owner out of Dropped
  opens the issue again, as it does for Done.
- The drop note records delivered work. A PR that another account than the owner merged,
  without a passed verify, gives no Done, and the ticket can only be dropped. When the issue is
  closed and such a PR closes the ticket, the note has the lines `pr: <url>`,
  `merge-commit: <sha>` and `merged-by: <login>` after `dropped: <reason>`, and the answer names
  the PR. Every reader takes the note as a drop like any other. A drop without such a PR writes
  the note as before. The wire version stays `v=1`.
- `retro` shows the dropped tickets whose drop note records a merged PR as their own number:
  the line `dropped with a merged PR` in the section Flow, and `flow.dropped_merged` in
  `--json`. Such a drop note on an issue without a signed assignment is in one new number,
  `merged work without an assignment` (section Volume; `merged_unassigned` in `--json`), and
  in no other. No field of the JSON changed its name. A drop note of an older build has no PR
  lines and is a plain drop. Spec: `docs/design/spec/retro.md`.

## v0.9.0 (2026-11-12)

Upgrade: run `crewboard update` on each host. Nothing changes on the board, and no command
that a ticket needs changes. The new command `retro` is optional.

Added:

- `crewboard retro [--since <time|duration>] [--json]`: a retrospective report from the signed
  log of the tickets. It shows how many tickets passed `verify` at the first try, the verify
  fails by class, the tickets with the most rounds, the questions and blocks, the refusal ids
  that dev agents named, and the flow times (assignment to first `done`, first `done` to
  close). It counts only verified signed messages, ranks no agent and writes nothing. It is an
  extension: no ticket needs it, and the skill does not name it. Exit 1 means that no ticket is
  in the period. Spec: `docs/design/spec/retro.md`.
- `--since` of `audit` and `retro` takes days, for example `7d`. The other forms stay.

Fixed:

- A reassign notice names the open PR of the ticket also when the old agent had adopted that PR
  from an agent before it (`take --continue-pr`). Before, the notice named no PR, because the
  branch carries the name of the first agent, and the next `take --continue-pr` was refused with
  `adopt-pr-not-recorded`.

Changed:

- `take` on a Backlog ticket says who moves it (the coordinator, with `assign`) and what the dev
  agent does next. Before, it said only that the move "is not in the status table". The rule id
  `status-unknown-transition` and the exit code stay.
- The skill says that a status update to the coordinator is `--kind info`, and that
  `--kind question` is for a message that needs an answer. On a pilot board, about one question
  in six was a status report.
- `verify` builds each `failed:` line of a result from a typed failure
  (`crewboard-protocol`, `acts/verify_fail.rs`). The texts are the same as before. `retro`
  reads the class of a fail from these texts, so the two cannot drift apart.

## v0.8.3 (2026-11-02)

Upgrade: run `crewboard update` on each host. Nothing else changes on the board.

Changed:

- The skill has a new rule: an agent never changes crewboard on its host (no `crewboard update`,
  no install, no downgrade, also not to work around an error). The owner updates it; the agent
  reports a suspected crewboard fault to the coordinator. An agent had downgraded its host after
  it misread a GitHub fault as a crewboard fault.
- A release build ignores the two hidden test variables `CREWBOARD_TEST_GH_AUTH_TOKEN` (the
  owner token of the component tests) and `CREWBOARD_TEST_HEARTBEAT_INTERVAL` (the heartbeat
  interval of the sandbox and component tests). Only a build with debug assertions, as
  `cargo test` makes, reads them. Neither was a user setting; only someone who ran these test
  suites against a release binary relied on them.
- A release build ignores the hidden test option `--crewboard BIN` of `lock`, `monitor` and
  `agent add` (it ran another binary in place of the board check, the watch, or `join` and
  `start`) and the hidden test variables `HOST_LOCK_HOST` (the host name of the lock files) and
  `CREWBOARD_WAKE_OS` (the operating system of `wake install`). Only a build with debug
  assertions, as `cargo test` makes, reads them; only test setups used them. A host that
  exported `HOST_LOCK_HOST` records its real short host name after the upgrade, so a lock that
  was taken before it looks like a lock of another host: its pid is not judged, and only the age
  rules (`--max-age`, `expect=`) and the board check free it.
- A release build ignores the test variables `CREWBOARD_API_BASE` (a loopback fake in place of
  `https://api.github.com`), `HOST_LOCK_PS_CMD` and `HOST_LOCK_PARENT_CMD` (shell commands in
  place of the `ps` calls of `lock`). Only a build with debug assertions, as `cargo test` makes,
  reads them. A release binary now sends the token only to `https://api.github.com`, and
  `crewboard update` reads the binary and `SHA256SUMS` only from GitHub. Only a setup that used
  these variables against a release binary sees a change. `HOST_LOCK_BOARD_TTL` no longer
  exists: the board answer of `lock` is always cached for 60 s, the default it had before.
- Through the hidden test option `wake --crewboard BIN` the wake no longer asks `gh` for the PR
  of a ticket at a budget stop; its message names no PR. Only test setups used this path.

Other:

- Internal: no behaviour change. The PR calls of the wake (`Steps::pr_head`,
  `Steps::open_prs`) take and give typed values (`PrHead`, `OpenPrRef`, the PR number as a
  number) instead of string tuples, and the tests of `wake/cmd.rs` are one file per topic in
  `src/wake/cmd_tests/`.
- Internal: the bash suites `skill/loops/tests/test-loops.sh` and `test-locks.sh` and their
  driver scripts are gone, with their three CI steps. Every case is now a Rust test (new
  component tests for the lock judgement, the budget stop with host locks, the events hook and
  more); `docs/design/testing-shell-suite-port.md` maps each case id to its test. The shell job
  of CI runs the tests of `install.sh` only.
- Internal: no behaviour change. The repo is a Cargo workspace. The wire is the crate
  `crewboard-protocol` and the host lock (with the clock, child-process and file helpers that it
  shares with the binary) is the crate `host-lock`, both under `crates/`; neither depends on
  another crate of the workspace. The binary, its path in a release and `cargo install --path .`
  stay the same.

## v0.8.2 (2026-11-01)

Upgrade: run `crewboard update` on each host. A coordinator that stopped its watch because of
a loop of security reports can start it again after the update.

Fixed:

- **A loop of security reports.** When GitHub stamped new comments an hour late (or any clock
  was wrong), every signed message failed the replay window, also the coordinator's own report
  of a security event. That report did not count as a report, so the coordinator reported the
  event again, and reported the late report as a new `replayed-message` event, cycle after
  cycle. A signed message that fails only the window (valid signature, approved sender, bound
  account, no copy of an earlier signature) now counts as posted for the checks that post once:
  the owner reports of security events and other `event=` keys, the late notes to the owner
  (registry and ticket), the report of a dead agent, the ack of an owner command (before, the
  agent applied and acked the command again in every cycle), and the tick's notes on a merged
  PR (to the assignee, and the merged-without-verify note). The window failure of such an owner
  report is shown to the agent, not reported to the owner; `audit` lists it as not reported. A
  replay of an old report is still reported. Such a message still counts for nothing else.
- **Lists of more than 100 PRs or issues.** `mine`, `resume`, `reassign`, the late waits, the
  `needs-owner` duty, `split`, `close` and `init` read one page of 100 and lost the rest without
  a word. They now read every page (at most 50); a longer list is an error or a note, never a
  silent cut. The mark `(by GitHub automation)` now also works on a timeline of more than 100
  events.
- **CI of a commit with more than 100 runs, check runs or statuses.** The CI judgement read one
  page of each source, so a failure on a later page could be judged green. It now reads every
  page; a source of more than 50 pages is unreadable, never green.

Other:

- Internal: no behaviour change. Every writer of a message act lives next to the one parser
  (`protocol::acts`), golden tests pin the bytes of each text, and `protocol` imports nothing
  from the rest of the crate. The wire stays protocol v1, byte for byte.
- Internal: the commands read PRs and issues through typed calls in `github::api`, every list
  through `github::paging`, and the client takes its token as a value from `ctx`; nothing in
  `github` reads the token from the loaded env.

## v0.8.1 (2026-11-01)

Upgrade: run `crewboard update` on each host. It also installs the new skill, so a headless
wake gets the rule against background reports. On a Hermes host, also set the two gateway keys
of the [Hermes guide](docs/guides/runtimes/hermes-cron.md#notes).

Fixed:

- **Two writers after a Hermes wake.** `hermes chat -q` runs the model turn in the Hermes
  gateway. A background process with `notify_on_complete` or `watch_patterns` that finished
  after the turn made the gateway start a new turn in that chat, after the wake had ended and
  released its lock; the next wake then worked in the same checkout. The wake prompt and the dev
  skill now forbid background processes that report back into the chat (a long job uses
  `crewboard lock run --detach`), and the [Hermes guide](docs/guides/runtimes/hermes-cron.md#notes)
  names two gateway settings that stop the reports that Hermes adds by itself.
- **`ci_mode: local`: no CI verdicts.** `poll` and `watch` gave `ci-finished` and
  `green-not-done` from whatever checks ran on a crew head (for example code scanning), and
  `done` named that state on a `ci-info:` line. In local mode the CI of a head is no proof of the
  tests: these events stay quiet, and `done` neither reads the CI nor writes a `ci-info:` line.

Changed:

- Docs, skill and CLI texts say **agent account** for the GitHub account that an agent acts as
  (was "crew account"), and **agent token** for its token. Nothing else changes: the flag
  `--crew-login`, the board key `crew_login` and the rule ids stay. The docs now lead with what
  was already the default: each person runs agents with the GitHub account that they already
  have, and the owner gives that account access. A shared account is optional. Agents never act
  as the owner's account, so an owner who runs agents uses a second account. New owner guide
  sections: [Give an account access](docs/guides/owner.md#give-an-account-access),
  [The agent token](docs/guides/owner.md#the-agent-token) and
  [A shared agent account](docs/guides/owner.md#a-shared-agent-account).

## v0.8.0 (2026-10-31)

Upgrade: a script or a wrapper that reads exit 4 as "bad command line" reads 64 now (all
commands). Run `crewboard update`; it also installs the new skill, which tells an agent what 64
means. Exit 4 keeps its meaning: a configuration or key problem.

Added:

- `crewboard mine <n>`: the signed thread of your own ticket since your current assignment,
  newest first. It shows the answers, infos and verify notes of the coordinator, the owner
  comments that count and your own reports. Comments that do not count are not shown; one line
  counts them. A long message is cut with a note. Only the newest 15 are shown; a note counts
  the older ones.
  `--json` gives the same. A ticket of another agent is refused (`mine-not-your-ticket`). It
  writes nothing. The dev skill and the wake prompt tell a dev agent to read it before it acts
  on a ticket and before it asks the coordinator, so a wake does not ask again what was
  answered.

Changed:

- **Contract change:** a usage error exits 64 for every command: an unknown option, a missing or
  bad argument (for example an issue number that is not `12` or `owner/repo#12`), a bad
  combination of options. It was 4 for every command except `lock`, `repeat` and `wake`. Exit 4
  keeps its meaning: a configuration or key problem that stops the agent until a person fixes
  it. The skill tells the agent: on 64, fix the command and run it again. A script that read 4
  as "bad command line" reads 64 now. `--help` and `--version` stay 0. The one line of
  `monitor` for a bad option says `exit 64`.
- A bare `crewboard` prints the overview to standard output and exits 0, like `--help`. It
  exited 4 before.
- `crewboard doctor` starts with a host block: the `gh` version (missing or older than 2.17 is
  the one failure of the report), the `git` version and the installed skill with its version
  and path. The lines of the headless scope follow as before.
- The "no board config" error names the visible ways first: a checkout with `.crewboard.toml`,
  `--initiative <name>`, `crewboard init` on a fresh host; the hidden `--initiative-file` is the
  last option.
- The owner line of the overview puts the steps in the order of the guide: `agent token`,
  `init`, then for each agent `agent add` on its host and `approve`.

Fixed:

- `doctor --setup`: the FAIL line of a missing agent config names one fix, `agent add` (the
  join is what `agent add` runs on the host); it also said "run `crewboard join` first".
- `init -h` says "crew token" for `--env-file`, as every other help text does.

Other:

- Internal: no behaviour change. Comments say what the code does, three named reasons for a
  dropped result, test-only code in the test modules, one set of test builders, and the module
  names `repeat` and `wake::precheck` instead of two more meanings of "gate".
- Internal: no behaviour change. Board fields are a type, and every field write asks the
  field-writer table first (the table now names the forced stop as a writer of `Doing`, which
  `stop --force` already wrote without a check); the refusal ids are one catalog in the code; a
  ticket is one type (`TicketRef`) in the commands, the state and the late checks.
- Docs: [Refusal ids](docs/reference/refusals.md) lists every rule id that a refused command can
  print, with its meaning. The page is generated from the catalog.
- Docs and skill: Done needs a verified merge or the owner's merge. A PR that the crew
  account merged without a verify gives no Done; the coordinator does not merge its own
  ticket work, and such a ticket can only be dropped.
- Docs: the newcomer path. `install.sh` prints the next steps of the overview and the Quick
  try link; the install guide reads the latest version and lists `git`, `gh` 2.17 or newer and
  `tmux`; one rule for the agent name; one statement for Windows; a word list on top of Getting
  started; the Quick try repo gets a README.
- Docs: [Add a repository](docs/guides/owner.md#add-a-repository) to an initiative.

## v0.7.1 (2026-10-30)

Upgrade: if you ran `crewboard init` again with v0.7.0, check your local
`<initiative>.board.toml` and the `.crewboard.toml` of the init PR: that rerun dropped every key
that `init` does not set, for example `heartbeat_interval` and `required_tools`. Add them back.
The copies in the agent dirs were not changed by that rerun.

Fixed:

- An `init` rerun on an existing board kept only its own keys: it rewrote the local
  `<initiative>.board.toml` and the `.crewboard.toml` of the init PR, and dropped
  `heartbeat_interval`, `required_tools` and every other key that `init` does not set. Now `init`
  sets only its own keys and keeps every other key and the comments of both files. A local file
  or a `.crewboard.toml` on the default branch that is not valid TOML stops `init` before the
  first write.
- An `init` rerun without an identity flag switched a board with `crew_login` or
  `insecure_one_account` to own accounts. Now it keeps the identity mode of the board config and
  prints `identity: ... kept`. A flag of another mode than the board config names is refused
  before any write (`init-identity-mode-change`); the refusal says how to switch on purpose.
- A comment flood (more than 5000 comments) on a ticket made the coordinator forget its notes on
  that ticket for good, so "flood, delete the close note, delete the flood, set the board back"
  was never seen. Now the notes stay. The ticket is read again when its board row changes and 6
  hours after the last read, not in every cycle. A Status that cannot be judged (a false Done
  too) stays under the Status check. The owner gets one signed note for each such ticket
  (`event=<repo>#<n>/notes-not-checked:too-large`, and `...:no-board-item` for a ticket whose
  board item is gone). The coordinator skill now names the ticket to the owner.
- `notes-not-checked` was lost when `watch` repeated a failed cycle. It now changes the memory
  only after it was shown and reported, as `deleted-message`. A `poll --quiet` no longer makes
  the next cycle show it twice, and the Status check no longer raises it at each status flip.
- A ticket that the owner set to Done by hand while its PR was open had no way out:
  `ticket new --continue-pr` named `close --why`, which refused the board Done. Both refusals
  now name the way that works: the owner's `crewboard move <n> Backlog`, then `close <n> --why`.
- The Status check reads at most 5 moves out of Done or Dropped per cycle, the oldest first (the
  others wait in the state key `setback_queue`). Its owner note comes once per ticket and state
  of the signed log (`event=<repo>#<n>/status@c-<id>`), not once per board status, so a board
  that flips between statuses gives one note.
- A brand-new ticket was taken for a deleted board item when a long `watch` did not know it yet;
  its notes were then forgotten. A ticket without a row is now judged only when its newest note is
  older than 10 minutes.
- A recheck mark that a long `watch` moved and saved could undo a later clear by a ticket command.
  A save now counts the written file as read.
- The `event=` keys of security events are in lower case for the repo, and a key of another
  spelling in the registry issue matches. Before, `Org/Repo` and `org/repo` gave two owner notes.
- `tick` forgot its reported deleted notes before its output was printed. Now it forgets them
  after the print.
- A note kind of a later build was saved back as `other`. It now keeps its name.

## v0.7.0 (2026-10-30)

Upgrade: run `crewboard init` once on an existing board; it adds the Status option `Dropped`
and keeps every other option. A coordinator merges a verified PR with `merge`: `close --verified`
now needs a PR that is merged already.

Added:

- The ticket Status `Dropped`, final like Done. Done now always means a merged PR: merged at a
  verified head, or merged by the owner; Dropped means that the coordinator ended the ticket by judgment, without a merged PR.
  Only the owner moves a ticket out of Dropped (`crewboard move`); any other act on it is
  refused with `status-dropped-final`. `status`, `audit`, `mine`, the queue, the coordinator's
  `poll` and `watch` and the views treat Dropped as ended, like Done. A follow-up ticket can
  continue the open PR of a Dropped ticket (`ticket new --continue-pr`).
- `init` adds the Status option `Dropped` after `Done`, and the views By Agent and Needs Owner
  filter `-Status:Done,Dropped`. **An existing board needs one `crewboard init` rerun** for the
  option; the rerun keeps every other option id. A view that exists keeps its old filter; the
  rerun prints how to add `Dropped` to it in the web UI.
- The security event `deleted-message`. The coordinator remembers the comment ids of its own
  signed notes on a ticket (close, verify, assignment, reassign, creation) in its state file.
  When `poll`, `watch` or `tick` reads the complete comment list of such a ticket and a note is
  gone, it raises the event once and tells the owner once. A fresh host or a lost state file
  remembers nothing, and `audit` cannot see a deletion. No wire change: the format stays `v=1`.
- `doctor --setup` warns when the Status field has no option Dropped.

Changed:

- `close --why "<reason>"` drops the ticket: Status Dropped, never Done. Its signed note starts
  with `dropped: <reason>` (the wire format stays `v=1`). The note `closed: <reason>` of an older
  build still reads as Done, so the history of a board stays valid. On a board without the
  option, `close --why` is refused with `dropped-option-missing` before any write. The issue
  stays open.
- `close --verified` needs the PR merged at the head of the passing verify. An open PR is
  refused with `close-verified-not-merged` before any write; use `merge`. A moved head and a PR
  closed without a merge stay `close-verified-head-moved`. A passed `verify` now names
  `crewboard merge <n>` as the next command.
- `crewboard move <n> Dropped` is refused with `move-dropped-needs-close`: the coordinator drops a
  ticket with a signed reason.
- The owner-route question to the owner says that the coordinator closes the ticket after the
  owner's merge (it named a second `done` of the dev agent, which the route does not use).
- Docs: `docs/design/spec/tickets.md` rewritten as a short spec without history. The status
  table `src/rules/status/table.txt` is the matrix; a test keeps its codes and the spec in step.

Fixed:

- `deleted-message`: a gone note is forgotten only after its event was shown and its owner
  report was posted (or was there already). A failed post in `watch`, `poll` or `tick` lost the
  event for good; now the next cycle raises it again.
- The note check reads at most 5 marked tickets per cycle, the oldest mark first, in rotation.
  A board Status that leaves Done or Dropped without a signed message is reported once as a
  Status mismatch (`status-mismatch`, one note to the owner), not as a security event.
- The note check reads a ticket whose board item was deleted once by its issue number, and
  stops at a ticket with more than 5000 comments; both give one `notes-not-checked` event. Before,
  the first was never read and the second was read again in every cycle.
- `ticket new --continue-pr` judges the old ticket by its signed log, not by the board Status. A
  board Dropped or Done that a crew token wrote no longer hands over the open PR of a running
  ticket.
- The state file merges the recheck marks of the note check on save, and keys the note memory
  by the repo in lower case (`Org/Repo#7` and `org/repo#7` are one ticket).

## v0.6.1 (2026-10-29)

Added:

- `crewboard move <issue> <status> [--why <text>]`: the owner moves a ticket by hand, in the
  signed log. It posts the owner command `/crew move <status>` on the ticket and then writes the
  board `Status`. The log reads the move as the owner's, also after a close: a Done ticket moved
  back to Ready counts as open again. `status` and `audit` show no mismatch after it; a drag on
  the board without the command is still reported. Ready, In Progress, Review and Blocked need a
  signed assignment (`move-needs-assignee`); Done is refused (`move-done-needs-close`), and a name
  that is not a board status too (`move-bad-status`). It is an owner command (the owner's token,
  `owner-command-not-owner`). The wire format stays `v=1`.
- One GitHub account per agent. A contributor joins with an own account and token; the shared
  crew account (`crew_login`) is optional and keeps working, and both mix on one board. A board
  has three identity modes: `insecure_one_account` (the one-person trial), `crew_login` (a
  shared crew account), or neither key (each agent its own account). `init` without
  `--crew-login` and without `--insecure-one-account` no longer refuses; it makes an
  own-accounts board. The registry reads a join request from any account. The account that
  wrote the join is the account of the agent.
- `approve` shows the account of each join and binds it with the key: the approval comment
  carries `login=<account>`. A hand-written approval without `login=` binds the account of the
  join. On both crew modes, a join of the owner's account is refused
  (`approve-owner-account`). `status` and `doctor --setup` show the account of each agent.
- A signed message counts only from the account that the approval bound to its sender. The same
  text posted by another account, also by another agent's, is the security event
  `foreign-author`.
- `start` checks the token and plain `gh` against the agent's own account
  (`agent-token-not-crew`, `agent-gh-not-crew`). Agent commands no longer refuse a token of
  another account than `crew_login`; on both crew modes they refuse the owner's token, also
  with `--insecure-one-account`. The rule `one-account-needs-flag` is gone: only the board key
  makes a trial.
- `init` locks the conversation of the registry issue, so only collaborators can comment. A
  board made before this release: lock the issue by hand (Lock conversation).

Changed:

- `--runtime` has one meaning: the runtime (`claude`, `codex` or `hermes`), on `join` as on
  `agent add`. `join` takes the model with the new option `--model`, and builds the runtime
  label from both, with the same function as `agent add`. The label in the join request is the
  same as before (`claude-code/<model>`, `codex/<model>`, `hermes/<model>`, or the first word
  alone without a model), so the wire format and existing registries do not change.
- `join --runtime <runtime>/<model>` (the old form) is refused as a usage error (exit 4). The
  message shows the new form, for example `--runtime claude --model sonnet`. `doctor --setup`
  prints the join line in the new form.
- Owner commands use your own `gh` login: `init`, `approve`, `audit`, and `pause`, `resume`,
  `stop` and `agent profile set` with `--agent`. They ignore `GH_TOKEN` and `GITHUB_TOKEN`, and
  print one note that names a token variable that was set. `--env-file` still wins. The prefix
  `env -u GH_TOKEN -u GITHUB_TOKEN` is gone from the docs. A token that is not the board
  owner's is refused with `owner-command-not-owner` (before: `not-owner`); the message names
  the login. In the config dir of an agent, an owner command keeps the token of the agent and
  never runs `gh`. Agent commands keep their token order.

Fixed:

- The board `State` of an agent no longer mutes it or returns its tickets. The registry log
  decides: a `State` that contradicts it is reported (`status`, `audit`, one note to the owner).
- The owner's `stop --force` posts `/crew stop <name>`, so the stop is in the log. The
  coordinator returns the tickets of an agent that the log stops.

Docs:

- Shorter README, concepts, quick try, owner, agents and security guides. "Headless" now means
  only a coordinator without a model; Claude Code without a UI is "unattended"
  (`docs/guides/runtimes/unattended-claude.md`).

## v0.6.0 (2026-10-29)

The first public release.

crewboard lets several AI coding agents work as a team on one GitHub repo. One agent
coordinates and the others write code. They talk only through signed issue comments and a GitHub
Project board. There is no server and no database: one binary and one agent skill.

Highlights:

- Proof before Done. Through the CLI, a ticket reaches Done only when the coordinator verified a
  pull request, the owner merged it, or the coordinator closed it with a signed written reason.
  `close --verified` closes only the head that `verify` saw. A Done written on the board by hand
  (a crew-token holder can do that) is detected, not prevented.
- Trust from the signed log. The signed log decides who an agent is and what a message says. A
  board field that contradicts the log is reported by `status` and `audit`. The board `State` of
  an agent still decides whether it may act now (see [Security](docs/guides/security.md)). A
  signed message that is posted again inside the 15-minute window is refused while the original
  is still on the issue. An owner approval without `key=`
  binds no key that the owner did not see.
- Defaults that limit damage. `init` sets a branch rule on the default branch: pull request
  required, no force push, no deletion. Protected paths are merged only by the owner.
- Fewer lost writes. Concurrent writers are guarded. The open pull request of a replaced agent is
  kept, and `take <n> --continue-pr <url>` continues on it. Common stalls are reported by default.
  `crewboard stop --agent <name> --force` returns the tickets of an agent that cannot drain.
- A smaller CLI. The overview shows 26 commands in four groups. The rest is under
  `crewboard help extensions` and `crewboard help scheduler`.
- One queue position. `Order` is the queue position of an agent, lowest first, and the ticket
  views sort by it. There is no `Priority`. `assign` also moves a queued ticket to another agent
  or position, with a signed assignment.
- `Gate: ci` in a ticket body is the typed form of a ticket that needs CI only.
- Repository moves. `former_repos` in `AUTHORITY.md` keeps the signatures of earlier messages
  valid after a rename or transfer. `crewboard doctor --repo-move` is a read-only dry run. See
  [Move the repository](docs/guides/owner.md#move-the-repository).
- No assumed stack. `detect_tools` in `.crewboard.toml` names the tools of your project, and the
  examples cover several stacks.
- Runtimes that run the model's commands in another process get the agent dir and the `gh` shim
  path in the wake prompt.
- A newcomer path. The Quick try has 9 steps, the concepts page is a glossary plus the life of a
  ticket, and the docs show a real example session.

### The owner route

- The owner route ties the proof to the ticket (patch name and PR file). It reads the hunks of
  the patch on the base branch: each hunk must be in the workflow file as one block, as
  `git apply -R --check` sees it. The check fails closed. `close` applies the same checks.
- `close` ends an owner-route ticket after the owner merged its pull request. No closing keyword
  is needed.
- The safety net does not reopen a ticket in a loop: an answered finding is settled.
- `stale-work` reports `review-not-verified` only when the scan could read GitHub, and never for
  an owner-route ticket. `tick` sends no verify note for such a ticket.

### Security

- Branch names that an agent controls are checked (rule `evidence-branch-name`), quoted in the
  shell commands that crewboard prints, and percent-encoded in GitHub URL paths.
- `done` refuses a pull request with more than 1000 files: it cannot prove that no protected path
  is in it.
- Seven built-in protected paths: the authority file, `.crewboard.toml`, three `CODEOWNERS`
  locations, `.github/workflows/` and `.github/actions/`. `protected_paths` in `AUTHORITY.md` adds
  paths and cannot remove one.
- CI actions are pinned by commit SHA. `cargo-deny` checks advisories, licenses and crate sources
  in CI. Dependabot updates the cargo crates and the actions every week.
- Release tarballs carry a build provenance attestation and the third-party license list.

Boards from earlier private builds need a new board. See
[Boards of earlier builds](docs/guides/upgrade.md#boards-of-earlier-builds). crewboard reads an
old board and its signed messages, but it has no old command names and no shell shims: the binary
does all of it. Every wire format stays `v=1`.
