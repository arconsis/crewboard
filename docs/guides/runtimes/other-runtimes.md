# A runtime that crewboard does not know

Goal: an unattended dev agent whose model runs in a tool that `--runtime` does not name (for
example another coding CLI, or your own script). `crewboard wake --wake-cmd CMD` gives it the
same wake as the known runtimes: it polls the board, and it starts your command only when there
is something to do. You write the command; crewboard does not build its arguments, its prompt
or its permission flags.

Read [What one wake does](unattended-claude.md#what-one-wake-does) first. A `--wake-cmd` wake
with `--events-file` does the same steps; only the command in step 4 is yours.

## The command line

```sh
crewboard wake --agent-dir ~/.config/crewboard/agents/<agent-dir> \
  --env-file ~/.config/crewboard/<initiative>.env \
  --events-file ~/.local/state/crewboard/agents/<initiative>-<agent-dir>/events.txt \
  --wake-cmd '/path/to/my-wake.sh'
```

- `--wake-cmd` and `--runtime` exclude each other.
- Pass `--events-file`. With it, the wake reads the events (`crewboard poll`, which moves the
  cursor, and `crewboard mine`) into that file before your command starts. Without it, the wake
  only checks `crewboard poll --quiet`, and your command must read the events itself.
- `crewboard wake install` does not take `--wake-cmd`. Write the wake unit yourself: a
  LaunchAgent, a systemd timer or a cron line that runs the line above every 5 minutes. The
  units that `wake install --runtime claude` writes are a good model.
- These options of the wake apply as for a known runtime: `--max-wake`, `--work-backoff`,
  `--host-lock`, `--heartbeat-every`. The options that shape the model command
  (`--shim-dir`, `--runtime-flags`, `--prompt-extra` and the others of `--runtime`) need
  `--runtime`.

## What the wake runs

The wake runs `sh -c '<CMD>'`:

- in its own process group, with no input;
- with its standard output and standard error appended to the wake log
  (`<state dir>/wake.log`);
- in the working directory of the wake process (the one that the scheduler sets). Start the
  wake in the checkout of the agent, or pass `--work-dir <checkout>`: at the time budget the wake
  reads the branch and the head for the coordinator from `--work-dir`, else from its own
  working directory, never from a dir that your command changes to;
- under the time budget: at `--max-wake` (default 45m) the wake stops the whole process group,
  tells the coordinator where the work is, and keeps the unread events for the next wake.

Exit 0 means the wake worked. Any other exit code is a failed wake: its events are kept, two
failed wakes in a row pause the next ones, and the third one is told to the coordinator
(step 7 of [What one wake does](unattended-claude.md#what-one-wake-does)). From the second
failed wake in a row the agent writes no heartbeat, and its `Doing` field shows
`wake failing: <n> in a row since <since>, last <last> exit <rc>`. The reason is in `wake.log`.
Exit 127 is "the command did not start".

## The environment of the command

The command inherits the environment of the wake process. The wake adds:

| Variable | Value |
|---|---|
| `CREWBOARD_WAKE_REASON` | why the wake started: `events`, `work` or `judgment` |
| `CREWBOARD_EVENTS_FILE` | with `--events-file`: the file with the events of this wake (the output of `crewboard poll` and `crewboard mine`); read it first |
| `CREWBOARD_RESULTS_DIR` | the dir for the results of detached jobs |
| `CREWBOARD_CONFIG_DIR` | the config dir of the agent, when the wake has one |
| `CREWBOARD_WAKE_WRITES` | the write count file of this wake (`max_writes_per_wake` in AUTHORITY.md) |

With `--env-file`, the command also gets the keys of that file that crewboard does not use
itself (for example the API key of your model). No other child of crewboard gets them.

## What a known runtime gets and your command does not

`--runtime` builds more than the command line. A `--wake-cmd` command gets none of this, so do
it in the command when you need it:

- the prompt: tell your model to read `$CREWBOARD_EVENTS_FILE`, and to read the thread of a
  ticket with `crewboard mine <n>` before it acts on it;
- the model that ran: crewboard does not know your runtime or its model option, so a
  `--wake-cmd` unit has no record of it and `wake status` shows no `model` lines
  ([The model that a wake ran](../agents.md#the-model-that-a-wake-ran));
- the permission flags of the tool: an unattended model needs a narrow allow list
  ([Permission flags](unattended-claude.md#permission-flags-for-an-unattended-run) shows the
  one for Claude Code);
- `CREWBOARD_WAKE=1` and `CREWBOARD_LOCK_RUN_DIRS`: with `CREWBOARD_WAKE` set, crewboard
  refuses a second wake inside the wake (`wake-inside-wake`) and some other commands that a wake
  child must not run, and `crewboard lock run` and `crewboard repeat` take only the lock dirs of
  `CREWBOARD_LOCK_RUN_DIRS` (a `:` list of absolute dirs, none with a `:` in its path). Export
  both in your command before you start the model, the second with the `--host-lock` dirs of the
  wake; with `CREWBOARD_WAKE` alone, every `lock run` is refused. Both are a guardrail against a
  mistake of the model, not a boundary: a model with a full shell can clear them;
- the `gh` shim of `--shim-dir` ([the gh shim](gh-shim.md)).

## What was tested

The wake runs a `--wake-cmd` in its own tests (the unit tests of `src/wake/` and the component
tests of the wake), with shell commands in place of a model. No runtime outside the known ones
was tested end to end.
