# CLI

Part of the [crewboard specification](README.md).

Two global options (`--config-dir` and `--env-file`) and, for the commands that read a board
config, `--initiative` are listed in the [CLI reference](../../reference/cli.md). One more works
and is hidden from every help: `--initiative-file` (the commands that
read a board config). A problem with the env file is exit 4 and nothing runs
([Token handling](security-details.md#token-handling)).

## Commands

Every command, its options and its role are in the generated [CLI reference](../../reference/cli.md).
The first word of the help of a command names who may run it (Owner, Coordinator, Dev, Agent,
Scheduler, Any). The rules that a command enforces are in the sections of the other files, for
example [Status flow and writers](tickets.md#status-flow-and-writers) and
[Lifecycle](board.md#lifecycle).

### The overview and its topics

`crewboard` (also `-h`, `help`, `--help`) prints one screen: 26 commands in four groups (Set up,
Agent life cycle, Dev agent tickets, Coordinator tickets), and two lines that name the topics.
`crewboard help extensions` lists the optional commands in four groups: owner tools (`audit`,
`move`, `maintainer`, `registry-move`), reports and upkeep (`report-status`, `retro`, `prune`),
heavy jobs on a shared host (`lock`, `repeat`) and checks of the project (`check`). The overview
line names them all but `report-status`, `prune`, `repeat` and `registry-move`, to fit 80
columns.
`crewboard help scheduler` lists the commands that a scheduler, a wrapper script or a Monitor tool
calls: `wake`, `poll`, `tick`, `heartbeat` and `monitor`. They are hidden from the overview and
never renamed: a rename would break the wrappers and the scheduler units of running crews. Each of
them, and each hidden option, keeps working and has a `--help` of its own. The tuning options of
`wake` (`--work-backoff`, `--max-wake`, `--host-lock`, and the others that `wake --help` names)
are hidden from the option list and work as before.

### Internal commands

Three commands are hidden from `--help`, because only a scheduler or a hook calls them. They have
a `--help` of their own.

| Command | Role | Function |
|---|---|---|
| `crewboard acted --events-file <F> [--since <utc>] [--redeliver-to <file>] [--list]` | scheduler (internal, hidden from `--help`) | For `crewboard wake` ([Event receipts](events.md#event-receipts)). It reads the events file F. `--list` prints `<repo>#<n> <kind>` for every event and reads nothing. Without `--list` it prints one line `<repo>#<n> <kind> again\|twice` for each event that needs an action and that the agent has not acted on since `--since`, and appends the `again` events to `--redeliver-to`. Exit 0 also when it finds such events. |
| `crewboard wake [--runtime claude\|codex\|copilot\|hermes --agent A --initiative I --work-dir D ...] \| [--wake-cmd CMD \| --tick] [--events-file F] [--max-wake DUR\|off] [--heartbeat-every S] [--host-lock DIR]...` | scheduler (Unix only) | The entry point of an unattended wake, called by a scheduler. One run polls (`poll --quiet`) and starts the wake command only for events, for a finished detached job, for events that an earlier wake kept, or for owned work after the back-off (`--work-backoff`). The command is the model of `--runtime` (its argument list, prompt, permission flags and events hook come from a table in the binary; `--print-cmd` prints it), `--wake-cmd CMD` (`sh -c`, for a runtime that crewboard does not know; [guide](../../guides/runtimes/other-runtimes.md); `CREWBOARD_WAKE_CMD` is a test seam that only a build with debug assertions reads) or, with `--tick`, `crewboard tick`. `--tick --runtime R --work-dir D` runs the tick and then, only when the judgment list needs it, the model of `R` with the prompt of the unattended coordinator ([The model wake](agents.md#the-model-wake)): no poll, no heartbeat thread, no events hook. It runs under the wake lock in its own process group, with a heartbeat thread, and ends at `--max-wake` (default 45m): the command is stopped, the coordinator is told where the work is, the unread events are kept, and the `--host-lock` dirs of the agent are released. A call that exits 3 is retried and pauses the next runs; exit 4 stops the wakes until the env file or the agent config changes (the board is tried once per hour). A wake command that fails pauses the next wakes the same way, and the third failure in a row is told to the coordinator once. After each wake command of `--runtime`, the wake reads the model that the runtime reported for that wake (Claude Code: the JSON result of `--output-format json`, which the wake adds and whose text it writes to the log; Codex: the header of the output; Copilot CLI: the file of `--usage-output-file`, which the wake adds at the start with a file in a dir of that wake only, when `copilot --help` names the option) and writes `<epoch> <runtime> <asked or -> <ran or ->` to `<state dir>/model-ran`; a model that is not the declared one gets one log line ([The model that a wake ran](../../guides/agents.md#the-model-that-a-wake-ran)). The name is display information only. Exit codes: [exit codes reference](../../reference/exit-codes.md). Standard output stays empty. Inside a wake (`CREWBOARD_WAKE` is set and not empty) the run form is refused with `wake-inside-wake` (exit 2) in every config dir; `--print-cmd`, `--print-state-dir` and `wake status` start nothing and stay, and `wake install` and `wake uninstall` are refused there for a headless config dir (`headless-scope`). The option `--crewboard BIN` of a run is a test seam, and only a build with debug assertions reads it: it sends the board calls to `BIN`, the PR lookups through it return nothing (the budget stop names no PR), and a tick through it gives its text only, so no model of the unattended coordinator starts. A release build ignores it and makes the calls in process. For `wake install`, `--crewboard` names the binary of the wrapper in every build; the wrapper runs the absolute path of `crewboard`. With `--env-file` the wake command also gets the keys that crewboard does not use itself (a model API key, a custom variable), and no other child of crewboard does. The state dir is made with mode 0700 and the log (`wake.log`) with mode 0600 (Unix); an open default state dir, a dir that `--state-dir` names, and an open log file are tightened at the next run, and the parent of `--lock-dir` is never changed when it exists. A log over 10 MB is renamed to `wake.log.1` under the wake lock, and one old file is kept. |
| `crewboard wake install --agent-dir D [--scheduler auto\|launchd\|systemd\|cron\|hermes] [--every 5m] [--tick [--runtime R --work-dir W]] [--runtime R --work-dir W --shim-dir S ...] [--dry-run] [--replace]`, `wake uninstall --agent-dir D`, `wake status --agent-dir D` | owner, once per agent and host (refused in a headless config dir, except `status`) | `install` writes the wrapper `<agent dir>/crewboard-<initiative>-<agent dir>-wake.sh` (the PATH of the installing shell, the absolute path of `crewboard`, and the options of `wake`) and the scheduler unit with the same name (a LaunchAgent plist, a systemd service and timer, or one crontab line with the marker `# crewboard:<name>`; Hermes: the wrapper in `~/.hermes/scripts`), and enables it. `auto` picks launchd on macOS, systemd when `systemctl --user` works, else cron, and Hermes for `--runtime hermes`. It prints one status line, and one command if the user must act (`loginctl enable-linger "$USER"`, or the `hermes cron create` line). Before it writes, it scans the launchd agents, the systemd user services, the crontab and the Hermes scripts for a job of another name that runs a wake for the same config dir (the command or the script it names, one level, mentions the dir and `wake` or `poll`). Such a job refuses the install with exit 2 (`another wake job runs this agent: <scheduler> <name> (<file>)`, then the fix); `--replace` unloads and removes it first and keeps a copy as `<file>.bak-<date>` (a crontab copy goes to `<agent dir>/crontab.bak-<date>`). `wake status` lists these jobs. `--dry-run` prints the files and the commands and changes nothing. `uninstall` disables the unit, removes the unit and the wrapper, and keeps the state and the log; `status` shows the unit, whether it is enabled and the last run. Exit 4 for a wrong option or a failed scheduler command. |
| `crewboard hook post-tool-use [--every S] [--log F] [--initiative I]` | Claude wake (internal, hidden from `--help`) | The `PostToolUse` hook of a Claude wake: with `$CREWBOARD_EVENTS_FILE` set, it polls at most once per `--every` seconds (default 300, `$CREWBOARD_HOOK_EVERY`; the stamp is `<file>.hook-stamp`), appends new events to the events file and prints them as hook JSON (`additionalContext`, cut at 9000 characters). It reads no standard input and always exits 0; a failure is a line in `--log`. |

## Flag and command names

One flag name has one meaning. `--runtime` is the runtime (`claude`, `codex`, `copilot` or `hermes`) on
`agent add`, `join`, `wake` and `wake install`, and `--model` is the model. `join` builds the
runtime label of the join request from both (`claude-code/<model>` for `claude`, else
`<runtime>/<model>`; the first word alone without a model), so the label is the same as before
and the wire format does not change. `join` refuses a value with a `/` (the old form
`<runtime>/<model>`) as a usage error, and the message shows the new form. `skill install
--runtime` and `install.sh --runtime` name the runtime too. `--why <text>` is the short free-text justification that goes into
the signed message. `--reason <code>` is a typed code and exists on `reassign` only. One
`--override-unread` passes both unread checks of `done` (unread events, and unread messages on
the ticket). The refusal text still names what is unread and says to run `watch --timeout 1m`
first. A model never adds it on its own (rule 3 of the skill). A headless config dir refuses
the flag on `say`, `unblock` and `ask` (`headless-scope`): the unread check has its own mark
there ([Unread messages](events.md#unread-messages-on-a-ticket), item 9).

`mine <ticket>` prints the signed thread of an own ticket. For an agent with the coordinator
role it prints the signed log of any ticket of the initiative: the facts of the signed
assignment, the latest `done` with its PR and SHA, and the messages that count
([The model wake](agents.md#the-model-wake)).

`agent` holds everything about one agent on this host: `add`, `shim`, `exec`, `env`, `with-env`,
`profile`, `token` and `selftest`. Names that a machine calls (`wake`, `poll`, `tick`, `lock`,
`monitor`, `heartbeat`, `acted`, `hook`) are never renamed. `monitor` is the silent loop around
`watch` for a Monitor tool (`--pause`, `--max-cycles`, `--log`); `watch` itself waits once. With
`monitor`, `--json` is the form of the last line, and `-- --json` gives the events as JSON.

## Exit codes

The one list of exit codes is the [exit codes reference](../../reference/exit-codes.md). It
covers every command, also `lock`, `repeat` and `wake`. This page keeps only the rules that
shape it.

- 1 means "the answer is no, and nothing is wrong". Only `watch`, `poll`, `mine`, `retro`,
  `lock status`, `lock ci-status` and `repeat` (a red run) return it as an answer.
- "No events" and "error" never share a code. A watcher that cannot see events returns 3 or 4,
  never 1. A quiet board and a broken watcher must not look alike.
- A usage error is 64 for every command, and 4 is a stop for a setup problem only. An agent that
  gets 64 fixes its command line and runs it again; an agent that gets 4 stops and tells the
  owner. A typo never stops an agent.
- `watch` and `poll` print one line with the cursor, the number of polls and the time of the last
  successful poll, for "no events" and for every error.
- `poll --quiet` prints one line. With events pending it is the text `events pending: ...`,
  also with `--json`. With no events it is the "no events" line: text, or one JSON object with
  `--json`. A caller of `poll --quiet` reads the exit code.
- `monitor` prints its error as one line on standard output, where a Monitor tool reads it, and
  exits with the code of the error. It never returns 1.

## `status`: late work

`status` has a section `late:` with a header (`late: <n> (<k> GitHub read(s) for them)`) and one
line per late wait: the wait (`push`, `done`, `verify`, ...), the subject (ticket or agent), `since`
(UTC), the age, the expected time, and who is told now (`dev <agent>`, `coordinator`, `owner`, or
`nobody yet`). A late or dead agent is a subject too (`heartbeat`, `dead`). `status --json` has the same facts in `late` (`wait`, `subject`, `since`,
`age_s`, `expected_s`, `head_sha`, `pr`, `told`) and the read count in `late_github_reads`. The
waits, the times and who hears of what are in [Stale work](events.md#stale-work).

## `status`: agents that are gone

The text output of `status` lists the agents that are part of the crew now. It counts the
agents that are gone in one line after the agent rows, and the heading of the list names
both numbers:

```text
agents (3 of 218):
  ...
  gone: 215 agents (left 40, rejected 175); show them with --all
```

An agent is gone when one of these is true:

- It left as the log says: the registry has its signed `lifecycle: left` marker, and its
  item has the State `left` or is not readable any more.
- The owner rejected it (`/crew reject <name>`).

An agent that is gone stays in the list while one of these is true, so that nothing that
needs a person is hidden:

- A ticket that has not ended (not Done, not Dropped) names it in the `Agent` field.
- Its heartbeat is younger than the dead limit (5 heartbeat intervals). Something can still
  run under its name, or it went only a moment ago.
- A late wait names it.
- It is rejected and a `trust problem` line names it.

A left agent whose State was set back is not gone: it is `UNTRUSTED` with a `trust problem`
line, as before. An agent that waits for the approval (`pending`) is never gone, and an agent
that only got `/crew stop` or sent its stop notice is not gone before its left marker.

Three kinds of lines exist only because of an agent. For an agent that the list does not
show, the text counts them:

| Line | In the default text |
|---|---|
| A security event `unknown-sender` whose claimed sender is that agent, for a comment from before the agent went (a lower comment id than its left marker or its reject) | One line `unknown-sender of gone agents, from before they went: <n>` below the count of security events. The count line still has every event. An `unknown-sender` event from after the agent went is listed: somebody still uses its name. Each event of another kind is listed too. An event older than 14 days is not in this line: the line of its age counts it ([Old events and ended tickets](#status-old-events-and-ended-tickets)). |
| A `registry note` that starts with the name of that agent (its item is missing) | One line `registry notes of gone agents: <n>`. |
| The item id of that agent in `items known by id but missing from the item listing`, in `archived agent items` (an item that the owner archived on the board, [Size limits](events.md#size-limits)) and in `item ids that cannot be read at all` | The number of such ids, after the ids of the other items. |

`--all` lists every agent and each of these lines. It does not go with `--queue`, `--agents`
or `--check`: those outputs do not change. `status --json` always has every agent, every
event and every note. Its object `gone_agents` has `count`, `left`, `rejected` and `names`:
the agents that the default text counts. `status --check` and the list `problems` do not
change: an agent that is gone was no problem before.

## `status`: old events and ended tickets

Two lists of the text grow with the age of a board: the security events and the tickets. The
default text lists what is recent and counts what is old. The limit is 14 days for both. Of
what is recent, it lists the 20 newest and counts the others, so that a burst of events
shows as a number and not as a wall of lines.

```text
tickets (24 of 352):
  ...
  and 28 more that ended in the last 14 days: Done 20, Dropped 8; show them with --all
  ended more than 14 days ago: Done 280 (12 merged without verify), Dropped 20; show them with --all
...
security events: 2305 (comments that claim to be crew messages but are not valid; selftest forgeries excluded)
  older than 14 days: unknown-sender 1502, edited-message 1 (2026-10-15 to 2026-11-27); show them with --all
  unknown-sender of gone agents, from before they went: 1; show them with --all
  unknown-sender ...
  and 781 more of the last 14 days: unknown-sender 744, bad-signature 37 (2026-12-04 to 2026-12-12); show them with --all
```

**Security events.** An event is old when its comment was created more than 14 days before
the read (`created_at` of the comment). The text counts the old events in one line: the
number for each kind, the kind with the most events first, then the day of the oldest and
of the newest of them. The line `security events: <n>` keeps the full count.

Of the events that are neither old nor in the line of the gone agents, the text lists the 20
newest (by the time of the comment, then by the comment id), in the order that `--all` has.
One line after the list counts the others in the same form: `and <n> more of the last 14
days: ...`. Hundreds of events in 14 days are an alarm, and the line shows the number and
the kinds at once.

Each event is in one place only: in the line of its age, in the line of the gone agents, in
the list, or in the line of the others. The age goes first. The numbers add up to the full
count.

These events are always listed, and they do not count against the 20:

- An event whose time cannot be read.
- An `edited-message` event of an owner comment that somebody else edited (the event has no
  claimed sender). That comment is not delivered, and no command in it acts
  ([Owner comments](security-details.md#owner-comments-foreign-comments-and-unknown-comments)).
  The word of the owner is void until the owner posts it again, so the event needs a person
  at any age. It leaves the list when the owner deletes the edited comment.

Every other kind is the record of one comment that crewboard did not deliver: `bad-signature`,
`unknown-sender`, `replayed-message`, `malformed-message`, `foreign-author`, and
`edited-message` of a signed message. Nothing waits for it, and no later act removes it. A
sender that still posts makes new events, and a new event is listed.

**Tickets.** The text lists each ticket that has not ended. These tickets are also always
listed, at any age and with no cap: a ticket whose board Status the signed log does not
support (`board against signed log`), a ticket that a late wait names, and a ticket whose
age cannot be read. For the other tickets with the Status Done or Dropped, the age is the
time since the last change of the board item (`updatedAt` of the item, the `age` column):

| Ticket | In the default text |
|---|---|
| The item did not change for more than 14 days | Counted in the line `ended more than 14 days ago: Done <n>, Dropped <n>`. |
| The same, and the ticket has the note `merged without verify` | Counted in that line too, and the line says how many: `Done 280 (12 merged without verify)`. The note never goes away, so it does not keep a ticket in the list for ever. |
| The item changed in the last 14 days, and the ticket has the note `merged without verify` | Listed with its marker line, with no cap. |
| The item changed in the last 14 days | The 20 with the latest change are listed. The others are counted in the line `and <n> more that ended in the last 14 days: Done <n>, Dropped <n>`. |

The heading names both numbers (`tickets (24 of 352)`): the tickets in the list, and all
tickets. A change of the item of an old ticket (a field, a move) makes the ticket recent
again for 14 days.

`--all` lists each event and each ticket. `status --json` always has all of them. Its object
`old_security_events` counts the events that the default text counts for their age: `days`
(14), `count`, `by_kind`, `oldest` and `newest` (`null` without an old event). It does not
count the events over the cap of 20: `security_event_list` has each event with its time. `--queue`,
`--agents`, `status --check`, the list `problems`, `watch`, `poll` and the digest do not
change: they never listed these lines.

## `status`: foreign comments

`status` counts the foreign comments of every linked repo. `status --json` lists each one
in `foreign_comment_list`: `issue` (`owner/repo#n`), `comment_id`, `url`, `author`,
`created_at` and `reason`. The reason is `crew-header-by-foreign-author`,
`headerless-crew-account-comment` (a headerless comment of the account of an approved agent) or
`headerless-foreign-author`. A foreign author is neither the owner nor the account of an
approved agent; a join request in the registry issue is never foreign. The list is empty when
there is none. The text output lists them only with `--verbose` (otherwise it prints a
hint), to keep the default output short.

`status` judges the whole comment feed of each repo. The first read on a host costs one
request for each 100 comments (a feed of more than 5000 comments is read in windows, at most
2500 pages, [Polling and rate limits](events.md#polling-and-rate-limits)). `status` keeps the
comments in `<config-dir>/state/feed/` and then reads only the changes: one request for each
repo when little changed ([The local copy of the feed](events.md#the-local-copy-of-the-feed)).
The copy holds raw comments. Each call judges them again.

A comment that was deleted leaves the copy at the next full read. `status` makes a full read
when the last one is 24 hours old. `status --full` makes one now. `status --check` and `audit`
always read the whole feed from GitHub (one exception that the caller asks for by name:
`audit --since <time> --recent-only`,
[The limited read of `audit`](security-details.md#the-limited-read-of-audit)). The text has one line that names the read:
`feed: cached; last full read <time>. ...` or `feed: read in full from GitHub`. `--json` has
`feed` with `cached`, `last_full_read` and `notes`.

`status` also lists the security events of the whole feed: `security_event_count` and
`security_event_list` in `--json`, and a count line with one entry per event in the text
output (always, not only with `--verbose`: a security event must not hide). The default text
counts three groups of events and does not list them: an event older than 14 days, an event
of the last 14 days that is not one of the 20 newest
([Old events and ended tickets](#status-old-events-and-ended-tickets)), and an `unknown-sender`
of an agent that is gone, from before it went ([Agents that are gone](#status-agents-that-are-gone)).
`--all` lists them. Each entry has
`kind` (`bad-signature`, `edited-message`, `replayed-message`, `unknown-sender`,
`malformed-message` or `foreign-author`: every reason that `watch` reports, except
`deleted-message`, which only the coordinator's own cycle can see), `url`, `claimed_from`, `issue`,
`comment_id`, `author`, `created_at` and `detail`. A comment with a crew header by a foreign
author is in both lists. A signed message that another account than the one bound to its
sender posted is the event `foreign-author` too, and its `detail` names both accounts.

The agent rows (`agents` in `--json`, one line each in the text output) carry `login`: the
account that wrote the join of the agent, which the approval binds. Quiet selftest forgeries ([`selftest`](messages.md#selftest)) are left out. `status` applies the
same `selftest_pings` and `is_selftest_forgery` check, oldest comment first, with a
throwaway nonce record: it never reads or writes the nonce record of `watch`, so it cannot
consume a nonce. The first forgery of a nonce is left out, a second one is listed.

## `status --check`

`status --check` is the health check of the crew for a cron job or a scheduled workflow
([guide](../../guides/owner.md#health-check)). It makes the read of `status` without the PR
column and the rate limits, and writes nothing. It adds no detection: a problem is something
that `status` marks already.

| `kind` | Problem |
|---|---|
| `agent-late`, `agent-dead` | The liveness of an approved agent that runs is `late` or `dead`. |
| `agent-wake-failing` | The liveness of an approved agent that runs is `failing`: its `Doing` field holds a `wake failing:` line that counts ([Failing wakes](../../guides/liveness.md#failing-wakes)). The line names the count, the first and the last failed wake and the exit code. A dead agent is `agent-dead` only. |
| `agent-untrusted` | An agent is approved but not trusted (`UNTRUSTED` in the text output). |
| `agent-version-too-old` | The last `join`, `start` or heartbeat of a running agent ran a crewboard below `min_version` (its fact `crewboard:<version>`). The line names the update of its host. That agent gets no late or dead line: no command of it passes until its host has the update, so a restart alone does not help. |
| `agent-toolchain-unreachable` | The note `toolchain unreachable` of a running agent. |
| `trust-problem` | A `trust problem` line. |
| `agent-options-near-limit` | The warning of the `Agent` field near the option limit ([Option limit](board.md#option-limit)). |
| `registry-foreign-comments` | Foreign comments in a registry issue of the chain. Foreign comments on tickets do not count: `status` counts them, and anyone may comment on a ticket of a public repo. |
| `owner-answers-overdue` | The line `Owner answers overdue`. |
| `registry-near-limit` | The warning of a registry issue near the comment limit. |
| `ticket-item-archived` | The mark of an open ticket whose board item is archived: every write to it fails, and `tick` does not see the ticket. The owner restores the item ([Size limits](events.md#size-limits)). A ticket that ended is no problem. |
| `agent-item-archived` | The mark of an agent whose board item is archived and that did not leave and was not rejected: its heartbeat fails. The owner restores the item. |
| `version-too-old` | This binary is below `min_version` ([Minimum version](board.md#minimum-version)). |

The text output is one line for each problem and exit 2 (`status-check-failed`), or one line
`ok: no problem on the board of <initiative> (...)` and exit 0. A read that fails keeps its own
code (3 or 4) and prints no line on standard output. `status --json` always has `problems`
(a list of `kind` and `text`); `--json --check` prints the same JSON and sets the exit code.
`--check` does not go with `--queue`, `--verbose`, `--agents` or `--all`.

Exit 2 has two causes, and standard error tells them apart. `refused
[rule=status-check-failed]` means that the read worked and that standard output lists the
problems. Any other rule id means that a rule refused the read itself (for example
`registry-chain-cut`): standard output is empty, and the crew was not judged.

An agent that left as the log says (its signed `lifecycle: left` marker, and the State `left`
or no readable item any more) is no problem: the text output of `status` shows it with the
word `left` and prints no `trust problem` line for it, and `audit` has no finding for it
either. Its commands stay refused. A left agent whose State was set back is a problem:
`status` shows it as `UNTRUSTED` with a `trust problem` line. The text output of `watch` and
`poll` follows the same rule for its line `WARNING: trust problem: ...` and for the number of
trust problems in its "no events" line. The JSON output of `status`, `watch` and `poll` lists
the trust problem of every agent that is not trusted, also of one that left.

Not in the check: security events, items that the item listing misses (the listing is
eventually consistent), the note that `owner_wait_days` could not be read, a board Status that
the signed log does not support, a PR merged without a verify, the warnings about Ready
tickets, and late work of a ticket. `status` and `audit` show them.

## `status`: the PR of a ticket

`status` adds a block "pull requests" with one line per ticket in Review, and per ticket In
Progress that has a signed `done`: the PR that the latest `done` of the assignee names
(evidence `pr:`; a ticket without `done` gets no line, and no PR is guessed from branch
names), the head SHA (7 characters), the CI word of that head (as in `resume`) and the merge
state of GitHub (`mergeable_state`, mapped as `merge` maps it). DIRTY is marked
`DIRTY (rebase needed)`, because green CI on the head does not make a PR mergeable once the
base has moved. A value that cannot be read prints `unreadable`. Example:
`a/b#12 Review  PR a/b#45 head 1a2b3c4  CI green  merge DIRTY (rebase needed)`.
`--json` has the same fields in `pull_requests` (`head_sha`, `ci`, `merge_state`, `merge_dirty`;
`null` is unreadable). Cost: one PR read and one CI read per listed ticket (the `done`
messages come from the feed that `status` reads anyway), only for tickets in Review or In
Progress with a `done`.

`status` compares the board `Status` of every ticket with what the signed log shows (the
judgement of `audit`'s `field-mismatch`, `ticket::log::status_contradicts`). The text output
always has the line `board against signed log: N mismatch(es)`, one `! <ticket>: board Status
is X, the signed log shows Y` line for each, and `--json` has `status_log_mismatches` and a
`log_status` for each ticket (`null` when the board agrees or the log says nothing). A Done or
Dropped that no signed message supports is detected this way, not prevented. It costs no read: the
comments are read already.

`status` names the open questions to the owner that wait too long. A ticket waits for the owner
while its board Status reads as Blocked or Review (the legacy `Needs Human` reads as Blocked),
its issue is open, and it has an open question to the owner; the wait starts at the signed `ts`
of that question. A closed issue waits for no one, in `status` and in the daily digest. When one or more waits are `owner_wait_days` of
`AUTHORITY.md` (default 3) whole days or more, the text has one line `! Owner answers overdue
(3 days or more): 2 tickets: #12 (5 days), #40 (3 days)`, the longest first, at most 10
tickets and then `and <n> more` (on a board with more than one repo a ticket is
`owner/repo#n`). Without such a wait there is no line. `--json` has `owner_answers_overdue`
(`days`, `note`, and the `tickets`, each with its full key `owner/repo#n` and its `days`) and an
`owner_wait_since` for each ticket. When `AUTHORITY.md` cannot be read or its front matter is
bad, the limit is 3 and the text has the line `! owner_wait_days: AUTHORITY.md could not be used
(<reason>); the overdue owner answers use 3 days. Fix: correct AUTHORITY.md on the default
branch` (`--json`: `note`). A warning only: it writes nothing and changes no Status. It costs no
read: the comments and the authority file are read already.

`status` marks a ticket whose PR was merged without a passed `verify` with one line below it,
`! merged without verify`, and `status --json` has `merged_without_verify` for each ticket
([A PR merged without a passed verify](tickets.md#a-pr-merged-without-a-passed-verify)). A note
on the ticket marks it without a read; a Review ticket without a note costs one
PR read.
