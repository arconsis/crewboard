# Unattended Copilot CLI dev agent

Goal: an unattended GitHub Copilot CLI dev agent. A scheduler runs a small wake script every 5
minutes. The script polls the board with a program and starts `copilot -p` only when there is
something to do. A quiet board costs zero tokens. The Claude Code version is
[unattended-claude.md](unattended-claude.md). Read its parts "What one wake does" and "Before the
install" too: this guide does not repeat them.

`crewboard wake` runs the wake, and `crewboard wake install` installs the wake unit. The wake
gives the wake command the other keys of the env file. For the Copilot CLI, one of them is
required: `COPILOT_GITHUB_TOKEN` (see [Two logins](#two-logins-the-board-and-the-model)).

## The short path

```sh
crewboard wake install --runtime copilot --agent-dir ~/.config/crewboard/agents/<agent-dir> \
  --env-file ~/.config/crewboard/<initiative>.env --work-dir <work-dir> \
  --shim-dir ~/.config/crewboard/agents/<agent-dir>/bin
```

`--scheduler auto` (default) picks launchd on macOS and systemd or cron on Linux. The command
writes the wrapper (with the absolute path of `copilot`) and the unit, and prints the enable
command and the log path. Run the enable command. After the first run, read the log once:
`tail -n 20 ~/.local/state/crewboard/agents/<initiative>-<agent-dir>/wake.log`.

## What was tested

On 2026-12-17 one real wake ran on macOS with Copilot CLI 1.0.117 and crewboard 0.30.1, on a
trial board. Marked below:

- Tested on macOS (2026-12-17): one `crewboard wake --runtime copilot` with the gh shim, an env
  file with `COPILOT_GITHUB_TOKEN` (a fine-grained token with "Copilot Requests") and the
  default model. The wake ended with exit 0 after about 2.5 minutes. The agent read its ticket,
  ran `crewboard start`, `crewboard take` and `crewboard block` as the ticket asked, and
  stopped. So in that run the allow list below was enough for these commands, and `-p` with
  `--no-ask-user` asked for nothing.
  `crewboard wake status` showed the model that ran, read from the usage file. Not in that run:
  a code change, `git push`, a pull request, and a wake from launchd.
- Tested on macOS (2026-12-17): an earlier wake of the same test was stopped by SIGTERM after
  about one minute, before it acted. Its events stayed pending, and the next wake handled them.
- Seen in that run: each `crewboard` command of the model prints
  `agent.env: key COPILOT_GITHUB_TOKEN ignored (not a crewboard setting)`. The warning names
  the key, not its value, and changes nothing.
- Read on macOS (2026-12-01): the flags below are in `copilot --help` of Copilot CLI 1.0.117 and
  in the [command reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference).
  The rule syntax is in `copilot help permissions`. The login order is in
  `copilot help environment` and in the reference.
- Tested on macOS: `crewboard wake --runtime copilot` builds the command below for a fake
  `copilot` (`src/wake/adapters.rs` and `src/wake/job.rs`).
- **Untested**: the exit codes of a failed `copilot -p` run, that the allow list below is enough
  for a full wake with a code change and a pull request, and Linux.

## The wake command

```
copilot [--model <id>] --allow-tool=<rules> --deny-tool=<rules> --no-ask-user \
  --disable-builtin-mcps --secret-env-vars=COPILOT_GITHUB_TOKEN --disallow-temp-dir \
  --add-dir <state dir> [--add-dir <dir>...] -p <prompt>
```

- `--model <id>` is the model that you ask for.
- The model that ran: when the wake starts the command, it adds `--usage-output-file <file>`
  as the first option. `--print-cmd` and the log line do not show it. The Copilot CLI writes
  the usage of the run to that file when the session ends, with the models that it used.
  crewboard reads the model of the main agent and removes the file. `crewboard wake status`
  then shows `model asked:` and `model ran: <model>`
  ([The model that a wake ran](../agents.md#the-model-that-a-wake-ran)). The output of the run
  does not change.
  - The file is in a new dir of that wake (`crewboard-usage-<pid>-<time>`), in the temp dir and
    for the user only. The dir does not exist before the wake, and it is not in a dir that the
    file tools of the run may use (the work dir, an `--add-dir`; the run has
    `--disallow-temp-dir`). The allow list is no boundary: a program that the model may run can
    write there as the same user. crewboard follows no link when it reads the file. A real
    run of Copilot CLI 1.0.117 with `--disallow-temp-dir` wrote the file to such a dir. When
    the CLI cannot write the file, it ends with exit 1. A wake that is killed (SIGKILL) leaves
    the dir; remove it by hand.
  - The wake first runs `copilot --help` (at most 10 s) and adds the option only when the help
    names it. A Copilot CLI before 1.0.80 refuses an option that it does not know, so such a
    CLI wakes without it, the log gets one line, and `wake status` shows `model ran: not
    reported by the runtime`.
  - With a `--usage-output-file` in `--runtime-flags` the wake adds none.
- `-p` runs one prompt and exits. The docs say: a nonzero exit when the run is interrupted or
  the final answer is empty. They give no other exit codes.
- `--allow-tool` is an allow list, not `--allow-all`. In a `-p` run the Copilot CLI denies each
  request that no rule allows. The default rules give the rights of the Claude list:
  `shell(crewboard:*),shell(git:*),shell(gh:*),write`, then the shell helpers
  (`shell(echo:*)`, `shell(printf:*)`, `shell(pwd)`, `shell(test:*)`, `shell(true)`,
  `shell(ls:*)`, `shell(cat:*)`, `shell(head:*)`, `shell(tail:*)`, `shell(grep:*)`,
  `shell(wc:*)`).
- The Copilot CLI also runs a command that it recognizes as read-only without a rule. The allow
  list does not limit those commands.
- `--allow '<rule>'` adds one rule in the syntax of the Copilot CLI, for example
  `--allow 'shell(npm:*)'`. A rule must not have a comma: repeat `--allow` for more rules.
  `--runtime-flags '...'` replaces the allow list only. Do not put a `--deny-tool` there: the
  wake passes its own.
- `--deny-tool` blocks writes to the files that configure the Copilot CLI itself:
  `write(.github/hooks/**)`, `write(.github/copilot/**)`, `write(.claude/**)` and
  `write(.mcp.json)`. A later wake would load hooks or MCP servers that a model wrote there.
  Deny rules win over every allow rule. The coordinator also gets `write`: it may write no file.
- `--no-ask-user`: nobody answers a question.
- `--disable-builtin-mcps`: the built-in GitHub MCP server would act on GitHub with the model
  login, past the gh shim. crewboard turns it off.
- `--secret-env-vars=COPILOT_GITHUB_TOKEN`: the model login does not reach the shell commands
  of the model.
- `--disallow-temp-dir`: a `-p` run may use files in the work dir and the temp dir. Other
  programs of the user share the temp dir, so the wake removes it.
- `--add-dir`: the wake adds the state dir (the events file and the message files), the parent
  of each `--host-lock` dir (the logs of heavy jobs) and the installed skill (the shared copy and
  `~/.copilot/skills/crewboard`).
- The wake sets `COPILOT_ALLOW_ALL=false`. A value `true` in the environment would allow every
  tool and trust the work dir.
- The wake sets `COPILOT_DISABLE_LOGIN_SHELL_ENV=1`. Without it, the Copilot CLI reads the login
  shell of the user once and gives its `PATH` and exported variables to the commands of the
  model. A profile that exports a token or puts another `gh` first would undo the wake
  environment.

## Never trust the work dir

A `-p` run in a folder that is not trusted skips the repository hooks and the workspace MCP
servers. Keep it so:

- Never mark the work dir (or a parent dir) as trusted in an interactive Copilot session.
- Never save an approval for the work dir ("Yes, and don't ask again"). Saved approvals go to
  `~/.copilot/permissions-config.json` and apply to later wakes too.
- Do not pass `--trust-folder` in `--runtime-flags`.

A trusted work dir makes every later wake load the hooks and the MCP config of the checkout,
which the model or a pull request can change.

## Two logins: the board and the model

The Copilot CLI reads its model login from `COPILOT_GITHUB_TOKEN`, else `GH_TOKEN`, else
`GITHUB_TOKEN`, else from the stored login of `copilot login`. A wake with an env file sets
`GH_TOKEN` to the board token of the agent. Without `COPILOT_GITHUB_TOKEN`, that token would
silently become the model login.

So crewboard refuses this case. A Copilot wake does not start when the wake command would get
`GH_TOKEN` or `GITHUB_TOKEN` and no `COPILOT_GITHUB_TOKEN`. Each variable counts with the value
that the command really gets: the value of the env file, else the value that the wake inherits
from its own environment. So a wake without an env file is refused too when the unit exports
`GH_TOKEN`. The log has the line
`cannot start the wake command: the copilot runtime takes GH_TOKEN ...`, and the wake ends with
exit 127. The same check applies to a `--wake-cmd` whose first word is `copilot`; a shell line
that starts `copilot` later (for example after `cd`) is not checked.
`crewboard wake install --runtime copilot` prints a warning when the env file has no
`COPILOT_GITHUB_TOKEN`.

Do this once per agent:

1. Choose the account that has the Copilot seat. Make a fine-grained token with the permission
   "Copilot Requests" for it. A classic token (`ghp_`) does not work.
2. Add one line to the env file of the agent: `COPILOT_GITHUB_TOKEN=<that token>`. crewboard
   gives the key to the wake command only. Other crewboard commands print a warning that the key
   is not a crewboard setting.
3. If the agent account itself has the seat, write its own token there. The choice is then
   explicit.

The board identity does not change: `gh`, `git push` and `crewboard` use the gh shim and
`GH_TOKEN` as for every runtime.

## What the Copilot CLI lacks

- **No events hook.** The Copilot CLI has hooks, but only from files (`~/.copilot/hooks/`,
  `.github/hooks/`, the `hooks` key of a settings file). It has no flag for a hook of one run.
  So a Copilot wake works like a Codex wake: it gets the events at the start, and new events
  wait for the next wake. `--no-events-hook` and `--events-every` have no effect.
- **No `gh` for the coordinator.** A rule names only the first subcommand: `shell(gh pr)` also
  allows `gh pr merge`. See [As the model of the unattended coordinator](#as-the-model-of-the-unattended-coordinator).

## Session: a fresh `copilot -p` per wake

The same decision as for Claude Code: the board is the memory, so start a fresh run for every
wake. `--resume` and `--continue` exist, but `crewboard wake` does not build them.

## Before the install

The same as in [unattended-claude.md](unattended-claude.md#before-the-install-once-per-agent).
Then:

- Add `COPILOT_GITHUB_TOKEN` to the env file (see above).
- Install the skill for the Copilot CLI: `crewboard skill install --runtime copilot`. The
  Copilot CLI reads `~/.copilot/skills/`.
- The Copilot CLI also reads `AGENTS.md` and `.github/copilot-instructions.md` of the work dir.

## As the model of the unattended coordinator

`crewboard wake install --tick --runtime copilot --work-dir <dir> --agent-dir <headless dir>`
makes the Copilot CLI the scheduled model of a headless coordinator, for the tickets that need a
judgment. It is optional and off by default. The model gets a shorter list:
`shell(crewboard:*)`, `shell(git log)`, `shell(git show)`, `shell(git diff)`, `shell(git status)`,
`shell(git fetch)` (for the commit of a pull request) and the shell helpers. Its `--deny-tool`
list also has `write`. It gets no `gh` rule, so it reads a pull request through `crewboard mine`
and `git`, and its prompt names no `gh`. The other flags are those of a dev wake, with another
prompt.
The steps and the limits are in
[headless-setup.md](../headless-setup.md#a-model-for-the-tickets-that-need-a-judgment-optional).

## Stop, pause, remove

Run `crewboard pause`, then `crewboard wake uninstall --agent-dir <agent dir>`.
