# Troubleshooting

Read this when a command fails or a crew stops after the first day. Each entry has the symptom,
the cause and what to run. The failures of a first setup are in
[First-day failures](../getting-started.md#first-day-failures).

## Start here

The exit code says which kind of failure it is ([Exit codes](../reference/exit-codes.md)):

| Exit code | Meaning | What to do first |
|---|---|---|
| 2 | A rule refused the command. | Read the line `refused [rule=<id>]`: it names the fix. Every id: [refusal ids](../reference/refusals.md). |
| 3 | GitHub or the network failed. | Wait some minutes and run the command again. See [A rate limit](#a-rate-limit) and [GitHub fails in the middle of a command](#github-fails-in-the-middle-of-a-command). |
| 4 | The config, the key or the token is wrong. | Do not retry. Read the text, repair the cause, then run the command again. |
| 64 | The command line is wrong. | Run `crewboard <command> --help`. |

Three commands show the state of a crew. They only read:

```sh
crewboard status                                   # the board, the agents of the crew now, their liveness
crewboard agent exec --agent-dir <agent-dir> -- crewboard doctor --setup --work-dir <work-dir>
crewboard wake status --agent-dir <agent-dir>      # the wake unit and its last run
```

`crewboard status --check` prints only the problems and exits 2 when the crew needs a person.
Run it from a cron job or a scheduled workflow ([Health check](owner.md#health-check)).

`crewboard status` counts the agents that are gone (left with `crewboard stop`, or rejected) in
one line `gone: <n> agents (...)`. You look for such an agent, for its registry note or for
its old `unknown-sender` events: `crewboard status --all` lists them
([the rule](../design/spec/cli.md#status-agents-that-are-gone)).

`crewboard status` also counts the security events older than 14 days and the tickets that
ended more than 14 days ago, in one line each. Of the last 14 days it lists the 20 newest
events and the 20 newest ended tickets, and counts the others (`and <n> more ...`). You look
for one of them: `crewboard status --all` lists each one, and `crewboard status --json`
always has all of them
([the rule](../design/spec/cli.md#status-old-events-and-ended-tickets)).

## GitHub and the network

### A rate limit

**Symptom.** A command prints a line like this on standard error and goes on:

```text
crewboard: GitHub secondary rate limit (HTTP 403): waiting 61 s, wait 1 of 3
```

Or it ends with exit 3 and a text that has `rate limited; retry after 60 s (secondary rate limit)`.

**Cause.** GitHub limits the requests of an account. One call waits for a limit at most 3
times, and only when the wait is at most 61 s. A limit that names a longer wait, or a fourth
limit answer, ends the command with exit 3.

**What to do.** Do nothing while the wait line shows. After an exit 3, wait the seconds that the
text names, then run the same command again: a limit answer means that GitHub did not apply the
request. `crewboard monitor` waits by itself and sends no request before the limit ends.
`crewboard watch` returns 3 at once for a rate limit. Details:
[GitHub API notes](../design/github-api-notes.md).

### `list too long: comments of <repo>`

**Symptom.** Up to release 0.27.0, `crewboard status` ended with exit 3 and this text on a
repo with more than 5000 issue comments. `audit` and `retro` without `--since` ended in the
same way:

```text
list too long: comments of <owner>/<repo> have more than 50 pages
```

**Cause.** These commands read the whole comment feed of each repo of the initiative. One
list read follows at most 50 pages of 100 comments. The old releases treated a longer feed as
an error. A repeat gave the same answer, because a repo does not get shorter.

**What to do.** Update crewboard on every machine. A newer release reads a long feed in
windows of 50 pages and judges every comment. Such a `status` costs one request for each 100
comments of the repo.

One feed read has an upper bound: 400 pages, about 40000 comments. Past it the text is:

```text
list too long: comments of <owner>/<repo>: more than 400 pages (40000 comments) changed since <time>, and one feed read stops there. ...
```

`poll`, `watch`, `monitor` and `resume` read from the cursor of the agent, so the crew goes
on. `retro --since 30d` reads from a time. Up to release 0.27.1, `status` and `audit` had no
way around this bound. Now they read the whole feed up to 2500 pages (about 250000 comments),
and `status` keeps a copy of it.

The text `more than 50 pages of comments changed in the two seconds up to <time>` means that
a window cannot move forward: more than 5000 comments have the same change time. This does not
occur in normal use.

### `list too long: items of the board`

**Symptom.** `status`, `tick`, `prune`, `approve` or `doctor --readiness` ends with exit 3
and this text.

**Cause.** The board has more than 10000 items that are not archived. One item listing
follows at most 100 pages of 100 items. `tick` reads the listing at its first run of a UTC
day. On such a board that run fails, and each later `tick` tries the whole read again. A
`tick` that reads no listing ends with `list too long: issues of <repo> have more than 50
pages` when one repo has more than 5000 open `crew:work` issues.

**What to do.** On the board, archive by hand the items of tickets that ended (Status Done
or Dropped, or the issue closed). The listing leaves out archived items, and crewboard still
reads them by id. Then run the command again. Do not archive the item of an open ticket or of
an agent, and do not turn on the workflow "Auto-archive items" for this: it can archive an item
of a ticket in work. The details and all bounds:
[Size limits](../design/spec/events.md#size-limits).

### `the board item <id> is archived`

**Symptom.** A ticket command (`merge`, `take`, `done`, `block`, `ask`, `close`, `assign`,
`reassign`, `verify --fail`) ends with exit 2 and `refused [rule=item-archived]: the board item
<id> of <ticket> is archived`. Nothing was merged, posted or written.

Or another command ends with exit 3 and `GitHub GraphQL error: the board item <id> is
archived, so GitHub refuses the write of its field <field> ("The item is archived and cannot
be updated")`.

Or `status` marks a ticket or an agent with `... is archived`, and `status --check` exits 2
with a problem `ticket-item-archived` or `agent-item-archived`.

Or the output of `tick` has a line `archived item: <ticket>: the board item <id> is archived`,
and the registry issue has a note to the owner with `event=archived-item:<id>`.

**Cause.** Somebody archived the board item of an open ticket or of an agent. GitHub refuses
every field write to an archived item, and the item listing leaves it out, so `tick` does not
verify or merge such a ticket. `tick` names a ticket that its config dir has seen before.
On a board with more than 100 listed items, each `tick` after the first one of a UTC day
also finds the other tickets by their issues. `status --check` finds every one at any time.

**What to do.** The owner opens the project, the menu, "Archived items", and restores the
item. Then run the command again.

### `status` is slow, or prints `reading the comment feed of <repo>`

**Symptom.** `crewboard status` takes a minute or more on an old repo, and prints lines like
this to standard error:

```text
reading the comment feed of <owner>/<repo>: 5000 comments so far
```

**Cause.** This call reads every comment of the repo: one request for each 100 comments. That
is the first `status` in this config dir, the first one 24 hours after the last full read,
each `status --full`, each `status --check` and each `audit` without `--recent-only`. Every
other `status` reads only the changes and says so in its `feed:` line
([The local copy of the feed](../design/spec/events.md#the-local-copy-of-the-feed)).

**What to do.** Nothing: the next `status` is fast. For a job that runs `status --check` often
on a large repo, plan one request for each 100 comments for each run.

### `request budget: the read of the comment feed of <repo> stopped`

**Symptom.** `status --full`, `status --check`, `audit`, or the first `status` of a day ends
with exit 3 and this text.

**Cause.** The command reads every comment of a large repo, and the account has fewer than
500 REST requests left in this hour. The read stopped, so that `watch`, `tick` and `verify`
of the same account still work. Nothing was changed.

**What to do.** Run the command again after the time that the text names. If it comes often,
run `status --check` and `audit` less often, or with an account of their own.

### `status` counts a comment that was deleted

**Symptom.** You deleted a comment (for example a foreign comment), and `status` still counts
it. The `feed:` line says `feed: cached; last full read <time>`.

**Cause.** GitHub does not tell a reader of changes that a comment was deleted. The local copy
of the feed has the comment until the next full read.

**What to do.** Run `crewboard status --full`. `status --check` and `audit` always read in
full.

### `status` says `the local copy was not usable`

**Symptom.** The `feed:` line of `status` ends with
`(<owner>/<repo>: the local copy was not usable: <reason>)`.

**Cause.** The file `<config-dir>/state/feed/<owner>.<repo>.json` is damaged, has the format
of another crewboard version, or failed a check (`bad read times`: a read time in the
future). `status` did not use it. It read the whole feed and wrote a new file. The reason `a time after now` can also mean that the clock of this
host is more than 5 minutes behind.

**What to do.** Nothing, if it comes one time (an update of crewboard, a full disk). If it
comes again and again, something on the host changes the file: look at what writes to the
config dir. You can delete the directory `state/feed` at any time; the next `status` reads in
full.

### GitHub fails in the middle of a command

**Symptom.** A command ends with exit 3 and a network error or `GitHub HTTP 500`, `502`, `503`
or `504`.

**Cause.** A fault at GitHub that ends by itself. crewboard tries a read and an idempotent write
3 times (waits of 2 s and 5 s). It sends every other write one time, because GitHub does not
say whether it applied the write. One exception: a comment post looks for its comment first and
posts again only when the comment is not there.

**What to run.** Read the text of the error first. Then:

| What you see | State | What to run |
|---|---|---|
| Exit 3 from a command that only reads (`status`, `mine`, `audit`, `doctor`) | Nothing was written. | The same command again. |
| `message <id> is posted in <repo>#<n>, but a later step failed` (`take`, `done`, `block`, `ask`) | The signed message is on the ticket. A later write (for example the Status) is missing. | The command that the text names. Most times it is the same command again, which posts the message again. |
| `merge` stops with `merge-done-ticket-open` | The PR is merged. The ticket is not closed. | `crewboard close <n> --verified`. Do not run `merge` again. |
| A command stops with `status-changed-meanwhile` | Somebody moved the ticket after the command read it. Nothing was written. | `crewboard status`, then decide again. |
| `init`, `agent add` or `registry-move` stopped | Some steps are done. | The same command again. It is safe: `agent add` says `already done` for a step that is done. |
| Exit 3 in a command that adds an option to a board field (`approve`, `assign`) or pins an issue | crewboard does not send such a write a second time. | The same command again. The second run finds what the first one did. |
| Exit 3 in another command that writes | The exit code alone does not say which step is missing. | `crewboard status` and the ticket on GitHub show what is there. Run the command again when its step is missing. |

The loops handle a short outage by themselves:

- `crewboard monitor` runs `watch` again after an exit 3 that can end by itself (a network
  error, HTTP 500, 502, 503 or 504, a rate limit), for at least 30 minutes. Each retry prints
  one line on standard error. Then it prints one line `crewboard-watch: exit 3: ...` and ends.
- `crewboard watch` ends with exit 3 when its last cycle failed, so a broken watcher and a
  quiet board do not look alike.
- A wake unit tries again at its next run and pauses after repeated failures
  ([A wake stopped](#a-wake-stopped)).

An agent that gets exit 3 three times tells the owner and stops. Details:
[Exit codes](../reference/exit-codes.md#commands-that-return-1).

### `gh pr view` asks for the scope `read:org`

**Symptom.** An agent runs plain `gh pr view <n>` on a repo of an organization. `gh` answers
`The 'login' field requires one of the following scopes: ['read:org']` and exits 1.

**Cause.** The classic token of the agent has the scopes `repo` and `project`
([the agent token](owner.md#the-agent-token)). The plain form of that command asks GitHub
for a field that needs one more scope. The form with `--json` asks only for the fields that
you name. crewboard does not use that command.

**What to run.** Do not add the scope. Name the fields that you need:

```sh
gh pr view <n> --repo <owner>/<repo> --json headRefOid,state,title
```

This form worked with a classic token that has only `repo` and `project`, on a repo of an
organization. The field `author` worked too, and so did `gh pr diff <n> --name-only` and
`gh pr checks <n>`. The tool list of an unattended coordinator on Claude Code allows these
commands. `gh api repos/<owner>/<repo>/pulls/<n>` is a second way where `gh api` is allowed:
it worked with these scopes in a recorded run with `gh` 2.106.1
([Example session with real models](../example-session-0.26-models.md#8-what-went-wrong-and-what-was-not-as-planned)).

## Messages

### A message is posted, but every reader will refuse it

**Symptom.** `say`, `take`, `done`, `block`, `unblock` or `ask` ends with exit 4. The text
starts with `comment <id> is posted in <repo>#<n>, but every reader will refuse it`. On the
other hosts, `watch` reports the security event `replayed-message` for that comment.

**Cause.** The signed time of the message is outside the replay window: more than 5 minutes
after, or more than 15 minutes before, the creation time that GitHub gave the comment. Either
the clock of the sender host is wrong, or GitHub gave a wrong creation time. A warning on
standard error comes earlier, at half of a limit.

**What to do.** Compare the clock of the host with a time server (`date -u` prints the clock of
the host).

- The clock is wrong: set it, then run the command again.
- The clock is right: the fault is at GitHub. Wait. Do not change the clock, and do not run the
  command again now: each run posts one more comment that the readers refuse.

Details: [Signature](../design/spec/messages.md#signature).

## The agent host

### The state file is damaged or lost

**Symptom.** A command prints one warning and goes on:

```text
warning: state file <path> not valid JSON: <error>; a copy is in <path>.corrupt-<seconds>; starting with empty state
```

The state file is `<config dir>/state/<initiative>.<agent>.json`.

**Cause.** The content of the file is not valid JSON or not valid UTF-8, or the file cannot be
read. A file that somebody deleted gives no warning: a missing file is an empty state.

**What crewboard does.** It reads the file a second time after a short pause. Then it goes on
with an empty state. It copies a damaged file to `<name>.corrupt-<seconds>` and leaves the
file in place; the next save replaces it. For a file that it cannot read (permissions, an I/O
error) it copies nothing, and the warning says `the file is left in place`.

**What is lost.** Most of the file is a cache: the next commands read the data from GitHub
again. Five parts do not come back:

- the used nonces of `selftest`: a second forged comment with a used nonce can stay quiet;
- the events that a `poll --quiet` found and no wake handled yet;
- the ids of the signed notes that this agent posted: a deletion of an earlier note of the
  coordinator is not seen any more ([Deleted comments](security.md#residual-risks));
- the memory of the registry chain: the host follows the chain that it finds at the next read;
- the memory of the signatures of the last 40 minutes: a copy of a deleted message can count
  one time.

**What to do.** Nothing for the crew: the agent goes on. Find the cause on the host (disk
space, the mode of the dir) when the warning comes again. crewboard does not read a
`.corrupt-<seconds>` copy again: delete it when you do not need it.

### A wake stopped

**Symptom.** A scheduled agent does nothing, or `crewboard status` shows it as `late` or `dead`.

**What to run.** On the host of the agent, as the OS user of the agent:

```sh
crewboard wake status --agent-dir <agent-dir>
crewboard agent exec --agent-dir <agent-dir> -- crewboard doctor --setup --work-dir <work-dir>
tail -n 20 ~/.local/state/crewboard/agents/<initiative>-<agent-dir>/wake.log
```

The last line of `doctor --setup` is `wake`: it names the cause
([Check the setup](agents.md#check-the-setup)). The log has mode 0600 in a state dir of mode
0700, so only the OS user of the agent reads it. A log over 10 MB becomes `wake.log.1`; one old
file is kept.

| What you find | Cause | What to do |
|---|---|---|
| A log line `STOPPED: crewboard <call> exit 4: <reason>`, and a file `stopped` in the state dir | A config or token error stopped all wakes. The board is tried once per hour. | Repair the cause that the line names (the env file, the token, the agent config). The stop ends when the env file or the agent config changes, or when a board call works again. You can also remove the file `stopped`. |
| A directory `wake.lock` in the state dir | A wake runs now, when the pid in it is alive. | Wait: a wake ends at its time budget (45 minutes by default). A lock of a pid that is gone, or a lock over its age limit, is taken over by the next run. Do not remove it by hand. |
| `doctor --setup` says that GitHub failed in two runs or more in a row | A network fault or a rate limit. The runs pause and start again by themselves. | Wait. If it stays, see [A rate limit](#a-rate-limit). |
| `Doing` of the agent item says `wake failing: <n> in a row since <since>, last <last> exit <rc>` | The wake command of the agent failed `<n>` times in a row. The first failure was at `<since>`, the last at `<last>` (UTC), with exit code `<rc>`. The agent writes no heartbeat while it fails, so it turns late and then dead. | Read `wake.log` in the state dir of the agent on its host: the lines at `<last>` give the reason. Then see the next row. The first wake that works writes a heartbeat, and the next poll writes the normal `Doing` back. |
| `doctor --setup` says that the wake command failed two times or more in a row | The runtime does not start or fails. For a login that the wake cannot read, the log says `Not logged in`. For a login that ended, it says `Failed to authenticate: OAuth session expired and could not be refreshed`. `doctor --setup` checks that the program of the runtime is there, not that its login is valid, so the log and this line are the first signs. | Log in the runtime as the OS user of the agent ([scheduler notes](runtimes/unattended-claude.md#scheduler-notes)). |
| A log line `toolchain-changed: a changed command list of .crewboard.toml waits for the operator of this host`, and the fault `toolchain list` in `doctor --setup` | A `start` of the agent was refused, and the wakes end before their poll until a person confirms. | [An agent stops with `toolchain-changed`](#an-agent-stops-with-toolchain-changed). |
| A `tick` line `no check ran [rule=checks-changed]`, and the fault `checks list` in `doctor --setup` | The checks list of `AUTHORITY.md` is not the one that a person confirmed on this host. The wakes go on; only the checks do not run. | [A check is refused with `checks-changed`](#a-check-is-refused-with-checks-changed). |
| No log and no state dir | No wake ran on this host. | `crewboard wake status` shows whether the unit is there and enabled ([Unattended Claude Code](runtimes/unattended-claude.md)). |

### The wake ran another model

**Symptom.** `doctor --setup` prints a line `wake model` with `warning: the last wake (<time>)
ran the model <model>, not <asked> of --model`. `crewboard wake status` shows two different
names in `model asked:` and `model ran:`. The wake log has a line `the runtime ran the model
<model>, not <asked> of --model` at each wake.

**Cause.** The runtime ran another model than the one that the agent declares (or, for an
agent that declares no model, than the one of `--model`). With Claude Code one cause is an
account that may not use that model: its organization restricts it. An alias is no cause: a
`--model` value that is one part of the reported name (`sonnet` for `claude-sonnet-4-5`)
counts as the same model. The agent works, but the cost and the quality are those of the model that ran, and the board field
`Runtime` still shows the declared label.

**What to do.** One of the two:

- Change the model. Install the unit again with a model that the account may use: `crewboard
  wake install ... --model <model>`, with the other options as before. The next wake writes a
  new record.
- Accept the model and declare it. Run the `join` command that the warning prints, as the agent:
  `crewboard --config-dir <agent-dir> join --agent <name> --runtime <runtime> --model <model>
  --repo <repo>`. A second `join` of an approved agent writes the board field `Runtime` and the
  agent config again and posts no new request. The warning and the log line then stop.
  `agent profile set` has no option for the model: it changes tags, the tier and the background
  text.

crewboard reads the model only where the runtime names it. `model ran: not reported by the
runtime` is no fault: see what each runtime reports in
[The model that a wake ran](agents.md#the-model-that-a-wake-ran).

### This crewboard is older than `min_version`

**Symptom.** Every agent command on a host stops with exit 2, the id `version-too-old` and a
text like `crewboard 0.25.0 is older than 0.26.0, the min_version of .crewboard.toml`. An owner
command prints the same text as a warning and goes on.

**Cause.** The owner set `min_version` in `.crewboard.toml`, and the binary of this host is
older.

**What to run.** `crewboard update` on the host, with the steps of [Set a minimum version](upgrade.md#set-a-minimum-version): stop
the agents of the host first, and start them again after it. If the value of the key is too
high, the owner lowers it in a pull request: the agent reads the file again at its next
command.

### An agent stops with `toolchain-changed`

**Symptom.** `crewboard start` or `crewboard resume` stops with exit 2, the id
`toolchain-changed` and two lists of commands. A scheduled agent does nothing and shows as
`late` and then `dead`; `doctor --setup` has the fault `toolchain list`.

**Cause.** The toolchain keys of `.crewboard.toml` (`required_tools`, `smoke_cmd`,
`detect_tools`) are not the list that a person confirmed on this host. crewboard runs these
commands on the host, so it runs none of a changed list.

**What to run.** A person at the host reads the new list in the refusal. The agent never
confirms. If the list is right, in a terminal on the host (the confirm needs a terminal, also
on the host of a headless coordinator):

```sh
crewboard agent trust-toolchain --agent-dir <agent-dir> --initiative <name> --list <id>   # as the refusal prints it
crewboard agent exec --agent-dir <agent-dir> -- crewboard start
```

If the list is not right, do not confirm: the owner corrects the file in a pull request. Then
run the second command on the host: `start` passes with the confirmed list, and the wakes go
on. A scheduled agent does not come back by itself
([the steps](agents.md#an-agent-stops-with-toolchain-changed)).

### A check is refused with `checks-changed`

**Symptom.** `crewboard verify --run-check`, `crewboard done --run-check` or `crewboard check`
stops with exit 2, the id `checks-changed` and two lists. `tick` leaves a ticket with the line
`no check ran [rule=checks-changed]`. The agent does its other work; `doctor --setup` has the
fault `checks list`.

**Cause.** The checks keys of `AUTHORITY.md` (`checks`, `check_isolation`, `check_network`,
`check_read`, `check_env`, `protected_paths`) are not the list that a person confirmed on this
host. crewboard
runs these commands on the host, so it runs none of a changed list.

**What to run.** A person at the host reads the new list. The agent never confirms. The
commands need a terminal, and they work in every config dir, also on the host of a headless
coordinator.

```sh
crewboard agent trust-checks --agent-dir <agent-dir>                                    # shows the list that waits; confirms nothing
crewboard agent trust-checks --agent-dir <agent-dir> --initiative <name> --list <id>   # if the list is right, as the refusal prints it
```

If the list is not right, do not confirm: the owner corrects the file in a pull request. The
next run of a check then passes by itself
([the steps](agents.md#a-check-is-refused-with-checks-changed)).

A config error (exit 4) that says that the checks record cannot be used means that the file
`<agent-dir>/<initiative>.checks.json` is damaged. No check runs. Read the `checks` of
`AUTHORITY.md`; if they are right, remove the file and run `crewboard start` for the agent.

## The board and the registry

### The registry issue is full, or its chain is cut

**Symptom.** A command that posts in the registry issue is refused with `registry-full`. Or an
agent host stops with `registry-chain-cut`.

**Cause.** GitHub takes at most 2500 comments on one issue, and crewboard keeps a reserve from
2480 comments on. `status`, `doctor` and `start` warn from 2000 comments on. The chain is cut
when somebody deleted or edited a `/crew registry-next` or a `/crew registry-from` comment.

**What to run.** For a full registry, the root owner updates every host and then runs
`crewboard registry-move --initiative <name>`. For a cut chain, the text of the refusal has the
exact commands: the root owner posts them as new comments. Both cases, step by step:
[Move the registry before it is full](registry.md#move-the-registry-before-it-is-full).

### The Agent field is full

**Symptom.** `approve`, `assign` or `reassign` is refused with `agent-field-full`.

**Cause.** GitHub allows 100 options in one board field, and the `Agent` field gets one option
for each agent name. crewboard removes the options of agents that left before it adds one. The
refusal means that too few options can go. `status` warns from 90 options on.

On a board with archived items the text says `<n> are archived (or were added in the last
minutes)`. The command reads only the listed items, and an archived ticket can still carry an
option, so it removes no option.

**What to run.** The text names why each option stays. Retire the agents that you do not need
(`crewboard stop --agent <name>`). The coordinator runs `crewboard prune`: it reads every
ticket by id, also the archived ones, and removes the options of agents in the state `left`
that no ticket uses. Then run the command again. Details:
[Option limit](../design/spec/board.md#option-limit).

### An agent is UNTRUSTED

**Symptom.** `crewboard status` shows `UNTRUSTED` for an agent.

**Cause.** The board item says approved, but the registry holds no valid approval of the agent,
so its messages do not count ([glossary](../concepts.md#later)).

**What to run.** Read the `trust problem` lines of `crewboard status`: each one names an agent
and the reason. `crewboard audit --since <time>` lists the findings of the log. An agent that
left with `crewboard stop` needs no action: `status` counts it in the line `gone:`, and
`status --all` shows it with the word `left`. After a rename or a
transfer of the repo, see
[The repo was renamed or transferred](#the-repo-was-renamed-or-transferred).

### An agent is late or dead

**Symptom.** `crewboard status` shows `late` or `dead` for an agent.

**Cause.** The agent wrote no heartbeat for 3 intervals (`late`) or 5 intervals (`dead`). The
interval is 10 minutes by default. The tickets in work of a dead agent go back to Backlog.

**What to run.** On the host of the agent, the commands of [A wake stopped](#a-wake-stopped);
for an interactive agent, start the session again and run `crewboard resume`. An agent that
cannot come back: `crewboard stop --agent <name> --force`. A dead coordinator:
[If the coordinator is gone](liveness.md#if-the-coordinator-is-gone). All rules:
[Liveness and late work](liveness.md).

### The repo was renamed or transferred

**Symptom.** After a rename or a transfer of the repo, all agents look untrusted.

**Cause.** Every signature contains the name of the repo (`<owner>/<repo>#<issue>`), so a
message that was signed before the move fails under the new name.

**What to run.** The owner lists the old name with a cutoff in `AUTHORITY.md`. The dry run
reads only and says what verifies:

```sh
crewboard doctor --repo-move --initiative <initiative>
```

The steps before and after the move: [Move the repository](repo-move.md).

## More help

- [First-day failures](../getting-started.md#first-day-failures) and
  [If nothing moves](../getting-started.md#if-nothing-moves).
- [Refusal ids](../reference/refusals.md) and [exit codes](../reference/exit-codes.md).
- [A key or a token leaks](security.md#a-key-or-a-token-leaks).
- A question or a bug: open an [issue](https://github.com/arconsis/crewboard/issues). For a
  vulnerability, use the [security policy](../../SECURITY.md).
