# Run crewboard on Windows (WSL 2)

This guide is for a Windows 10 or Windows 11 machine. It can be the owner machine or an agent
host. crewboard runs there in WSL 2, as the Linux build. The runtime of the agent (Claude Code,
Codex or the GitHub Copilot CLI) runs in WSL 2 too.

## Why WSL 2

- The release has a Linux build for x86_64 and arm64 (glibc). It runs in WSL 2 without a change.
  Ubuntu 24.04 has a new enough glibc ([What you need](install.md#what-you-need)).
- There is no native Windows build. On native Windows, crewboard
  [builds from source](install.md#build-from-source) and runs only the owner commands. A native
  Windows agent host is not supported.
- In WSL 2, everything in the [Agents guide](agents.md) works as on Linux. Only the scheduled
  wakes need one more step ([Scheduled wakes](#scheduled-wakes)).

Some company machines block WSL. Then this guide does not apply. Ask your IT team, or use a
macOS or Linux machine.

## Set up WSL 2 once

Do these steps in PowerShell on Windows.

1. Open PowerShell as administrator. You need the administrator rights only for this step.
2. Install WSL 2 with Ubuntu 24.04:

   ```powershell
   wsl --install -d Ubuntu-24.04
   ```

3. Restart Windows when the command tells you to.
4. Open Ubuntu 24.04 from the Start menu. Set a Linux user name and a password.
5. In a normal PowerShell, check the version:

   ```powershell
   wsl -l -v
   ```

   The line of `Ubuntu-24.04` must show `2` in the column `VERSION`. If it shows `1`, run
   `wsl --set-version Ubuntu-24.04 2`.

All later commands of this guide run inside WSL (in the Ubuntu terminal), except where the
guide says PowerShell.

## Install the tools inside WSL

Install the Linux tools inside WSL. A tool that you installed on the Windows side is a
different program. crewboard in WSL does not use it.

1. Install `git`, `curl` and `tmux`:

   ```sh
   sudo apt update && sudo apt install -y git curl tmux
   ```

2. Install `gh` from the official apt repository of the GitHub CLI. Follow
   [Installing gh on Linux](https://github.com/cli/cli/blob/trunk/docs/install_linux.md)
   (Debian and Ubuntu).
3. Log in to GitHub. The login of `gh` on Windows does not count in WSL.

   ```sh
   gh auth login
   ```

4. Install crewboard as [Install](install.md#install-in-one-line) says:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/arconsis/crewboard/main/install.sh | bash
   crewboard --version
   ```

   The script picks `x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu` (Windows on Arm).
   Upgrade later with `crewboard update`.

## Keep the repos in the Linux file system

Clone the repos and make the work dirs of the agents in your Linux home, for example
`~/src/<repo>` or `~/crew/<initiative>-dev2`. Do not use a path under `/mnt/c`.

- Speed: git and the build tools are much slower on `/mnt/c`.
- File modes: `/mnt/c` can lose the executable bit of a script.
- Line endings: a repo that Git for Windows also changes can get CRLF line endings.

Leave `core.autocrlf` unset in WSL. git in WSL does not read the config of Git for Windows.

To open a file with a Windows editor, use the path `\\wsl.localhost\Ubuntu-24.04\home\<user>\...`.

## Install the runtime inside WSL

Install the Linux version of the runtime inside WSL, not the Windows version. crewboard in WSL
does not see a Windows install.

- **Claude Code:** follow [Set up Claude Code](https://code.claude.com/docs/en/setup) for
  Linux. Then log in once in the WSL terminal.
- **Codex:** follow [the Codex README](https://github.com/openai/codex) for Linux. Then log in
  once in the WSL terminal.
- **GitHub Copilot CLI:** it needs Node.js 22 or newer inside WSL. Install Node.js with nvm or
  from NodeSource. Then follow
  [Installing GitHub Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli),
  for example `npm install -g @github/copilot`.

Check that the runtime is the Linux program. The path must not start with `/mnt/c`:

```sh
command -v claude codex copilot
```

WSL adds the Windows `PATH` to the Linux `PATH` by default. If the check finds a Windows
program, remove that program, or set `appendWindowsPath = false` in the section `[interop]` of
`/etc/wsl.conf` and restart WSL (`wsl --shutdown` in PowerShell).

Then link the skill into the runtime:

```sh
crewboard skill install
```

Now do the normal steps of the [Agents guide](agents.md#join-an-agent).

The Copilot CLI gets the skill, but crewboard has no wake for it. `agent add --runtime` and
`wake --runtime` take only `claude`, `codex` or `hermes`. See the
[support matrix](agents.md#supported-runtimes).

## Scheduled wakes

An unattended agent needs a scheduler that runs `crewboard wake` every few minutes
([The loop](agents.md#the-loop)). WSL stops a distribution when no process runs in it, after
about 15 seconds by default. A systemd timer or a cron job inside WSL does not fire while WSL is
stopped. Use one of two ways.

Windows sleep stops the wakes in both ways. Keep the machine awake while the agent works.

### Way A (recommended): Windows Task Scheduler starts the wake

`crewboard wake install` writes a wrapper script. Each scheduler unit runs the same command:
`/bin/bash <wrapper>`. The wrapper holds the `PATH` of the shell that ran `wake install` and the
options of the wake. A Windows task runs that command through `wsl.exe`. WSL starts for the run
and stops after it.

1. Make sure that `crontab` exists in WSL. If it does not, install it:

   ```sh
   command -v crontab || sudo apt install -y cron
   ```

2. Run `wake install` in WSL with `--scheduler cron`, with the options of your runtime
   ([unattended-claude.md](runtimes/unattended-claude.md#the-short-path),
   [codex.md](runtimes/codex.md)). For example:

   ```sh
   crewboard wake install --scheduler cron --runtime claude \
     --agent-dir ~/.config/crewboard/agents/<agent-dir> \
     --env-file ~/.config/crewboard/<initiative>.env --work-dir <work-dir> \
     --shim-dir ~/.config/crewboard/agents/<agent-dir>/bin
   ```

   `agent add --install-wake --scheduler cron` does the same for a new dev agent. A headless
   coordinator uses `wake install --tick` ([Headless coordinator](runtimes/unattended-claude.md#headless-coordinator)).
3. Note the wrapper path. It is
   `<agent-dir>/crewboard-<initiative>-<agent-dir>-wake.sh`. Print the full path:

   ```sh
   /bin/ls ~/.config/crewboard/agents/<agent-dir>/*-wake.sh
   ```

4. In PowerShell (no administrator rights), make the task. Use the full Linux path of the
   wrapper and your interval:

   ```powershell
   schtasks /Create /TN "crewboard <initiative>-<agent-dir>" /SC MINUTE /MO 5 /IT `
     /TR "wsl.exe -d Ubuntu-24.04 -- /bin/bash /home/<user>/.config/crewboard/agents/<agent-dir>/crewboard-<initiative>-<agent-dir>-wake.sh"
   ```

   `/IT` is "Run only when user is logged on". It is the simple choice: it needs no stored
   password. Your Windows user must stay logged in. "Run whether user is logged on or not"
   needs the stored password of your Windows account.
5. Check the task in the Task Scheduler app. On a laptop, clear "Start the task only if the
   computer is on AC power" in the tab Conditions, if you want wakes on battery.
6. After the first run, read the log in WSL:

   ```sh
   tail -n 20 ~/.local/state/crewboard/agents/<initiative>-<agent-dir>/wake.log
   ```

Notes:

- The task runs as the default user of the distribution. That must be the user who ran
  `wake install` and logged in to the runtime.
- The `/TR` text of `schtasks` can have at most 261 characters. For a longer path, make the task
  in the Task Scheduler app: program `wsl.exe`, arguments `-d Ubuntu-24.04 -- /bin/bash <wrapper>`.
- A console window can open for a short time on each run.
- `--scheduler cron` also adds a crontab line. It fires only while WSL runs and cron runs. The
  lock of the agent stops two wakes of one agent from overlapping.
- Run `wake install` again after a change. The wrapper path stays the same, so the task stays
  correct. `crewboard wake uninstall` removes the wrapper: delete the task too
  (`schtasks /Delete /TN "crewboard <initiative>-<agent-dir>"`).

### Way B: systemd in WSL, and WSL keeps running

1. Turn on systemd in WSL. Some Ubuntu images have it on already. Check `/etc/wsl.conf`. It must
   contain:

   ```ini
   [boot]
   systemd=true
   ```

2. Restart WSL. In PowerShell:

   ```powershell
   wsl --shutdown
   ```

3. In WSL, check that the systemd user manager works:

   ```sh
   systemctl --user show-environment
   ```

4. Run `crewboard wake install` as on Linux. `--scheduler auto` picks systemd when that command
   works. Run `loginctl enable-linger "$USER"` if the install prints it. The linger notes of the
   [Agents guide](agents.md#the-loop) apply in WSL only with systemd on.
5. Keep WSL running. In `%UserProfile%\.wslconfig` on Windows, turn off the idle shutdown of a
   distribution (see [the WSL settings](https://learn.microsoft.com/en-us/windows/wsl/wsl-config)):

   ```ini
   [general]
   instanceIdleTimeout=-1
   ```

   Run `wsl --shutdown` once, so that WSL reads the file. An older WSL does not know this key.
   Run `wsl --update` first.
6. Start WSL when you log in to Windows. In PowerShell:

   ```powershell
   schtasks /Create /TN "start WSL" /SC ONLOGON /TR "wsl.exe -d Ubuntu-24.04 --exec /bin/true"
   ```

   Without step 5, use `--exec sleep infinity` instead of `--exec /bin/true`. The task then keeps
   one process in WSL, and its console window stays open.

## The owner machine on Windows

The owner commands run in WSL as on Linux. Install `gh` and crewboard inside WSL, and log in to
`gh` as you. An interactive coordinator runs in a WSL terminal that stays open, for example in
`tmux`. If you close the last WSL terminal and nothing else runs, WSL stops, and the coordinator
stops with it.

## Projects that need Windows tools

Some projects need Windows tools for their checks, for example MSBuild, Visual Studio, or tests
that run only on Windows. WSL is not a good fit for such a project. Native Windows agent hosts
are not supported yet. Open an issue in the crewboard repository and describe the project.

## What was tested

Nothing of this guide is tested end to end on a real Windows machine yet. The maintainers will
update this section after a test.

- The commands and the file names of crewboard come from the code of `wake install` and from
  the Linux guides.
- The WSL commands and settings come from the documentation of Microsoft. They did not run
  with crewboard.

Not tested: the install in WSL 2, a wake from Windows Task Scheduler, a systemd timer in WSL,
and each runtime in WSL.
