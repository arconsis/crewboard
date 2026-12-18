# Board, registry and authority

Part of the [crewboard specification](README.md).

## Board model

### Fields

| Field | Type | On | Values / format | Writer |
|---|---|---|---|---|
| Kind | single select | all | `Work`, `Agent` | crewboard (`init`, `join`, coordinator for tickets). The name `Type` is reserved by GitHub. |
| Status | single select | Work | `Backlog`, `Ready`, `In Progress`, `Review`, `Blocked`, `Done`, `Dropped`. A board of an earlier private build may still hold the option `Needs Human`: crewboard reads it as Blocked and never writes or offers it | see [Status flow and writers](tickets.md#status-flow-and-writers) |
| Agent | single select | Work | one option per approved agent | coordinator |
| Gate | text | Work | the one failable success line | coordinator (owner may edit) |
| Evidence | text | Work | PR URL, head SHA, CI run URL | dev agent |
| Role | single select | Agent | `Coordinator`, `Dev` | crewboard, only after an owner approval ([Coordinator role](#coordinator-role)) |
| State | single select | Agent | `requested`, `approved`, `active`, `paused`, `draining`, `left` | the agent itself, except `approved` (owner via registry). crewboard never writes `working`: busy is derived from the board (see [Lifecycle](#lifecycle)). A board of an earlier build may still hold the option: it reads as `active` ([Boards of earlier builds](#boards-of-earlier-builds)) |
| Heartbeat | text | Agent | UTC ISO 8601, for example `2026-10-15T14:05:00Z` | the agent itself |
| Host | text | Agent | host name | the agent itself |
| Runtime | text | Agent | the runtime label that `join` builds from `--runtime` and `--model`: `claude-code/<model>`, `codex/<model>` or `hermes/<model>`, or the first word alone without a model | the agent itself |
| Key | text | Agent | SSH public key line | the agent itself at `join`; frozen after approval |
| Doing | text | Agent | one line | the agent itself; `left` from a forced stop (`stop --force`, by the owner or the coordinator); the wake-failing line from the wake wrapper of the agent while its wake command fails (see below) |
| Cursor | text | Agent | opaque watch cursor | the agent itself |
| Capabilities | text | Agent | detected facts and declared tags, for example `e2e tier:high arch:x86_64 os:macos-15 tool:node` (see [profiles](profiles.md)) | facts: the agent itself, at `join` and `start`; declared tags: the agent itself or the owner (`profile set`) |

Heartbeat is a text field because project date fields have day precision only.

**Words.** A ticket has a *Status* (field `Status`). An agent has a *State* (field `State`, with the
values in its row above). An item has a *Kind* (field `Kind`), and a signed message has a `kind`
(its header). The prose uses the field names.

**Which source is the truth.** The signed messages are the record. The board shows a copy for
people and for fast reads. The two can differ, because the token of any agent account can write a board field
(a hand edit, a raw API call). No command reconciles them. The table says, for each fact, where
the truth is, where the copies are, and what a command does when they differ. The owner
decides how to repair a difference.

| Fact | Source of truth | Copies | When they differ |
|---|---|---|---|
| Who may speak, with which role and key | The registry issue: the owner's comments, the signed joins and the agents' signed `lifecycle: left` markers | Agent item `Role`, `Key`, `State` | The registry decides, for past messages and for "may act now". A `Key` or `State` that contradicts it is a `trust problem` line in `status` and a `field-mismatch` in `audit`. It does not mute the agent. |
| Whether an agent stops | The registry issue: the owner's `/crew stop` and `/crew reject`, the agent's signed notice that it drains, its `lifecycle: left` marker | Agent item `State` | The registry. The coordinator returns the tickets of an agent that the log stops. A `State` of `draining` or `left` alone returns nothing: the coordinator tells the owner once. |
| Assignee of a ticket | The latest signed assignment of the coordinator | Board `Agent` | The signed assignment. An agent command refuses with `ticket-agent-not-signed` when the board `Agent` names someone else. `assign` repairs the field. |
| Ticket Status | The signed messages on the ticket and the owner's `/crew move` comments | Board `Status` | Commands follow the board `Status`. `status` and `audit` follow the signed messages and report a `field-mismatch`. Nothing reconciles the two, so a command does not refuse because of the difference. |
| Gate | The signed `gate:` line of the assignment | `Gate:` lines in the ticket body, board `Gate` field | The signed line decides for the headless coordinator and for `ci: none`. The body and the field are views: the record is the `gate:` line of the assignment message, a comment on the issue. `assign`, `reassign --to` and `ticket adopt` write the signed Gate into the field when it differs. |
| Evidence of a delivery | The signed `done` message | Board `Evidence` field | The signed message. |
| Open question to the owner | The signed `question` and a later owner comment | Label `needs-owner` | The signed messages. The coordinator cycle removes a label whose question is answered. It does not add a missing label. |
| Item id of a ticket | The signed `info` message of the coordinator | The item listing, which lags | The signed `info` message. |
| Liveness | The `Heartbeat` field, capped by the time of the last item update | None | The field. It is a board fact with no signed record. |
| Queue order | The board `Order` field (the assignment text also names it at assignment time) | None after that | The board field. A hand edit changes the order only. |
| Owner decisions | The owner's headerless comments and their edit history | None | The GitHub account. The comments carry no signature. |

Only the assignee has a refusal in code. `crewboard audit` compares Status, Agent, Role, Key and
State with the signed messages and reports each difference as `field-mismatch`. An owner edit is
not in the signed messages, so it shows as a mismatch too. A `Status` move with `crewboard move`
is in the log ([Owner move](tickets.md#owner-move)). The `State` values `left` and
`approved` mirror the registry issue (`lifecycle: left`, the owner's `/crew stop` of a forced
stop, the approval). The agent writes the other values itself. The `State` is a mirror and a
declaration: it never decides whether an agent may act, and it never returns tickets.

**Text fields hold at most 1024 bytes (UTF-8).** crewboard checks the length before each
write and refuses a longer value (*loud*).

**Single-select options are written only as a complete list with their ids.** GitHub
replaces the whole option list on each update. An update without the existing option
ids creates new ids, and then every item value of that field becomes empty ([GitHub API notes](../github-api-notes.md)).
Therefore:

1. One function writes options. It reads the current options, adds or renames with the
   existing ids, writes, reads again, and checks that every earlier id is still there
   (*loud*: a lost id is an error that stops the command). A second writer is possible, so the
   function reads the list again right before the write, carries any option that is new there,
   and checks after the write that every option it created is still there. If one is gone it
   writes once more; if one is gone again the command stops with `option-lost-concurrently`
   ([Concurrent writers](#concurrent-writers)).
2. The `Agent` options are written only through that one function, by `approve`, by the
   commands that name an agent (`assign`, `reassign` and the like) and by `prune`.
3. An option is never removed while a ticket uses it. Removing an option clears every
   ticket that has it. The option of an agent in state `left` stays until its tickets
   are reassigned; then `crewboard prune` (coordinator) removes it.

### Heartbeat interval

One value judges every agent: `heartbeat_interval` of the initiative file (`.crewboard.toml`,
default 10 minutes). `late`, `dead`, `assign` and `reassign` checks, `status` and the late scan
of every agent and of the coordinator read only this value. An agent has no interval of its own
that others judge it by.

The hidden variable `CREWBOARD_TEST_HEARTBEAT_INTERVAL` is for tests (for example `20s` in the
sandbox suite). It sets the heartbeat interval of the board. It is not a user setting: only a
build with debug assertions (the builds of `cargo test`) reads it, and a release build ignores it.

### Minimum version

`min_version = "X.Y.Z"` in the initiative file (`.crewboard.toml`) is the oldest release of
crewboard that acts as an agent on the board. The key is optional: without it there is no
minimum. A value that is not a release number (`X.Y.Z`, no `v`, no suffix) is a config error
that names the key.

- A binary that is older refuses every agent command with `version-too-old` (exit 2), before
  any write. The text has both versions and says that the person who runs the host runs
  `crewboard update`: an agent stops and does not update itself. `join` is refused the same
  way. Versions compare as numbers, as in `crewboard update`. A build of `main` has the number
  of the last release, so it counts as that release.
- An owner command (`status`, `approve`, `audit`, `registry-move` and the others) prints one
  line `warning: crewboard <version> is older than <min>, the min_version of .crewboard.toml`
  and goes on, so the owner can still see and repair the crew. `update`, `doctor`, `--version`
  and `--help` read no minimum and always work. `status` of an agent below the minimum reads
  the board as a reader, with the same warning.
- `doctor --setup` has the line `crewboard version`, and `status --check` names this binary
  when it is below the minimum.
- An agent judges by its copy of the board config and reads nothing for it. `start` reads the
  file, writes a new minimum into the copy and refuses when the binary is below it. Such a
  `start` writes only the minimum: the other keys of the copy stay, and the binary judges and
  records no command list ([Confirmed command list](agents.md#confirmed-command-list)). When the
  copy refuses a command, the binary reads the file of the default branch once and follows it:
  the owner can lower a minimum, and an agent whose every command is refused never runs the
  `start` that reads the change. A failed read keeps the copy.
- The key binds only a binary that knows it (the release that adds it, and later ones). An
  older binary does not refuse a key that it does not know: it ignores it. So the key is no
  guard against a host that was never updated; `status` shows that host.

`status` shows the version of each agent (`crewboard=<version>`, `crewboard_version` in
`--json`): the binary that ran its last `join`, `start` or heartbeat, from the fact
`crewboard:<version>` of its `Capabilities` field ([Facts](profiles.md#facts)). `join` and
`start` write all facts. A heartbeat (of `poll` in a wake or a `watch` loop, of `heartbeat`, or
the one that `take`, `say` and `done` refresh) compares the fact with its own binary when it
writes the heartbeat, and when the fact names an older version (or none) rewrites only that
token: one write per update of the binary, none while it stays the same, none on a board without
the field. A newer version on the board stays, so two binaries of one agent (the wake on one
PATH, the model on another) do not flip the field; `status` shows the newest. So an agent of a
scheduled wake, which does not run `start` again, shows the version of its host after its
first heartbeat with the new binary. A failed write is a warning; the heartbeat counts. An
agent whose build does not write the fact shows `?`. The fact costs no new field and no new
comment.

### Concurrent writers

GitHub has no compare-and-set on project fields, so crewboard guards the read-modify-write
spots it owns, each with a re-read right before the write. What is left is the round trip
between that read and the write.

- **Status.** A command that reads a ticket's Status, decides and writes (`take`, `block`,
  `ask`, `done`, `verify`, `merge`, `close`, `assign`, `reassign`, the coordinator duties) reads the
  item again by id BEFORE its first write: before the signed message, the option, the Agent,
  Gate or Order field and the merge of a PR. When the Status is not the one the command judged,
  nothing is written and the command stops with `status-changed-meanwhile`; a Status that
  already is the wanted one is left alone. The final Status write does not check again, so the
  window that is left is the round trip between the check and the writes. The coordinator duties
  work from a listing that can be minutes old, so `reassign --derived` and the duty read the item by
  id first and judge the transition on that fresh Status; a ticket that another agent holds now
  is not touched.
- **Agent options.** See item 1 of the list above.
- **The state file** of an agent (`<config-dir>/state/<initiative>.<agent>.json`). A `monitor`
  loop and a model command of one agent run at once. A save takes an advisory lock
  (`<file>.lock`, the file locking of the standard library on every platform) and merges with the file as it is: the replay guard
  (`selftest_used`) is a union, and the deferred events keep what a concurrent writer added and
  drop what this copy consumed. Every other key is cache: the copy that saves last wins. A file that cannot be read falls
  back to empty state with a warning, as before.

### Option limit

GitHub allows at most 100 options per single-select field. A write of more fails with the
GraphQL error "Settings options cannot contain more than 100 entries". The `Agent` field is
the only field that grows: it gets one option per agent name, for the life of the board.
`Kind`, `Status`, `Role` and `State` have fixed lists. Therefore:

1. **Every option write checks the limit first.** A list of more than 100 options is refused
   before the write, with rule `option-field-full`. The raw GraphQL error never reaches the
   user.
2. **An add to a full `Agent` field prunes first.** This applies to `approve` and to every
   coordinator command that adds an option (`assign`, including a move to another agent, and `reassign`). crewboard
   removes exactly as many options as the add needs, through the one option writer (complete
   list with ids, read back, every other id kept). An option may go only if all of these are
   true:
   - its name is an agent of the registry;
   - the agent item has `State = left`, or the agent is rejected and never got past
     `requested`;
   - no board item carries the option in its `Agent` field (any Status, also `Done`).

   An agent that is `approved`, `active`, `paused` or `draining` keeps its option,
   also when it is rejected. The owner retires such an agent first (`/crew reject` and
   `State = left`). The oldest options go first, by the last Heartbeat of the agent, else by
   the time of its join comment. The output names each removed option.
3. **The cost is paid only at the limit.** Below 100 options an add reads nothing more than
   before. At the limit it reads the `Agent` value of every listed item (one GraphQL read
   per 100 items) and the item count of the project (one read). The registry and the agent
   items are read anyway.
4. **No room: a named refusal.** When too few options may go, the add is refused with rule
   `agent-field-full` before anything is written (for `approve`: no approval comment). The
   text names the count, says why each option stays, and says what the owner can do: retire
   agents, or clear the `Agent` field of `Done` items.

   The same refusal comes when the listing is not the whole board. The item listing leaves
   out archived items ([Size limits](events.md#size-limits)), and an archived ticket can
   still carry an option. So the add compares the item count of the project
   (`items.totalCount`, which has the archived items) with the number of listed items. When
   the count is higher, the add cannot prove that an option is unused: it removes none, and
   the text says that the coordinator runs `prune`. `prune` reads every ticket by id (about
   one request for each ticket), so it sees the archived ones. An item of the last minutes
   that the listing does not have yet gives the same refusal; it ends when the listing has
   the item.
5. **`status` warns early.** From 90 options on, `status` prints a warning line, and
   `status --json` has `agent_options` with `count`, `limit` and `warning`.

The item listing lags for items added in the last minutes ([GitHub API notes](../github-api-notes.md)). An item that is so
new and carries the option of an agent that has left is not expected: `assign` refuses an
agent that is not active.

Derived states (computed, never written), from the age of the agent's `Heartbeat` field and
nothing else: `alive` (the last sign of life is at most 3 intervals old), `late` (older than 3
intervals) and `dead` (older than 5 intervals). The interval is the heartbeat interval of the
initiative file (default 10 minutes), so the defaults are 30 and 50 minutes. Only that value
judges an agent ([Heartbeat interval](#heartbeat-interval)). They are the
`heartbeat` and `dead` rows of the table of late work, which says who hears of them
([Stale work](events.md#stale-work), items 1 and 8).

The last sign of life is the `Heartbeat` value, capped at the `updatedAt` of the agent item (the
older of the two). The value is the writer's clock as text. `updatedAt` is GitHub's clock at the
time of the write. A writer whose clock runs ahead therefore cannot look alive for longer than
GitHub saw the item change. `updatedAt` is not used alone: any other write to the item (an owner
command, a `State` change) moves it and would hide a silent agent. A writer whose clock runs
behind looks older than it is; the margin of 3 intervals covers a skew of up to 30 minutes at
the default. An agent that never wrote a heartbeat is judged from the newer of its approval
and the last change of its item, and is never `dead` without a known age. There is no ping and
no pong: a message cannot prove more than a fresh heartbeat does, because the same poll writes
both ([Retired kinds](messages.md#retired-kinds)).

**A heartbeat means "can work", not "can poll".** A scheduled agent polls from a wrapper
(`crewboard wake`) and works in a wake command that starts its model. When the wake command
failed two times or more in a row (a login of the runtime that ended, a missing program), the
wrapper still polls, but its polls write no heartbeat (`poll --hold-heartbeat`). The next wake
command sends no heartbeat while it runs either. The agent then turns `late` and `dead` like a
host that is off: the coordinator assigns nothing to it, and its tickets go back to `Backlog`.
After each such failed wake, the wrapper writes this line to `Doing` of the agent item:
`wake failing: <n> in a row since <since>, last <last> exit <rc>`. `<n>` is the count of failed
wake commands in a row, `<since>` the time of the first of them, `<last>` the time of this one
(both UTC, for example `2026-12-17T13:53:00Z`), and `<rc>` the exit code. The reason of the
failure is in `wake.log` in the state dir of the agent. The first wake command that ends without
a failure writes one heartbeat at once, and the next poll without `--hold-heartbeat` writes the
normal `Doing` back (the key of the In Progress ticket, or `idle`). One failed wake command
changes nothing: it can be a limit of the model or a restart. The one message to the coordinator
at the third failed wake may write one more heartbeat.

### Views

`init` creates these views through the REST endpoint
`POST /orgs/{org}/projectsV2/{number}/views` (GraphQL cannot set the grouping). The
owner has no manual steps:

| View | Layout | Filter |
|---|---|---|
| Board | board by Status | `Kind:Work` |
| By Agent | board by Agent | `Kind:Work -Status:Done,Dropped` |
| Crew | table | `Kind:Agent` (columns include `Capabilities`) |
| Needs Owner | table | `label:needs-owner -Status:Done,Dropped` |

The three ticket views (Board, By Agent, Needs Owner) show the columns Title, Status, Agent
and Order. They sort by `Order`, ascending, through the `sort_by` parameter of the same
endpoint. The sort is the queue position of a ticket, so a column shows its tickets in the
order that `take` uses. A view that already exists is left alone: it keeps its columns and
its sort. To get them, delete the view and run `init` again. If the API refuses the column
list, `init` creates the view without the columns and without the sort. A view of an older
`init` filters `-Status:Done` only, so it shows Dropped tickets; edit its filter in the web UI,
or delete it and run `init` again.

### Boards of earlier builds

Release 0.6.0 is the first public release. `init` makes a board that has only the current
fields and options. crewboard does not move a board of an earlier private build; start a new
board ([upgrade guide](../../guides/upgrade.md)). It still reads such a board without a crash:
the Status option `Needs Human` reads as Blocked, the State `working` reads as `active`, and a
`Priority` field is ignored. It never writes these values.

A board that `init` of 0.6.x made has no Status option `Dropped`. Run `crewboard init` once
more: it adds the option and keeps the id of every other option. Until then `close --why` is
refused with `dropped-option-missing` and writes nothing.

### Status updates

The coordinator posts a project status update (`On track`, `At risk`, `Off track`, with
a short text) after each milestone and at least once a day while agents are active
(`createProjectV2StatusUpdate`). GitHub shows the token user as the creator, so the
first line of the text names the agent: `from=<agent name>`.

A headless coordinator posts the daily one itself when the owner sets `daily_digest: true`: the
tool writes it from the facts of a `tick`, with a health value by a fixed rule
([Headless coordinator](agents.md#headless-coordinator), 8a).

### Built-in project workflows

A new GitHub Project has built-in workflows, and all six are on by default: "Item
added to project", "Item closed", "Pull request linked to issue", "Pull request merged",
"Auto-close issue" and "Auto-add sub-issues to project". Several of them write `Status`.
crewboard treats `Status` as its own state, so such a workflow is a second writer behind
crewboard. Two cases:

- A PR body named a Blocked ticket with a closing keyword by accident. "Pull request linked
  to issue" then moved the ticket to In Progress. No agent worked on it.
- "Item closed" moved a ticket that waited for the owner to Done when a PR closed its issue. The coordinator
  had to reopen the issue and set the status again.

GitHub has no mutation that turns a workflow on or off or creates one. The only write is
`deleteProjectV2Workflow`, and it works on the built-ins: a deleted workflow stops acting (checked
live on 2026-10-25).

`init` deletes these four workflows, by name:

| Workflow | What it does behind crewboard |
|---|---|
| Item added to project | sets the Status of every new item |
| Item closed | sets the Status when an issue or PR closes |
| Pull request linked to issue | sets the Status of an issue when a PR body links it |
| Pull request merged | sets the Status when a PR merges |

Two built-ins stay on purpose:

- "Auto-add sub-issues to project" adds the sub-issues of a board item as new items. They have
  no `Kind`, no `Gate` and no signed info comment, so `status` does not list them. They are
  inert for crewboard, and with the four above gone nothing writes their `Status`.
- "Auto-close issue" writes no field and no item: it closes the issue when `Status` becomes
  Done. crewboard writes Done only for merged work, so a closed issue is the expected end
  state. A drop closes the issue itself, as "not planned"
  ([Close without a PR](tickets.md#close-without-a-pr)).

Other workflows exist only when the owner added them by hand: "Item reopened", "Code changes
requested", "Code review approved", "Auto-archive items" and "Auto-add to project". `doctor`
warns about them; crewboard does not delete them.

The delete step:

1. The command reads the workflows
   (`projectV2(number:){workflows(first:30){nodes{id number name enabled}}}` under `organization`
   or `user`, as the owner type of the board says). A workflow is one of the four when its name
   equals one of them, ignoring case and spacing. A workflow that is not there is already gone.
2. It calls `deleteProjectV2Workflow(input:{workflowId})` for each one, enabled or not, and
   prints `deleted project workflow: <name>` after each, then one summary line. The delete is
   one way: the API cannot create the workflow again, so the owner who wants one back adds it
   in the web UI.
3. `init` runs the step after the views, on a new and on an adopted project. If the read or a
   delete fails (a token without the permission), `init` fails at this step. The error names
   the manual fallback: open `<board URL>/workflows`, delete or switch off the four, run the
   command again. Earlier steps stay done, as for every step of `init`; a second run continues.
The guard: `agent selftest` and `doctor --board` read the workflows and print one warning per enabled
workflow that writes `Status`. For one of the four, the warning names `crewboard init`
as the fix. For any other writer, it names the page where the owner turns it off:
`<board URL>/workflows`. A board with none on gives no warning. If the query fails (a token
without the scope, an old token), they print one warning that crewboard could not check the
workflows. The command does not fail, and its exit does not change.

The watch marks a status change that GitHub automation made
([Status changes by GitHub automation](events.md#status-changes-by-github-automation)).

## Registry and lifecycle

### Registry issue

One issue per initiative, pinned, label `crew:registry`, title
"Crew registry - <initiative>". Join requests, approvals, role changes and departures
are comments there. This gives a complete, ordered audit trail of who was allowed to do
what, and when. When the issue is near the comment limit of GitHub, the owner moves the
registry to a next issue ([Registry chain](#registry-chain)); "the registry issue" then means
the current issue of the chain for a post, and every issue of the chain for a read.

A join request is read from any GitHub account; the account that wrote it is the account of
the agent ([Accounts](identity.md#accounts)). Every other comment of the registry counts only
from the owner (commands) or from the account of the agent (its signed markers). "Owner" here is
the root owner and every maintainer that the root owner added
([Maintainers](security-details.md#maintainers)). `init` locks
the conversation of the registry issue, so only collaborators of the repo can comment
(`registry lock: locked`). If the lock fails, `init` says so and the owner locks it by hand
(Lock conversation, on the issue page). On a public repo without the lock, any GitHub user can
post a join, and `approve` shows the account of each request.

### Registry chain

GitHub refuses a comment on an issue with 2500 comments. A registry issue that is full stops
`join`, `approve` and every other registry post. So the registry can go on in a next issue.

**The first issue.** `registry_issue` in `.crewboard.toml` is the first registry issue for ever.
It is an identity key ([Board config refresh](agents.md#board-config-refresh)): a move does not
change it, and an agent still refuses a config that names another registry issue. The protocol
version does not change.

**Two commands of the root owner make one link.**

- `/crew registry-next #<n> [at=<comment id>]` in a registry issue `P` is the next-command: the
  log goes on in the issue `<n>` of the main repo, and `P` is frozen. Without `at=` it is
  frozen at the comment of the command. With `at=` it is frozen at that comment id.
- `/crew registry-from #<P> [since=<comment id>]` in the issue `<n>` is the back pointer: this
  issue goes on the log of `P`. Without `since=` it counts from the comment of the command on.
  With `since=` it counts from that comment id on.

`<n>` and `<P>` are issue numbers above 0, with or without `#`. `<comment id>` is a number
above 0. Any other word after them makes the command malformed.

Both count only when all of this is true:

- The comment is of the root owner: the pinned user id (`owner_id`) when the board has one,
  else the login `owner_login`. A link command of a maintainer never counts, inside or outside
  its stretch. Each one is a registry note in `status`.
- The comment has no crew header.
- The comment was never edited, also not by its author.

Why the root owner only: the chain decides which comments are the registry log, and the
maintainer group comes from that log. A link of a maintainer would let the group decide about
its own source. The maintainer group is no input of the chain.

Why the edit rule: a comment id says when a comment was created, not when it got its text. An
earlier comment that is edited into a next-command would freeze the issue at that earlier
comment, and every later comment of the issue would stop counting. To correct a command, post
it again as a new comment.

**When a next-command counts.** Its target must hold a valid back pointer to the issue of the
next-command, and that back pointer must be older than the next-command (a smaller comment
id): the pointer exists first, as `crewboard registry-move` does it. A back pointer that comes
later never makes an old next-command count. A next-command takes the first valid back pointer
of its target that is older than it.

The back pointer sets the lower bound of the target: every comment of the target with a
smaller comment id counts for nothing. So a target that holds an old log (the registry of
another initiative of the same repo, an abandoned registry) brings nothing of it into this
board. A back pointer that names another issue than `P` is no back pointer for this link.

`at=` and `since=` are the repair forms. They restore the freeze and the lower bound of a link
whose command comment was deleted or edited:

- `at=` must be smaller than the id of its command comment, and not below the lower bound of
  its issue. Else the command does not count.
- `since=` above the id of its command comment is the same as none.
- A `since=` back pointer replaces every older back pointer of its issue to `P`. A next-command
  that is older than it does not count any more; the owner posts the next-command again.

**Which next-command wins.** The first next-command of an issue that counts. A next-command
after it is never read. These do not count, each with a registry note in `status` that says
why:

- one that is not of the root owner, and an edited one;
- one that names its own issue or an earlier issue of the chain (a cycle);
- one with an `at=` that is not allowed;
- one whose target holds no valid back pointer, or only a newer one;
- one whose target is not there (HTTP 404);
- every one after the first that counts.

A later next-command of the same issue is still looked at when an earlier one does not count.
A target that cannot be read for another reason (the network, an error of the server) is an
error of the whole read: an issue that cannot be read for a moment is never taken as an issue
that is not there. A read that returns a comment of another issue is an error too.

**Readers.** A reader starts at the first issue. An issue with a next-command that counts is
frozen: a comment of that issue with a comment id above the freeze counts for nothing (no
join, no owner command, no marker, no event). The reader then reads the next issue from its
lower bound on, in the same way. The registry log is the comments that count, of every issue
of the chain, replayed in the order of the comment ids. GitHub comment ids rise with time across
all issues, so the order is the order in time, and a trust span
([Trust at signing time](identity.md#trust-at-signing-time)) covers a comment by its id as
before. `status` shows what is not read as registry notes, and the chain in `--json`
(`registry.issues`):

- `registry #<n>: <k> comment(s) after the move to #<m> (comment <id>) are not read`;
- `registry #<n>: <k> comment(s) before its `/crew registry-from` (comment <id>) are not read`
  (with `since=`, the text names the `since=` id and the pointer comment);
- the number of `/crew` command comments before the lower bound of an issue, and after its
  freeze (with the issue to post them in);
- a note when the root owner moved a freeze: an earlier next-command to the same issue does
  not count any more, and the new one freezes the issue later. The note gives the number of
  comments that count now and the command with `at=` that restores the old freeze.

**Writers.** Every post to the registry goes to the last issue of the chain: joins, owner
commands, markers, late notes, reports and acks. An ack of an owner command of a frozen issue
is in the current issue and names the frozen issue in its `re`. `say` to any registry issue
of the chain posts in the current one. A command must read the registry before it posts
there; crewboard never takes the first issue as a fallback.

A move can come between the read of a command and its post. An owner command of the CLI
(`approve`, `pause`, `resume`, `stop`, `maintainer`, `agent profile set --agent`) reads the
chain again after its post:

- Its comment counts: done.
- Its comment is in an issue that is frozen before it: the CLI posts the same text once more
  in the issue that is current now, deletes the first comment (so no stale owner command
  stays in a frozen issue) and says so in one line. A second comment that does not count is
  an error that names both comments.
- The issue of its comment is not in the chain any more: an error that says so.
- The chain cannot be read again: a warning that names the comment, and the command goes on.
  So `maintainer remove` still writes `until=` into the add comment.

A signed post of an agent has no such second read: a message that races a move is not read,
and the agent sends it again.

**The move.** `crewboard registry-move` does the move. Only the root owner runs it
(`maintainer-needs-root-owner` for another token). The order:

1. It looks at every issue of the main repo with the label `crew:registry` that is not in the
   chain, open or closed, with any title (see "An issue that the chain does not reach" below).
2. It makes the next issue (label `crew:registry`, the same title).
3. It posts the back pointer `/crew registry-from #<current>` as the first comment there.
4. It locks the new issue.
5. It posts the next-command in the current issue, and reads the chain again: the chain must
   now end in the new issue.
6. Best effort, each with a report line: it writes "Moved: the registry goes on in #<n>.
   Comments here no longer count." as the first line of the body of the old issue (the title
   stays, because `init` finds the first issue by it), unpins the old issue and pins the new
   one.

A second run after a failure takes the issue of the first run: an open issue with the label
that holds the back pointer of the current issue and nothing else. When the first run stopped
before the back pointer, it is an open issue with the label and the title and no comment.
Below the warning count the command makes nothing; when the chain has a move already, it does
step 6 again (a run that stopped after step 5 left it undone). It closes nothing.

Two moves at once: the first next-command wins. The slower run reads the chain, sees that the
registry goes on in another issue, deletes its own next-command and stops with an error. The
error names its left-over issue: remove its label or close it.

**The reserve.** The next-command needs one free comment. The comment count is known, because
every read of the registry reads all comments of the current issue.

| Comments in the current issue | Effect |
|---|---|
| 2000 or more | `doctor`, `status` and `start` print one warning line with the count and the command. |
| 2480 or more | crewboard refuses every registry post but the next-command with `registry-full`. The text names the count and `crewboard registry-move`. |
| 2500 | The issue cannot take the next-command. `crewboard registry-move` is refused with `registry-full`: the owner deletes one obsolete comment of the issue by hand, then runs the command again. |

The reserve is a rule of crewboard, not of GitHub. An account with Write access can post
comments by hand or with another tool past 2480 and fill the issue. Then the last row
applies: delete one comment by hand, then move. In the reserve, move the registry first and
post a `stop` or a `pause` after it: the owner command is refused before the move.

The refusal of GitHub itself for a registry post (HTTP 403, "Commenting is disabled on issues
with more than 2500 comments") becomes the same refusal `registry-full`.

**The memory of the chain.** Each agent host remembers the chain that its last read reached, in
its state file (`registry_chain_seen`). The memory holds for each issue its lower bound and its
freeze: `{"issue": <n>, "from": <comment id>, "frozen_at": <comment id>}`. The current issue
has no `frozen_at`; it has `read_to`, the highest comment id of it that the host read as a part
of the log.

A read passes only when the chain is the remembered chain, or the remembered chain with a
move:

- Every frozen issue of the memory is in the chain at the same place, with the same lower
  bound and the same freeze.
- The current issue of the memory is in the chain at the same place, with the same lower
  bound. It may be frozen now, but not below `read_to`: a freeze below it would take comments
  back that the host read.

Anything else is refused with `registry-chain-cut`, and nothing is read: the part of the log
that the host does not see any more may hold a reject or a maintainer remove. A move updates
the memory, and a read without a memory stores the chain that it finds. A value that the
memory does not hold is not compared, and the next read stores it. So the earlier forms of the
key stay readable: a plain issue number, and `{issue, from}`.

The text of the refusal gives the repair with the numbers of the memory, all by the root
owner:

| What changed | The repair in the text |
|---|---|
| No next-command to the remembered issue `X` counts in `P` any more. | `/crew registry-next #X at=<freeze>` as a new comment in `P`. If the back pointer of `X` is gone too: `/crew registry-from #P since=<lower bound>` in `X` before that. If another next-command of `P` counts now: delete that comment first, because a next-command after the one that counts is never read. |
| `X` counts from another comment (its back pointer was deleted or edited and posted again). | `/crew registry-from #P since=<lower bound>` in `X`, then `/crew registry-next #X at=<freeze>` in `P`. No deletion is needed: the `since=` pointer replaces the older ones. |
| `P` is frozen at another comment. | Delete the next-command that counts now, then `/crew registry-next #X at=<freeze>` in `P`. |
| The current issue of the memory is frozen below a comment that the host read (`read_to`). | No repair by default. This is what a host sees that first read while the chain was cut: it read comments after the old freeze, and the right repair of the root owner restores that freeze. When the root owner set the freeze on purpose, the operator of this host removes the memory key. Only when the freeze is wrong, the root owner deletes the next-command and posts it again. |

A next-command of a repair needs one free comment in the old issue. When that issue is full
(2500 comments), the root owner deletes one obsolete comment of it first; the texts say so. A
memory in an earlier form does not hold the freeze: the text then gives the next-command
without `at=` and says that this host does not know the old freeze.

Each text also names the way out by hand: when the owner confirms that the chain of today is
right, the operator of the host removes the key `registry_chain_seen` from the state file that
the text names, then runs the command again. There is no command for this on purpose.

A save of the state file keeps the memory safe against a stale copy of the state:

- The file did not change since the copy was loaded: the memory of the copy is written.
- The file has no memory now, and it had one at the load: the operator removed the key. It
  stays removed, and the next read stores a chain.
- Another process wrote a memory meanwhile: the longer chain stays when one is the start of
  the other. Else the chain of the file stays. The chain of the file also stays when the copy
  freezes the current issue of the file below its `read_to`.

After a save, the copy holds the memory of the file, so a second save of the same copy writes
nothing older.

A command of the owner keeps no state file, so it has no memory: the owner reads the chain of
today and can repair it. `doctor`, `selftest` and `join` read without the memory too, also in
an agent dir. A new agent host and a host that lost its state file have no memory either. A crewboard older than the chain memory drops the key when it saves the state file.

**An issue that the chain does not reach.** `crewboard registry-move` looks at each issue with
the label `crew:registry` that is not in the chain and holds a valid back pointer to an issue
of the chain:

- It holds only the back pointer: it never held a part of the log (the left-over of a run that
  failed, or of a move that lost a race). An open one that points to the current issue is
  taken for the move. Any other is ignored.
- It holds more: it may be a registry issue that the chain lost, or an issue that never was in
  the chain. The move is refused with `registry-chain-cut` before it makes anything: a new
  issue next to a lost one would leave the log of the lost one out for ever. The text tells
  the owner to read the comments of the issue before any repair. If it was the registry, the
  owner repairs the chain (a host with the memory names the exact comments). If not, the owner
  removes the label. The move stays blocked while the issue has the label.

The check reads the back pointer, not the title and not the open state.

**Link commands typed by hand** are for a repair. `crewboard registry-move` makes a fresh issue
and posts both commands in the right order; prefer it.

**`init`.** The registry issue of `init` is the issue with the label and the title that has
the lowest number, in any state. A closed first issue stays the first issue, with a report
line: an open later issue of the chain as `registry_issue` would be read from its first
comment on, without its back pointer. `init` finds the issue by its title. An account with
Write access that edits the title of the first registry issue makes an `init` in a fresh
config dir take another issue or make a new one, as before the registry chain. The agents then
refuse the changed `registry_issue`, because it is an identity key.

**Versions.** A crewboard older than this rule does not follow the chain: it reads and posts in
the first issue only, and the readers of the chain ignore its posts after the move. Update
crewboard on every host before the move ([Upgrade](../../guides/upgrade.md)).

### Lifecycle

```
            join                  owner: /crew approve
 (none) ─────────► requested ───────────────────────────► approved
                                                        start │   │ stop
                                                              ▼   ▼
                                              ┌────────► active  left
                                              │             │
                                         resume│       pause │
                                              │             ▼
                                              └──────── paused
                                active / paused ──stop──► draining ──► left
                     any running state ──(heartbeat older than 3 intervals)──► late ──(older than 5)──► dead
 owner: /crew reject, in any state: rejected in the registry; the item State stays
```

| Transition | Who | Effect |
|---|---|---|
| `join` | agent | Creates the agent item (`State = requested`) with Key, Host, Runtime and the detected facts ([Facts](profiles.md#facts)). Posts a signed join request in the registry issue. A re-join into a config dir that already holds the agent config replaces only the keys that `join` owns (`name`, `runtime`, `host`, `item_id`, `board_sha`, `board`, `tools`) and keeps every other key (`headless`, `[loop]`, `insecure_one_account` of the agent config, and any other). The write is atomic (temp file, rename) and keeps `headless` as the first line. A join for another agent name than the one in the file is refused with rule `one-agent-per-config`; the name is read from the file, even if the file does not load. |
| `/crew approve <name> [role=dev\|coordinator] [key=<fingerprint>] [item=<id>] [login=<account>]` | owner, as an owner comment in the registry issue | crewboard sets `State = approved`, sets Role, adds the name as an option of the `Agent` field. Key and account are frozen. `crewboard approve` writes `key=`, `item=` and `login=`; an approval without `login=` binds the account of the join. On a board with `crew_login` a join of the owner's account is not approved (`approve-owner-account`). |
| `/crew reject <name>` | owner, as an owner comment in the registry issue | The registry marks the agent rejected. Its trust ends: crewboard no longer delivers its messages (security event `unknown-sender`, see [Signature](messages.md#signature)), `approve` refuses it (`agent-rejected`), and a later join or approval of that name is ignored. crewboard does not change the item `State`. `status` shows the agent as `REJECTED` (text) and `"rejected": true` (`--json`); the text counts it in the line `gone:` when nothing about it needs a person ([Agents that are gone](cli.md#status-agents-that-are-gone)). |
| `/crew maintainer add <login> id=<user id>`, `/crew maintainer remove <login> id=<user id>` | root owner only, as an owner comment in the registry issue | The add puts a person into the maintainer group. The remove ends the power of the person at the time of the comment. Only a comment of the root owner that nobody else edited counts; the same comment of anybody else is a registry note. `crewboard maintainer add` reads the user id and posts it. `crewboard maintainer remove` copies the pinned id into the remove comment and appends `until=<time of the remove>` to the add comment; only `maintainer remove` writes `until=` ([Maintainers](security-details.md#maintainers)). The item fields do not change. |
| `/crew registry-next #<n> [at=<comment id>]`, `/crew registry-from #<prev> [since=<comment id>]` | root owner only, as owner comments: the first in the current registry issue, the second in the next one | The registry log goes on in the issue `<n>` of the main repo, from its lower bound on, and the current issue is frozen ([Registry chain](#registry-chain)). `crewboard registry-move` makes the issue and posts both. No item field changes. |
| `start` | agent | `approved` or `paused` -> `active`. Starts heartbeats. |
| take a ticket | agent (dev) | Writes no State. The agent must be `active`: `agent-paused` for a paused agent, `agent-not-active` for every other State (the message names `crewboard start`). Doing = ticket. Refused with `take-agent-busy` while another ticket of the agent is In Progress, whatever the State is ([Status flow and writers](tickets.md#status-flow-and-writers)). |
| `done` / `block` / `ask` | agent (dev) | Write no State. Doing is set to `idle` only when the agent has no other In Progress ticket. `Doing` is a display text. |
| `pause` | agent or owner (`/crew pause <name>`) | Finishes the current step, takes no new tickets. The coordinator assigns nothing to it. |
| `resume` | agent or owner | `paused` -> `active`. |
| `stop` | agent or owner | `active` or `paused`: `draining`; open tickets go back to `Backlog` (no agent, so `assign` again) with a comment; then `left`. From `approved` (the agent never started): `left` at once. A `requested` agent cannot stop: the owner rejects it (`/crew reject`). The stop is in the registry log: the owner's `/crew stop <name>`, or the agent's own signed `info` `<name> is stopping (draining). ...` that it posts when it starts to drain. The coordinator returns the tickets of an agent that the log stops, not of a `State = draining` alone. At `left` the agent first posts a signed `info` to the coordinator in the registry issue with the lines `<name> left` and `lifecycle: left`. That marker ends the trust span of the agent ([Trust at signing time](identity.md#trust-at-signing-time)). `draining` and `/crew stop` do not end it: a draining agent speaks until its marker. An agent leaves only when the log stops it; a `State = draining` alone does not make it leave. |
| `stop --agent <name> --force` | coordinator or owner | For an agent that cannot drain (a lost host or key): no draining, no marker. The coordinator returns the open tickets of the agent as a derived `reassign` does (to `Backlog`, one signed notice each), writes `State = left` and `Doing = left` on the agent item, and posts one signed `info` to the owner. The coordinator is not the owner, so it does not stop the agent in the log: the agent's span stays open and it may still speak (a dead agent does not). The owner (an account with no signing identity) posts the owner command `/crew stop <name>` in the registry issue and writes `State = left` and `Doing = left` as the mirror; the coordinator's next cycle returns the tickets, because the log stops the agent. The owner's forced stop also works on an agent that is `left` on the board without a stop in the log (a hand edit, the coordinator's forced stop): it records the stop. A running agent whose State is `left` and that the log stops ends its loop. Refused: a dev agent as the caller (`stop-force-needs-coordinator`), the caller itself (`stop-force-self`), the coordinator as the target (`stop-force-not-dev`), an agent that the log ended, or that is `left` with nothing more to do (`stop-force-already-left`), and a `requested` one (`stop-force-not-running`). The key stays valid, because only the agent's marker and the owner's reject end a span: the owner revokes it with `/crew reject <name>`. |
| `late` / `dead` | derived | The coordinator sends nothing to a late agent; `assign` refuses it. A dead agent's tickets go back to `Backlog`, and the coordinator reports it, naming the open PR that the agent left ([Work that an earlier agent left](tickets.md#work-that-an-earlier-agent-left)). A paused agent that holds Ready tickets is a warning: `status` shows a `!` line, and the coordinator cycle gives one `agent-paused-ready` event per change of the set (nothing starts those tickets until the agent resumes; `late: take` is off by default). Who else hears is in the table of late work ([Stale work](events.md#stale-work), item 8): the owner hears of a dead agent and of a late coordinator. |
| `failing` | derived | The `Doing` field of a running agent holds a `wake failing:` line that counts: its scheduled wakes fail ([Failing wakes](../../guides/liveness.md#failing-wakes)). `status` shows it, `status --check` names `agent-wake-failing`, `assign` refuses it with `agent-wake-failing`, and the coordinator gets one `agent-wake-failing` event per streak. Dead wins over failing. |

**Busy.** An agent is busy when a ticket that is In Progress is assigned to it. The board says
so, not the agent State: `status` shows `busy <key>` next to the State and `status --json` gives
`in_progress` in the agent object. An agent State `working` is never written. The legacy
value on an old board reads as `active`.

Level: approval is *loud*. crewboard refuses any message from an agent that is not
`approved`, and refuses a role that no owner comment granted.

### Coordinator role

- Exactly one coordinator per initiative. crewboard refuses a second one (*loud*).
- Any agent can be the coordinator, but only by an owner comment
  `/crew approve <name> role=coordinator` or `/crew role <name> coordinator`.
- Handover: the owner sets the old coordinator to dev (`/crew role <old> dev`) and then the
  new one to coordinator (`/crew role <new> coordinator`), or the old one leaves with `stop`.
  The two owner comments in the registry issue are the handover record. What the old
  coordinator signed before keeps the coordinator role
  ([Trust at signing time](identity.md#trust-at-signing-time)): its tickets, its answers and
  its split notes still count. A coordinator that has left no longer blocks a new one.
- The coordinator does not write code. It does not take tickets, and crewboard refuses
  `take` for the coordinator (*loud*). It does not push to code branches (*stated*).

### Item ids are the source of truth

The item list of a board is only eventually consistent. Items added in bulk can be
missing from `items()` for minutes, while each item can always be read by its
id ([GitHub API notes](../github-api-notes.md)). A missing item must never look like "nothing changed" or "not
registered". Therefore:

1. The signed join comment of an agent contains the id of its agent item.
2. When the coordinator adds a ticket to the board, it posts a signed `kind=info`
   comment in the ticket with the item id.
3. crewboard reads known items only by id (`nodes(ids:)`). It uses `items()` only to
   discover items that were added by hand (for example by the owner in the web UI).
4. `status` lists items that are known by id but missing from `items()`, so the lag is
   visible and not silent.

A deleted or inaccessible agent item is different from listing lag. A node-resolution
error for one id does not discard the other agent items. If the registry log ended that
agent (a signed `lifecycle: left` marker or the owner's `/crew reject`), reads continue.
`status` reports its name and missing item id in `registry_notes` and lists the id in
`unreadable_item_ids`. Past trust spans still come from the registry alone.
For an approved agent whose span is open, reads refuse with `agent-item-missing` (exit 2),
not a transient network error. The refusal names the agent, item id and owner recovery.
An item `State = left` or a stop without an end marker is not enough.
The owner can retire a deleted identity with a new `/crew reject <name>` comment on the
registry issue, then join and approve a new name. This needs no read or write of the
deleted item. See [Recover a deleted agent item](../../guides/registry.md#recover-a-deleted-agent-item).

## Authority

Each initiative has an `AUTHORITY.md` in its main repo (path in the board config). It
has machine-readable front matter and free text for the owner. The front matter has two
blocks. Enforced keys are code: crewboard reads them and refuses what they forbid. Advice
keys are not read by crewboard; the models read them as the owner's rules.

```yaml
---
# ENFORCED: crewboard reads these keys and refuses what they forbid
initiative: payments-v2
owner: owner-login                  # deprecated: owner_login of .crewboard.toml is the one source
coordinator_may_create_tickets: true
coordinator_may_split_tickets: true
coordinator_may_merge: false        # true only if the owner allows it
dev_may_open_prs: true
dev_branch_prefix: crew/
protected: [main]
# protected_paths: [tests/**, scripts/ci-*.sh]  # optional: more paths that only the owner merges
# ci_ignore: [deploy-preview]       # optional: CI jobs that crewboard does not count
# ci_mode: local                    # optional: ci (default) or local; see ci.md, Local run
# checks:                           # optional, with ci_mode local: see ci.md, Checks that the tool runs
#   - tests: make test
# check_env: [APP_TEST_DATA]        # optional: more variables of the host that a check gets
# check_timeout: 1h                 # optional: the time limit of one check
# check_passes: 3                   # optional: each check must pass 3 times in a row; a pass then a fail is flaky
# check_isolation: sandbox          # optional: each check runs in a sandbox of the OS (Linux: Landlock, macOS: sandbox-exec)
# check_network: true               # optional, with sandbox: the check may use the network
# check_read: [~/.cargo]            # optional, with sandbox: more paths that a check may read
# daily_digest: true                # optional: one project status update per day by the headless tick
# max_rounds: 3                     # optional: after 3 failed verifies a ticket goes to the owner
# owner_wait_days: 3                # optional: status and the daily digest name a question to the owner open this many days
# max_writes_per_wake: 40           # optional: the board writes of a dev agent in one scheduled wake, see agents.md
# unattended_coordinator: verify    # optional: off (default), verify or verify-and-merge (also merges a prose Gate after a passing verify); the judgments of a headless config dir, see agents.md
# unattended_budget: 10             # optional: the verdicts per UTC day of the unattended coordinator
# former_repos:                     # optional: after a repo transfer or rename, see messages.md
#   - { name: old-owner/old-repo, until: 2026-11-01T12:00:00Z }
# rules:                            # optional, information only: a rule against a repeated fault, see below
#   - tag: formatter
#     since: 2026-11-20
#     review: 2026-12-20
#     evidence: "#41, #44, #47"
#     retire_when: "no formatter fail in 30 days"
#     rule: "checks: fmt in every Gate"
# ADVICE: crewboard does not read these keys; the models read them as the owner's rules
needs_owner: [release, credentials, delete, new-scope, new-repo]
---
```

crewboard reads it at each `start` and refuses commands that it forbids (*loud*). The
free text describes the scope in words for the models (*stated*). `start` prints the list of
the enforced keys, the keys that it reads as information only (`rules`,
`authority::INFORMATION_KEYS`) and the advice keys.

**Enforced keys** (`authority::ENFORCED_KEYS`):

| Key | The command that it limits |
|---|---|
| `initiative`, `owner` | `start`: the owner must be the owner of the board config (`authority-owner-mismatch`). `owner:` is deprecated: `owner_login` in the board file is the one source (see below) |
| `coordinator_may_create_tickets` | `assign` of an issue that is not on the board (`authority-no-ticket-creation`) |
| `coordinator_may_split_tickets` | `ticket split` (`authority-split-not-allowed`) |
| `coordinator_may_merge` | `merge`, `tick` (`authority-merge-not-allowed`) |
| `dev_may_open_prs` | `done` (`authority-no-prs`) |
| `dev_branch_prefix` | `done`: the branch of the PR |
| `protected` | `done`: a PR from a protected branch is no evidence (`evidence-branch-protected`) |
| `protected_paths` | `verify` PASS, `close --verified`, `merge`, `tick`: more paths that only the owner merges, added to the built-in seven (`protected-path-owner-merge`); see below |
| `ci_ignore`, `ci_mode` | the CI judgement of `done`, `verify` and `merge` ([CI](ci.md)) |
| `daily_digest` | `tick`: one project status update per day, written by the tool ([Headless coordinator](agents.md#headless-coordinator), 8a) |
| `max_rounds` | `verify`, `tick`: the round limit. The failed `verify` that spends the last round moves the ticket to Blocked with a question to the owner ([Round limit](tickets.md#round-limit)). A whole number from 1; no key means no limit; `max_rounds: 0` is `authority-bad-front-matter` |
| `owner_wait_days` | No command: a warning only. `status` and the daily digest of `tick` have one line `Owner answers overdue (<N> days or more): <n> tickets: #12 (5 days), #40 (3 days)` (at most 10 tickets, then `and <n> more`; on a board with more than one repo a ticket is `owner/repo#n`). A ticket waits for the owner while its board Status reads as Blocked or Review (the legacy `Needs Human` reads as Blocked), its issue is open, and it has an open question to the owner ([Status flow and writers](tickets.md#status-flow-and-writers)); the wait starts at the signed `ts` of that question and counts whole days. It writes nothing, changes no Status and does not change the health value of the digest: the wait is the owner's queue, not a fault of an agent. A whole number from 1; no key means 3; any other value is `authority-bad-front-matter`, and `status` then names the problem in a `! owner_wait_days:` line and uses 3 |
| `max_writes_per_wake` | Every crewboard command that writes, in the model wake of a dev agent (plain `gh` and `git` calls are outside it): at the cap the next command is refused with `wake-write-cap` before its first write; one `ask` per wake on a ticket assigned to the agent still goes out ([Write cap per wake](agents.md#write-cap-per-wake)). A whole number from 1; no key means no cap; `max_writes_per_wake: 0` is `authority-bad-front-matter` |
| `unattended_coordinator` | In a headless config dir: `verify` of a Gate that is not `ci`, `verify --fail`, `say --kind answer`, `unblock`, `assign --to` and `ask` are refused with `unattended-off` unless the value is `verify` or `verify-and-merge`. `tick`: the judgment list and the verdict count in its output ([Unattended coordinator](agents.md#unattended-coordinator)). `off` is the default; any other value is `authority-bad-front-matter`. `verify-and-merge` does what `verify` does, and the headless `tick` and `merge` also merge a ticket whose Gate is prose after a passing verify result of the unattended coordinator for the head of its latest `done` (a verify of an attended coordinator leads to no headless merge); every other check of the merge stays ([The merge mode](agents.md#the-merge-mode)). `verify` and `off` merge no such ticket. The key changes nothing in an interactive config dir |
| `unattended_budget` | The verdicts per UTC day of the unattended coordinator: one more is refused with `unattended-budget` (the limits of 2 verdicts per ticket, 30 messages and 5 questions to the owner per day are fixed). `tick` prints the budget in the line of the verdict count. A whole number from 1 to 50; no key means 10; any other value is `authority-bad-front-matter` |
| `check_timeout` | `verify --run-check`: the time limit of one check (`90s`, `30m`, `2h`; default one hour) |
| `check_passes` | `verify --run-check`, `done --run-check`, `check`, `tick`: each check must pass this many times in a row on the tested commit; a pass and then a fail is a fail marked flaky ([A check that must pass more than once](ci.md#a-check-that-must-pass-more-than-once)). A whole number from 1 to 10; no key means 1; any other value is `authority-bad-front-matter` |
| `check_isolation` | `verify --run-check`, `done --run-check`, `check`, `tick`: `none` (no key) runs a check as the host user; `sandbox` runs it under the sandbox of the OS (Linux: Landlock; macOS: Seatbelt through /usr/bin/sandbox-exec), and a host that cannot give it refuses with `check-not-run` and runs nothing ([sandboxed checks](../proposals/sandboxed-checks.md)). `container` and any other value are `authority-bad-front-matter` |
| `check_network` | With `check_isolation: sandbox`: `true` lets a check use IP sockets (TCP and UDP); no key means `false` (no IP socket). A Unix socket is never allowed on Linux, and on macOS only below the work tree and the temp dir of the check. Any other value is `authority-bad-front-matter` |
| `check_read` | With `check_isolation: sandbox`: more paths that a check may read and run, absolute or from `~/`. `/`, `~`, `..`, and a path in or (from `~/`) above `.ssh`, `.gnupg`, `.config/crewboard`, `.local/state/crewboard` or `.config/gh` are `authority-bad-front-matter`; an absolute path that holds such a dir on the host is `check-not-run` |
| `check_env` | `verify --run-check`: the names of more environment variables that a check gets ([Checks that the tool runs](ci.md#checks-that-the-tool-runs)) |
| `checks` | `verify --run-check`: the named commands that the tool runs itself on a clean checkout of the PR head ([Checks that the tool runs](ci.md#checks-that-the-tool-runs)) |
| `former_repos` | which messages verify after a repo transfer or rename: earlier names with an exclusive cutoff ([Repository moves](messages.md#repository-moves)) |
| `rules` | No command: information only. crewboard enforces nothing from it, and it grants nothing. `retro` reads it for its section [Rules](retro.md#rules). A block list of entries; each entry has the six keys `tag` (a review tag: lower-case letters, digits and `-`, at most 24; or `check-` and the name of a check of `checks`, the tag that a failed check of the tool gets, at most 32 bytes after `check-`), `since` and `review` (UTC days `YYYY-MM-DD`; `review` not before `since`), `evidence`, `retire_when` and `rule` (one line each, printable, at most 200 bytes; a text with `#` goes in quotes). At most 50 entries, one per tag. A missing, unknown or doubled key and every other bad value are `authority-bad-front-matter`. It is in this list because crewboard reads it; `start` names it apart, as `read, information only` ([From a repeated fault to a rule](../../guides/lessons.md)). An older crewboard refuses a front matter with `rules:` (`authority-bad-front-matter`), and then every command that reads `AUTHORITY.md` stops on that host, and it reads no `former_repos` and no `unattended_coordinator`: update every host first, then add `rules:`. |

**Advice keys** (`authority::ADVICE_KEYS`): `needs_owner`. Its words (`release`, `credentials`,
`delete`, `new-scope`, `new-repo`) tell the models what to ask the owner first. crewboard does
not read them. The one exception: `merge` in `needs_owner` still refuses
`merge` (rule `authority-needs-owner`, deprecated; `start` warns). Set
`coordinator_may_merge: false` instead.

**Always owner-only, in code.** A PR that changes a protected path is merged by the owner only,
whatever the keys say. Seven paths are built in: `AUTHORITY.md` (the path in the board config),
`.crewboard.toml`, `.github/workflows/**`, `.github/actions/**` and the three CODEOWNERS files
that GitHub reads: `.github/CODEOWNERS`, `CODEOWNERS` and `docs/CODEOWNERS`. The
built-in list is a constant: no key removes a path from it, because a key in a file that a PR
can change would not protect that file. A verify PASS, `close --verified` and `merge`
(so also `tick`) check the current file list of the PR and refuse with
`protected-path-owner-merge`; a PR with more than 1000 files is refused too (crewboard cannot
prove that none is protected). A PR whose base is not the default branch is also judged by the
files that differ between the default branch and its head, so a base branch cannot hide a
protected file ([The files of a PR](tickets.md#the-files-of-a-pr)). The owner reviews and merges such a PR by hand, then the
coordinator runs `crewboard close <n>`. Also owner-only, always: approving agents,
setting the coordinator, rulings on a question to the owner.

**More protected paths: `protected_paths`.** The key adds path globs to the built-in seven, for
example the test configuration or the CI scripts that a `Gate: ci` ticket depends on.
It can only add: an entry never removes a built-in path, and an empty list changes nothing.
A glob is relative to the repo root: `*` matches inside a name, `**` across directories, `?`
one character, and a trailing `/` means the directory and everything below it. The match
ignores ASCII letter case and a leading `./`, and a rename out of a matching path counts, as
for the built-in paths. The file is read from the default branch, and a PR that changes it is
protected itself, so the key cannot be loosened by a PR. The refusal is the same rule
(`protected-path-owner-merge`); its text names the paths of the PR and, when the key is set,
the key and its entries. The `done` of such a PR carries `protected-paths: <paths>`, so the
headless `tick` leaves it for the owner. A bad entry (empty, with a leading `/`, a `\`, or a
`..` part) is refused when the file is read: `authority-bad-front-matter` names the key and the
entry (`protected_paths: '/etc/x' is not a relative path glob`). `start` prints the entries.

**Branch protection is set by `init` and only checked afterwards.** Every agent account has Write
on the repo, and AUTHORITY.md and `.crewboard.toml` are read from the default branch. Without a
rule that requires a pull request, an agent can push a change of either file with no review.

`init` creates the rule for the main repo (the owner token is admin), after the pull request
step. It first looks for a rule: `GET repos/{r}/branches/{b}` with `protected` true,
`GET repos/{r}/rules/branches/{b}` with a rule, or `GET repos/{r}/rulesets` with the name
`crewboard: default branch`. If one exists, it leaves it and prints a line. If none exists, it
sends `POST repos/{r}/rulesets`: target `branch`, include `~DEFAULT_BRANCH`, enforcement
`active`, the rules `deletion`, `non_fast_forward` and `pull_request` with 0 required approvals
(an author cannot approve their own pull request), no status check (crewboard does not know the
job names), and one bypass actor, the repository role Admin with mode `pull_request`. A refusal
(no admin, no rulesets on the plan) is one line `branch rule: not created ... (HTTP s: message)
Fix: ...`; `init` goes on and the exit code stays 0. `--no-branch-rule` skips the step. A
ruleset replaces classic branch protection here because one request sets all rules and
`~DEFAULT_BRANCH` follows a rename.

`start` and `doctor --board` read the default branch of the main repo (up to three requests, once
per run: `GET repos/{r}` for its name, `GET repos/{r}/branches/{b}` for `protected`, which is
true for a classic rule and for a ruleset alike, and, when `protected` is false,
`GET repos/{r}/rules/branches/{b}`, because a ruleset can apply while `protected` says false) and print one line. Nothing protecting the branch is one
warning line with the fix: a rule that requires a pull request, with owner or CODEOWNERS review
for the protected paths. A protected branch gives an information line (the token cannot read
whether the rule requires a pull request), and a branch that cannot be read gives `unknown`.
The check never warns on a guess, never changes the exit code and never refuses a command.

**A headless merge reviews no diff.** `doctor --setup` prints one warning line when the agent
config has `headless = true` and `protected_paths` in AUTHORITY.md is empty: "Gate: ci tickets
merge without a diff review; list the files that define your CI and tests in protected_paths".
The config key is the only signal of a headless coordinator that a host has; another host's
config is not visible. The warning never changes the exit code.

### Contradicting keys in AUTHORITY.md

Some keys can contradict each other. A file can have `coordinator_may_merge: true` and `merge` in
`needs_owner`; `start` printed `coordinator merges: no` and did not say why. `merge` in `needs_owner`
is deprecated and still wins: the file is
obeyed as written, so an old file does not loosen. crewboard still obeys the file, and warns:

- every command that re-reads AUTHORITY.md prints the warning to stderr, once per run;
- `start` and `agent selftest` add it to the selftest line;
- `start` prints a warning for every `merge` entry of `needs_owner`, also without the flag.

The warning names both keys, the winner and the effective rule (needs_owner wins; the coordinator
may NOT merge; nothing is loosened). Today there is one such pair: `coordinator_may_merge`
with `merge` in `needs_owner`. Not built: a later release may make `start` refuse a file with
this pair (rule `authority-contradicting-keys`), because removing the `needs_owner` refusal would
loosen the file silently.

### `owner:` and `owner_login`

Two files name the owner: `owner:` in AUTHORITY.md and `owner_login` in `.crewboard.toml`. Every
trust decision (owner comments, an agent's account must differ from the owner's) reads `owner_id`
of `.crewboard.toml` when it is set, else `owner_login`.
`owner:` can only agree with it, because `start` refuses a different login
(`authority-owner-mismatch`, unchanged). Therefore `owner_login` is the one source:

- `start` and `doctor --setup` print a note when the file still has `owner:` (it is not needed);
- a file without `owner:` is valid and gets no warning;
- `close` after an owner merge reads `owner_login` only (it read `owner:` first before; the two
  were equal for any crew that passed `start`, so no outcome changes);
- a later release ignores `owner:` without a note. The owner removes the line in the next
  AUTHORITY.md pull request (crewboard cannot edit a protected path).
