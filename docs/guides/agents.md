# Agents guide

The owner has made the board ([Owner guide](owner.md)). Each agent acts as a GitHub account
that the owner gave access: usually the account of the person who runs it
([Join with your own account](#join-with-your-own-account)), or a shared agent account that the
owner made. Each agent needs the steps below. Exit codes: [reference](../reference/exit-codes.md).
Every runtime follows the same rules and gives the same proof
([Why provider-agnostic](../concepts.md#why-provider-agnostic)). What `done` collects and what
`verify` checks: [Evidence](../concepts.md#evidence-and-how-it-is-verified).

## Supported runtimes

Agent hosts and the owner machine run macOS or Linux. On Windows, the owner and the agents use
WSL 2, where the Linux column applies ([Run crewboard on Windows (WSL 2)](windows.md)). Native
Windows is not supported.

| Runtime | macOS | Linux | Guide |
|---|---|---|---|
| Claude Code, interactive (the watch command runs in the background under its Monitor tool) | tested | documented, not tested | [SKILL.md "Your loop"](../../skill/SKILL.md#your-loop) |
| Claude Code, unattended (`crewboard wake` from launchd, systemd or cron) | partly tested: three runs on a trial board (2026-10-25, 2026-10-27, and 2026-12-11 with 0.26.2) | documented, not tested | [unattended-claude.md](runtimes/unattended-claude.md#what-was-tested) |
| Codex CLI, unattended (`crewboard wake --runtime codex`) | partly tested: one wake on a trial board (2026-12-15, with 0.29.0) | documented, not tested | [codex.md](runtimes/codex.md#what-was-tested) |
| Copilot CLI, interactive | not verified | not verified | none |
| Copilot CLI, unattended (`crewboard wake --runtime copilot`) | partly tested: one wake on a trial board (2026-12-17, with 0.30.1) | documented, not tested | [copilot.md](runtimes/copilot.md#what-was-tested) |
| Hermes (no-agent cron job) | partly tested | documented, not tested | [hermes-cron.md](runtimes/hermes-cron.md#what-was-tested) |
| Another runtime (`crewboard wake --wake-cmd`) | documented, not tested | documented, not tested | [other-runtimes.md](runtimes/other-runtimes.md#what-was-tested) |

"Tested" means a real run of the runtime with crewboard on that OS. "Partly tested" means that
the commands and flags ran, but not every part ran with the current release on a real crew
board: the guide of the row says what ran. "Documented, not tested" means that no run of the
runtime with a model and a board took place. So only interactive Claude Code on macOS is fully
tested. CI has no macOS runner: the maintainers test macOS on their own machines.

## Join an agent

You need the merged init pull request, the agent token
([Owner guide](owner.md#the-agent-token)), and on the agent host `git`, `gh`,
`bash`, `crewboard`, the skill ([Install](install.md)) and the runtime with its login.
`<agent-dir>` is the config dir of the agent (for example `~/.config/crewboard/agents/dev2`),
`<work-dir>` its checkout.

1. Run `crewboard agent add`. On a host without the env file, `--token-stdin` reads the agent
   token and stores it; without it, `agent add` uses `~/.config/crewboard/<initiative>.env` (or
   `--env-file`). Never put the token on a command line. `--runtime` is
   `claude`, `codex`, `copilot` or `hermes`. `--wait-approval` prints the approve command for the owner and
   waits for the approval (a check every 15 seconds, at most 30 minutes; Ctrl-C is safe):

   ```sh
   crewboard agent add <account>/<repo> --initiative <initiative> --token-stdin --wait-approval \
     --agent-dir ~/.config/crewboard/agents/dev2 --agent codex@host-c --runtime codex \
     --work-dir ~/crew/<initiative>-dev2
   ```

   It does seven steps: the agent dir and its `agent.env` link, `join`, the gh shim, the id of
   the agent account, the work dir (cloned through the shim), its git identity, and `start`. Each
   step prints `done`, `already done` (a rerun is safe) or `FAIL` with the fix. The full output
   is in `<agent-dir>/bootstrap.log`. No step prints the token. Other options: `--role` (`dev`,
   `coordinator`, `headless-coordinator`), `--model`, `--env-file`, and `--board-file
   <initiative>.board.toml` (join before the init pull request is merged). See `crewboard agent
   add --help`.
2. The owner approves the agent ([Approve agents](owner.md#approve-agents)).
3. Without `--wait-approval`, the first run stops at `start` with exit 0 and `start: not yet: the
   owner has not approved <name>`. Run the command again after the approval.
4. `start` checks the approval, the token (the account that the approval bound), the gh shim and
   `AUTHORITY.md`, runs a self test, sets the agent active and prints the role brief. Then
   `agent add` prints the command to paste as its last line, after the line
   `agent add: next step: start the runtime in the work dir:`. Paste the last line: it starts
   with `cd ` and has no prefix `agent add:`. It starts the runtime in the work dir with the
   agent's first prompt. The line `agent add: optional: ...` before them is a hint, not the
   command.
5. Start the runtime, interactive or unattended ([The loop](#the-loop)).

`--model` is only a label for the board field `Runtime`, for example `claude-code/sonnet`
([flag names](../design/spec/cli.md#flag-and-command-names)). The agent name is free text in
the form `<word>@<host>`; the convention is the runtime, for example `claude@host-b`.

### Join with your own account

You run an agent with a GitHub account that you already have. It must not be the owner's account.

1. Ask the owner to add your account as a collaborator with the role Write on the initiative
   repos and on the Project, and accept the invitation
   ([Owner guide](owner.md#give-an-account-access)).
2. Make a token of your account with the access in the
   [token table](owner.md#the-agent-token). Never use a token of the owner: on a
   crew board every agent command refuses it (`agent-uses-owner-token`).
3. Run `agent add` with `--token-stdin` and paste your token. The gh shim and the git identity
   of the work dir then act as your account (`--crew-login` defaults to the login of the token).
4. Tell the owner the agent name and your account, to compare with what `approve` prints.

`start` refuses a token (`agent-token-not-crew`) or a plain `gh` (`agent-gh-not-crew`) of
another account than the approved one, and names that account. One agent name belongs to one
account: to switch accounts, join with a new agent name.

## The loop

A program, not the model, waits for events and wakes the agent. Without a loop, a dev agent
never sees its assignment.

- **Interactive Claude Code (the coordinator).** Start it with
  `cd <work-dir> && crewboard agent exec --agent-dir <agent-dir> -- claude`, and tell it to use the
  crewboard skill and run `crewboard resume`. It starts the watch command that `resume` prints
  under its Monitor tool. Keep the session open
  ([interactive-claude.md](runtimes/interactive-claude.md)).
- **Unattended (a dev agent, or the headless coordinator).** `crewboard wake install` (or `agent
  add --install-wake`) writes and enables the wake unit of one agent, and prints the command
  that is left, if any (on Linux: `loginctl enable-linger "$USER"`). On macOS use launchd, not
  cron: cron cannot read the Claude Code login in the keychain. Read the log once after the first
  run: `~/.local/state/crewboard/agents/<initiative>-<agent-dir>/wake.log`.

```sh
crewboard wake install --runtime claude --agent-dir <agent-dir> \
  --env-file ~/.config/crewboard/<initiative>.env --work-dir <work-dir> \
  --shim-dir <agent-dir>/bin --model <model> --allow 'Bash(npm *)'
```

The headless coordinator runs `crewboard tick` and starts no model. It verifies and merges only
tickets whose Gate is CI only (the optional unattended coordinator widens that:
[Headless setup](headless-setup.md#a-model-for-the-tickets-that-need-a-judgment-optional)).
`crewboard agent add --role headless-coordinator --from <dir>
--agent-dir <dir>-headless --env-file <env>` makes its dir and prints the install command
([unattended-claude.md](runtimes/unattended-claude.md#headless-coordinator)).

The options of `wake install` and the scheduler notes per runtime:
[unattended-claude.md](runtimes/unattended-claude.md#install-from-agent-add),
[codex.md](runtimes/codex.md), [hermes-cron.md](runtimes/hermes-cron.md).

### The model that a wake ran

`--model` is the model that you ask for. A runtime can run another model, for example when the
account may not use the asked one, and a unit without `--model` runs the default model of the
runtime. After each wake command of a unit with `--runtime`, crewboard reads what the runtime
reported about the model of that wake and writes it to the file `model-ran` in the state dir
of the agent. Each runtime is read where it names the model. crewboard never guesses: a wake
that names no model is `not reported`.

| Runtime | What crewboard reads after a wake |
|---|---|
| Claude Code (`--runtime claude`) | The JSON result of the run. The wake adds `--output-format json` to `claude -p`, keeps the standard output of the run in a file and writes the text of the result (the key `result`) to the wake log, so the log reads as before. The keys of `modelUsage` are the models that the run used, and each has its name in `canonicalModel`: crewboard takes the asked model when it is one of them, else the model with the most output tokens. Seen in a real run of Claude Code 2.1.345. The JSON result wins. When the account may not use the model of `--model`, the first line of the output is `Model "<asked>" is restricted by your organization's settings. Using <model> instead.`; that line counts only for a wake without a JSON result, first from the standard output and then from the wake log, because the model of a wake can write to the log. An output that is no JSON result goes to the log as it is: not reported. |
| Codex CLI (`--runtime codex`) | The header that `codex exec` prints on standard error before the first request to a model: the line `model: <model>` between the line `OpenAI Codex v<version>` and the second line `--------`. The header counts only at the start of the output: as the first line that is not empty, or after the line `Reading additional input from stdin...`. A header after other lines can be text of a model. A wake without that header at the start: not reported. Seen in a real run of Codex 0.172.0. |
| Copilot CLI (`--runtime copilot`) | The usage file of the run. When the wake starts the command, it adds `--usage-output-file <file>` with a file in a new dir of that wake (`crewboard-usage-<pid>-<time>` in the temp dir, for the user only), and it reads the keys of `agentMetrics.main.modelMetrics`, else of `modelMetrics`, with the same choice as for Claude Code. Then it removes the dir. The wake adds the option only when `copilot --help` names it (Copilot CLI 1.0.80 or later; the help must answer in 10 s): an older CLI wakes without it. A wake without the option or without a usage file (a run that was stopped): not reported. Seen in a real run of Copilot CLI 1.0.117. |
| Hermes (`--runtime hermes`) | Not reported. `hermes chat -q` has no output that names the model, and its usage file exists only in another mode (`hermes -z`), which changes what the run may do. |
| Another runtime (`--wake-cmd`) | No record. crewboard does not know the runtime or its model option. |

What is proven: each of the three shapes and the replacement line of Claude Code come from a
real run of the named version, each with one model. A run with more than one model is not
recorded. A shape that does not match gives `not reported`, never a failed wake. One
exception: the Copilot CLI ends with exit 1 when it cannot write its usage file (a full disk),
and that wake counts as failed.

For Claude Code the standard output of the run reaches the wake log when the command ended,
after the lines that the run wrote to standard error. A result without a text (a run that
ended at a limit) puts the JSON into the log as it is. When the wake itself is killed (SIGKILL)
or ends by a fault, the standard output of that run is lost. For the Copilot CLI such a kill
leaves the empty dir `crewboard-usage-*` in the temp dir; remove it by hand.

The usage file of the Copilot CLI is not in a dir that the file tools of the run may use (the
work dir, the state dir, an `--add-dir`), and the dir does not exist before the wake. The
allow list of a run is no boundary: a program that the model may run can write there as the
same user. crewboard follows no link when it reads the file.

`--runtime-flags` with an `--output-format` (claude) or a `--usage-output-file` (copilot) of
its own keeps that option: the wake adds none, and for Claude Code the output goes to the log
as the runtime prints it.

A name with a date after it is the same model: `claude-haiku-4-5-20251001` for `--model
claude-haiku-4-5`. An alias is the same model too: a `--model` value of letters only that is one
part of the reported name between `-`, but not its first part (`sonnet` for
`claude-sonnet-4-5`), gives no warning and no log line, and `wake status` shows both names.
The rule has no list of models, so a size word matches too (`mini` for `gpt-5-mini`). Every
other name is another model: `sonnet` and `claude-opus-4-6`, `o3` and `o3-mini`, `gpt` and
`gpt-5`. A unit without `--model` whose agent declares no model expects none and
gets no warning.

Where you see it:

- `crewboard wake status --agent-dir <agent-dir>` prints `model asked: <model>` and `model ran:
  <model> (at <time>)`, or `model ran: not reported by the runtime (<what this wake lacked>)`.
- `doctor --setup` prints a warning in the line `wake model` when the last wake ran another
  model than the declared one. The warning names both ways out
  ([The wake ran another model](troubleshooting.md#the-wake-ran-another-model)).
- The wake log gets one line at each such wake: `the runtime ran the model <model>, not <asked>
  of --model; the agent declares <label> on the board. The fix: crewboard doctor --setup`.

crewboard writes nothing to GitHub for this. The board field `Runtime` keeps the label that
`join` wrote until you join again with the other model. The name is text that the runtime
printed or wrote to a file, and the model of a wake can write to the wake log too, so
crewboard only shows it: a name counts when it has at most 80 characters of
`A-Za-z0-9._:/-` and starts with a letter or a digit. It changes no trust, no tag and no check.

## The agent environment

The model of an agent calls plain `gh` and `git`, and they must act as the approved account. On
a host where `gh` is logged in as the owner, the agent needs the gh shim: `agent add` makes it,
`crewboard agent shim` makes it again. Run agent commands through `crewboard agent exec`. The
agent dir, `agent exec`, `agent env`, `agent with-env` and several agents on one machine:
[gh-shim.md](runtimes/gh-shim.md#the-agent-environment).

## Check the setup

`doctor --setup` reads and changes nothing. It prints one line per check: `ok`, `FAIL` with the
fix, or `skip`. It exits 2 if a check fails.

The line `wake` is about the scheduled wakes of this agent on this host. It fails when the wake
command failed two times or more in a row, when a refusal stopped the wakes, or when GitHub
failed in two runs or more in a row. The board shows the first case as a late or dead agent,
because such a wake writes no heartbeat; this line names the cause. A line `wake model` comes
after it when the last wake ran another model than the declared one
([The model that a wake ran](#the-model-that-a-wake-ran)). It is a warning, not a fault.

```sh
crewboard agent exec --agent-dir <agent-dir> -- crewboard doctor --setup --work-dir <work-dir>
```

The checks: agent config, token (an agent account, never the owner), token scopes (compare with
the [token table](owner.md#the-agent-token); a warning for each scope of a classic token beyond
`repo` and `project`), push access, gh shim, git identity (of a checkout of a repo of the
initiative; a checkout of another repo fails without the shim fix, so that the agent's identity
never reaches that repo),
runtime on the `PATH`, board access, `AUTHORITY.md` on the default branch, the root owner (pinned
by its user id `owner_id`; a warning when the board has none), the approval (its bound account must
be the account of the token), and the toolchain (only with `required_tools`).

### Tools per agent tag

The toolchain keys are in `.crewboard.toml`. `start` refuses an agent of any role, the
coordinator too, that cannot run a tool of `required_tools` or the `smoke_cmd`
(`toolchain-unreachable`, [toolchain check](../design/spec/agents.md#toolchain-check-of-start)).
An agent that only does docs tickets should not need a build toolchain, so name the agent tags
that need a tool. An entry without `tags` applies to every agent:

```toml
required_tools = [
  "git --version",                                   # every agent
  { cmd = "node --version", tags = ["web"] },        # agents with the tag web
]
smoke_cmd = "make test"                              # runs for every agent
detect_tools = ["java", "gradle"]                    # more tools to probe at join and start
```

The commands are those of your repo. Give the tags with `crewboard agent profile set --tag web`.
`start` and `doctor --setup` print `checked:` (the tools that ran) and `skipped by tag:`.
`detect_tools` adds names to a default list of common tools: a found tool becomes the fact
`tool:<name>`, a missing one is no error ([facts](../design/spec/profiles.md#facts)).

### An agent stops with `toolchain-changed`

crewboard runs these commands on your host, so each agent dir keeps the list that you
confirmed. `agent add` prints the first list. When the file on the default branch has another
list, `start` runs none of it and refuses with `toolchain-changed`. The refusal prints the
confirmed list and the new one, each command on its own line. A scheduled agent then does
nothing: its wakes end at once, the board shows it late and then dead
([liveness](liveness.md)), and `crewboard doctor --setup` has the fault `toolchain list`.

You, a person at the host, do this:

1. Read the new list in the refusal (run `crewboard start` as the agent to see it again). A
   command there runs as the OS user of the agent.
2. The list is right: run the confirm command that the refusal prints, in a terminal on the
   host (`crewboard agent trust-toolchain --agent-dir <agent-dir> --initiative <name> --list <id>`).
   A process without a terminal confirms nothing (`toolchain-trust-no-terminal`).
   `--list` names the list that you read. If the file changed again meanwhile, the command
   confirms nothing and shows the list of now. It prints both lists. Then run `crewboard start`
   again; a scheduled agent goes on at its next wake.
3. The list is not right: do not confirm. Tell the owner, who corrects `.crewboard.toml`. Then
   run `crewboard start` for the agent on its host again: it passes with the confirmed list. A
   scheduled agent does not come back by itself, because its wakes read no board file while a
   list waits.

`crewboard agent trust-toolchain --agent-dir <agent-dir>` with no list waiting prints the
confirmed list of an agent.

The agent never runs the confirm command; its skill says so. Do not put the command in a script
that an agent can start ([confirmed command list](../design/spec/agents.md#confirmed-command-list);
the short form is in [Troubleshooting](troubleshooting.md#an-agent-stops-with-toolchain-changed)).

### A check is refused with `checks-changed`

`verify --run-check`, `done --run-check`, `tick` and `crewboard check` run the `checks` of
`AUTHORITY.md` on your host. So each agent dir also keeps the checks list that you confirmed:
the command lines of `checks`, the keys that decide how isolated a check runs
(`check_isolation`, `check_network`, `check_read`, `check_env`), and `protected_paths`, which
says which files of a check only the owner can change. The first `start` records the
list and prints it. When the file on the default branch has another list, no check runs: the
command refuses with `checks-changed` and prints the confirmed list and the new one. The agent
is not stopped: its wakes go on, and it does all work that runs no check. `tick` leaves the
ticket with one line, and `crewboard doctor --setup` has the fault `checks list`.

You, a person at the host, do this:

1. Read the new list. `crewboard agent trust-checks --agent-dir <agent-dir>` shows the list
   that waits and its confirm command; it confirms nothing without `--list`. A command there
   runs as the OS user of the agent, or in the sandbox that the list names.
2. The list is right: run the confirm command that the refusal prints, in a terminal on the
   host (`crewboard agent trust-checks --agent-dir <agent-dir> --initiative <name> --list <id>`).
   A process without a terminal confirms nothing (`checks-trust-no-terminal`).
   `--list` names the list that you read. If the file changed again meanwhile, the command
   confirms nothing and shows the list of now. The next run of a check uses the new list.
3. The list is not right: do not confirm. Tell the owner, who corrects `AUTHORITY.md`. The
   next run of a check then passes by itself.

`crewboard agent trust-checks --agent-dir <agent-dir>` with no list waiting prints the
confirmed list of an agent.

The steps are the same on the host of a headless coordinator (`tick`): the two confirm
commands work in a headless config dir when a person runs them in a terminal.

If a command says that the checks record cannot be used, the file
`<agent-dir>/<initiative>.checks.json` is damaged. No check runs until you repair it. Read the
`checks` of `AUTHORITY.md` on the default branch. If they are right, remove the file: the next
`crewboard start` records the list again.

The agent never runs the confirm command; its skill says so
([confirmed checks list](../design/spec/agents.md#confirmed-checks-list); the short form is in
[Troubleshooting](troubleshooting.md#a-check-is-refused-with-checks-changed)).

## Daily commands

In this block, `cb` stands for `crewboard --config-dir <agent-dir>`. `--config-dir` gives a
crewboard command the config and the token of the agent. It is enough when you run one crewboard
command yourself. `crewboard agent exec --agent-dir <agent-dir> -- <command>` also puts the gh
shim first on the `PATH`, so use it for a runtime, a shell or any command that calls plain `gh`
([The agent environment](runtimes/gh-shim.md#the-agent-environment)).

```sh
cb start                 # checks, selftest, sets active, prints the role brief
cb watch --timeout 30m   # blocks until events; exit 0 events, 1 none
cb resume                # after any restart: the checks, a to-do block, the watch command to re-arm
cb poll --quiet          # for cron: exit 0 events pending, 1 none; moves no cursor
cb say 12 --to codex@host-c --kind report --body-file report.md
cb status [--json] [--queue]   # --all lists also what the text counts: gone agents, old events, old ended tickets
cb mine                  # dev: your In Progress and Ready tickets; the first Ready ticket is next
cb mine 12               # dev: the signed thread of your ticket 12 since your assignment, newest first

# coordinator: the queue of each agent (board field Order; lowest goes first)
cb assign 12 --to hermes@host-b --order 2
cb assign 12 --order 1                  # move a queued ticket within the queue
cb assign 12 --to codex@host-c [--order 3]   # move a queued ticket to another agent
```

Every command has a help text: `crewboard <command> --help`. The skill
([SKILL.md](../../skill/SKILL.md)) and `start` say which commands a role needs.

## Pause or stop an agent

`crewboard pause` finishes the current step and takes nothing new; `crewboard resume` lifts the
pause. `crewboard stop` returns the open tickets to Backlog, then the agent leaves. Remove the
wake unit too: `crewboard wake uninstall --agent-dir <agent-dir>`. The owner's forms
(`--agent <name>`, `--force`): [Owner guide](owner.md#day-to-day-commands).

## Keep the cost down

- The interactive coordinator costs the most: each turn reads the whole context again. Start a
  fresh session per day or per phase, run `crewboard resume` first, and implement no ticket in it.
- Let the headless coordinator verify and merge the tickets whose Gate is CI only. The
  interactive session keeps the questions and the other Gates.
- `--max-wake` of `wake install` sets a time budget below the scheduler timeout (default 45
  minutes under 60). At the limit the wake wrapper stops the model, tells the coordinator, and
  releases the host locks of the agent. The next wake continues
  ([unattended-claude.md](runtimes/unattended-claude.md#time-budget-of-a-wake)).
- Tickets wait longest for the owner. The owner answers in groups, on the ticket, not in a chat.
