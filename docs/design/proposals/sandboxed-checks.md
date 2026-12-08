# Sandboxed checks

Status: proposal, 2026-12-02. Not approved. Nothing on this page is built. Each new key, flag
and output line is a change of the CLI contract and needs a decision of the owner.

This page has one design. It states what is true today, with the file that implements it. Then
it gives six options, a comparison, a recommendation in stages and the questions for the owner.
A fact that could not be checked has the mark "to verify" where it stands.

## Today

A check is a named command line of `checks` in `AUTHORITY.md`. Three callers run it, and all
three use the same code ([run_checks.rs](../../../src/ops/tickets/run_checks.rs), `run_job`,
`src/ops/tickets/run_checks.rs:677`):

- `verify --run-check` and `done --run-check` (`src/cli/review.rs:21`, `src/cli/dev.rs:61`).
- `crewboard check`, the run without a ticket (`src/ops/tickets/check.rs:211`).
- `tick --work-dir` of the headless coordinator, for a ticket whose signed Gate is
  `checks: <name>, ...` (`src/wake/steps.rs:280-294`, `docs/design/spec/agents.md:310-317`).

Facts that bind this design:

1. **The command line is fixed, the code is not.** The command lines come from `AUTHORITY.md`
   on the default branch. They run without a shell (`src/ops/tickets/run_checks.rs:9-11`).
   The files that the command runs are files of the PR (`docs/design/spec/ci.md:364`).
2. **The work directory.** The tool fetches the commit and makes a new git work tree of that
   commit (`src/ops/tickets/run_checks.rs:317-350`). The tree is a directory `tree` in the log
   directory of the run (`src/ops/tickets/run_checks.rs:723`). The log directory has mode 700
   (`src/ops/repeat_cmd.rs:211-216`) and is under `check-runs` in the state dir
   (`src/cli/mod.rs:96-103`). The check starts with the tree as its current directory
   (`src/ops/repeat_cmd.rs:315`).
3. **The work tree shares the `.git` directory of the checkout.** It is made with `git worktree
   add` (`src/ops/tickets/run_checks.rs:345-348`). The spec says that the check can write that
   `.git` directory (`docs/design/spec/ci.md:366`).
4. **The environment.** The environment is cleared. The check gets `PATH`, `HOME`, `USER`,
   `LOGNAME`, `LANG`, `LC_ALL`, `TMPDIR`, `TERM`, `SHELL` and the names of `check_env`
   (`src/ops/tickets/run_checks.rs:28-46`, `src/ops/tickets/run_checks.rs:409-421`).
   `check_env` refuses a GitHub token variable and each `CREWBOARD_` variable
   (`src/authority.rs:416-426`). `HOME` is the real home of the user.
5. **The user.** The check runs as the OS user of the caller. No user switch, no namespace and
   no sandbox call exists in the runner (`src/ops/repeat_cmd.rs:305-322`).
6. **The process group and the time limit.** The check runs in a process group of its own
   (`src/ops/repeat_cmd.rs:317-318`). At `check_timeout` the group gets a TERM and, 5 seconds
   later, a KILL (`docs/design/spec/ci.md:341-342`). A process that leaves the group is not
   stopped.
7. **The reset.** The work tree is removed after the run, also after a signal
   (`src/ops/tickets/run_checks.rs:306-312`). With `check_passes` from 2, the tree is reset
   between two runs: tracked files restored, untracked files removed, ignored files kept
   (`src/ops/tickets/run_checks.rs:806-813`). Nothing outside the tree is reset.
8. **The secrets in reach of that user.** The config dir holds the agent config, the signing
   key and the state cache (`docs/guides/headless-setup.md:68`). The key file is
   `agents/<agent-dir>/keys/<agent>` and the token is in an env file of the config dir
   (`docs/guides/headless-setup.md:76`, `docs/guides/headless-setup.md:87`). The env file is
   read by crewboard and must have a private mode (`src/agent_env.rs:1-14`,
   `src/agent_env.rs:160`). A private mode does not stop a process of the same user.
9. **The documented limit.** "It is no sandbox." The check can read the files of the user,
   also the signing key of the coordinator and the login of `gh`
   (`docs/design/spec/ci.md:364-368`, `src/ops/tickets/run_checks.rs:14-16`). The README and
   the guide for decision makers say "No sandbox" (`README.md:141`,
   `docs/guides/for-decision-makers.md:121-122`).
10. **The guards that exist.** `verify --run-check` is refused in a headless config dir
    (`src/cli/scope.rs:117-121`). An unattended run starts no check when a file of a command
    line is not in `protected_paths` (`src/ops/tickets/run_checks.rs:728-734`). A PR that
    changes a protected path gets no run (`docs/design/spec/ci.md:372-373`).
11. **The locks isolate time, not rights.** The wake lock and the host lock stop two holders
    at the same time (`src/wake/lockdir.rs:1-17`, `docs/design/spec/host-lock.md:13-19`).
12. **A path without a local run exists.** `--run-check` is refused in `ci_mode: ci`
    (`docs/design/spec/ci.md:319`). There the evidence is a CI run that crewboard reads from
    GitHub (`src/services/ci_evidence.rs:244`).

## The problem and the threat model

A check runs code of a pull request with the rights of the user who holds the signing key and
the token of the coordinator. The check proves a result, and at the same time it gives the PR
code the power of the verifier.

**What PR code can do today in a check:**

- Read the signing key and sign a message as the coordinator (fact 8, fact 9).
- Read the token file, the login of `gh`, SSH keys and each other file of the user (fact 9).
- Call the GitHub API with that token: merge a PR, edit a board field, post a comment
  (`docs/guides/headless-setup.md:401-403` says this for each process of the headless user).
- Write the shared `.git` directory: a hook or a config value that runs later as the user
  (fact 3).
- Write the home: a toolchain cache, a shell profile, a scheduled job. That code runs after the
  check ended.
- Send data to each host on the network. No rule limits the network.
- Start a process that leaves the process group and runs after the time limit (fact 6).
- Read the keychain of the user on macOS, if the session is unlocked (to verify).

**Who the attacker is:**

1. **A compromised or confused agent.** A dev agent that a text in an issue or a file steers.
   It opens a PR whose test code reads the key. This is the main case: the dev is a member of
   the crew, so its PR reaches a check with no person in between.
2. **A malicious contributor PR.** A person outside the crew. A check runs only for a ticket
   in Review with a `done` of a crew agent, so this attacker needs an agent that takes the
   code over. That makes case 2 a form of case 1.
3. **A poisoned dependency.** The PR is honest. A package that the check downloads or builds
   runs an install script. The author of the PR and the reviewer see nothing in the diff.

**What is at stake.** The signing key and the token of the verifier are the trust root of a
verify result. With both, PR code can write a passing verify for its own PR. With
`coordinator_may_merge` it can cause a merge.

## Goals and non-goals

Goals:

1. A check cannot read the signing key, the token file, the login of `gh` or SSH keys.
2. A check cannot write outside its work tree and a temp directory of the run.
3. The owner states the lowest isolation level in `AUTHORITY.md`. A host that cannot give that
   level runs no check (fail closed, `check-not-run`).
4. The signed verify line names the isolation level of the run.
5. `doctor` names the level that a host can give, before any run.
6. An existing board works after the upgrade without a change.
7. macOS, Linux and WSL 2 have an answer. Native Windows has none and needs none
   (`docs/guides/windows.md:10-13`).

Non-goals:

- A sandbox for the agent runtime. crewboard does not run or sandbox the agents
  (`docs/design/spec/overview.md:21`). This page is about checks only.
- A proof against a coordinator that wants to cheat. The coordinator chooses the host
  (`docs/design/spec/ci.md:369-370`).
- A fix for a check that the PR changes. That is the job of `protected_paths`
  (`docs/design/spec/ci.md:371-376`).
- Protection against a kernel fault or a fault of the sandbox tool itself.
- Resource limits (CPU, memory, disk). `check_timeout` stays the only limit in this design.

## Options

### A. Environment scrub only

The run keeps the user but changes the environment: `HOME` and `TMPDIR` point to an empty
directory of the run, and the list of kept variables stays short.

- **Protects:** a tool that finds its secret through `HOME` (`gh`, `git` credential config,
  an SSH client) finds nothing. A write to the home goes to the temp directory.
- **Does not protect:** each file stays readable by its absolute path. The key, the token
  file and the shared `.git` directory stay in reach. The network is open.
- **Cost to build:** small. One change in `run_one`.
- **Cost to run:** a toolchain that lives in the home (a per-user compiler install, a package
  cache) does not start, or downloads everything again. Most boards need `check_env` entries
  or a host setup change.
- **Platforms:** macOS, Linux, WSL 2.
- **Fails closed:** it has nothing to fail. It cannot detect that it protects nothing.

### B. A separate OS user for checks

The host has one more user, for example `cb-check`. crewboard starts each check as that user,
through a `sudo -u` rule without a password. The config dir and the home of the caller have a
mode that keeps that user out.

- **Protects:** the files of the caller that have a private mode: key, token file, login of
  `gh`, SSH keys. A write to the home of the caller fails.
- **Does not protect:** each file that is readable by all users. The network is open. The
  check user keeps its own home, so one check can leave code for the next check. The work
  tree must be readable and writable by both users, and the shared `.git` directory needs a
  second answer (a clone in place of a work tree).
- **Cost to build:** medium. A user switch, a handover of the tree, a kill of the processes of
  the check user at the end, and a setup check in `doctor`.
- **Cost to run:** high per host. An administrator creates the user and the `sudo` rule, and
  installs the toolchains for that user (compare `docs/guides/headless-setup.md:60-103`).
- **Platforms:** macOS, Linux, WSL 2. All need administrator rights once.
- **Fails closed:** yes. No rule or no user gives an error of `sudo`, and the check does not
  start.

### C. An OS sandbox per platform

crewboard starts each check inside a sandbox of the OS, as the same user and with no
administrator rights.

- **macOS (chosen for stage 2):** `sandbox-exec` with a Seatbelt profile that crewboard writes.
  The command exists on macOS 27.2 at `/usr/bin/sandbox-exec`, and its man page marks it
  "DEPRECATED" (checked on one host, 2026-12-02). Apple names no removal date, and the profile
  language is not a documented public interface. Measured on 2026-12-05 on macOS 27.2.1 (arm64):
  a profile that denies every read of file content and allows only listed paths runs `git`,
  `python3` and `sh`; it denies the home, writes outside the listed dirs, every IP socket (TCP
  out and TCP bind on `127.0.0.1`) and the keychain service (`com.apple.SecurityServer`), and
  keeps local Unix sockets. The start costs about 27 ms. Of the rules for the same operation the
  last one wins, but a rule for `file-read-data` is not changed by a later rule for
  `file-read*`, so every rule of the profile names the same operations. `xcrun` (behind
  `/usr/bin/git`) keeps one cache file in the temp dir of the user; the profile allows that file
  only.
- **Linux, first way (chosen for stage 1):** Landlock, set by crewboard in the child before
  `exec`. It needs no other program and no administrator. File rules exist from the first
  Landlock ABI (kernel 5.13). TCP bind and connect rules need ABI 4 (kernel 6.7); UDP stays
  open. Signal and abstract socket scopes need ABI 6 (Linux 6.12). Landlock does not hide a
  path, it denies the access. Measured on 2026-12-05 on a default Ubuntu 24.04.5 LTS host
  (kernel 7.0, arm64): Landlock is in the active list of security modules. Whether the default
  WSL 2 kernel has Landlock on: to verify.
- **Linux, second way (later, optional):** `bwrap` (bubblewrap) with a new mount, PID and
  network namespace. It needs unprivileged user namespaces. Measured on the same Ubuntu 24.04
  host (bubblewrap 0.9.0, `kernel.apparmor_restrict_unprivileged_userns = 1`): every variant
  fails, with `setting up uid map: Permission denied`, or with `loopback: Failed RTM_NEWADDR`
  when the network is unshared. It works there only after an administrator installs an
  AppArmor profile for `bwrap`. Whether the default WSL 2 kernel allows user namespaces: to
  verify.
- **Protects:** reads of the home (only an allow list of toolchain paths is readable), writes
  outside the work tree and the temp directory, and the network when the profile denies it.
  A PID namespace on Linux also ends each process of the check with the sandbox.
- **Does not protect:** against a fault in the kernel or the sandbox. On macOS a process can
  leave the process group but not the sandbox; the kill at the end stays as weak as today.
  The macOS profile denies the keychain service (measured on 2026-12-05); other system services
  that a check can call stay open.
- **Cost to build:** high. Two back ends with different models, a profile to maintain, and
  tests on each platform. macOS has no CI runner in this project, so that back end is tested
  by a local gate only.
- **Cost to run:** low. No image, no daemon, a start cost of milliseconds (about 27 ms
  for `sandbox-exec` on macOS, measured on 2026-12-05). The owner must list the toolchain paths that a check may read.
- **A sandbox inside a sandbox:** an agent runtime can run in a Seatbelt sandbox itself
  (`docs/guides/runtimes/codex.md:72-75`). Measured on 2026-12-05: `sandbox-exec` inside
  `sandbox-exec` fails with `sandbox_apply: Operation not permitted`. So `done --run-check` and
  `check` of such a dev cannot reach this level, and the probe says so.
- **Fails closed:** yes, if crewboard probes first. The probe runs a fixed command in the
  sandbox that tries to read a canary file outside it. A failed start or a readable canary is
  `check-not-run`.

### D. A container per check

crewboard starts each check with `docker run` or `podman run`: the work tree as the only
mounted directory, an image that the owner names, no network or a named network.

- **Protects:** the file system of the host except the mounted tree, the processes of the
  host, and the network when it is off. The image fixes the toolchain, so the result depends
  less on the host.
- **Does not protect:** against a mount of the Docker socket or a privileged flag (crewboard
  must never pass one). A rootful Docker daemon gives each user of its group the rights of
  root on the host; that is a risk of the host setup, not of the check. An allow list for the
  network is not a feature of the container tool: it needs a proxy, which is a second design.
- **Cost to build:** medium. One back end for both tools, with a fixed argument list.
- **Cost to run:** high. An image per repo to build and to keep current, a pull on each new
  host, slower starts, and cold caches unless a cache volume is mounted (a cache volume is a
  way for one check to poison the next). On macOS and on WSL 2 the container runs in a Linux
  VM, so a check of macOS code cannot run this way. The licence terms of Docker Desktop for
  large companies: to verify.
- **Platforms:** Linux native. macOS and WSL 2 through a VM, for Linux targets only.
- **Fails closed:** yes. No daemon, no image or a failed start is `check-not-run`.

### E. Checks only in CI

No check runs on an agent host. The board uses `ci_mode: ci`. The checks are jobs of a
workflow, and crewboard reads the result from GitHub (fact 12). This option exists today.

- **Protects:** every secret of every agent host. PR code never runs there. The runner is a
  fresh VM of GitHub or a runner that the company controls.
- **Does not protect:** the secrets that the workflow gives to its jobs, and a workflow file
  that the PR changes (the workflow directory is a matter for `protected_paths`). A
  self-hosted runner that is not ephemeral has the problem of this page again.
- **Cost to build:** none for the core. Optional: `doctor` and `init` name this mode as the
  recommended one for a company.
- **Cost to run:** CI minutes and the wait for a run. A check that needs a device or a
  licence of one host cannot move. `--must-fail-at` and `check_passes` have no CI form today.
- **Platforms:** all, the host OS does not matter.
- **Fails closed:** yes. No readable green run is no pass (`src/services/ci_evidence.rs:126`).

### F. A remote or ephemeral VM runner

crewboard sends the commit to a VM that lives for one run and reads back the exit code and the
log.

- **Protects:** the same as E, with the strongest boundary, and a macOS VM can run macOS code.
- **Does not protect:** the credentials that start the VM. They are a new secret on the host.
- **Cost to build:** very high. A protocol, a VM image, a provider per platform, and a new
  trust question: who proves that the VM ran this commit.
- **Cost to run:** high. VM start time, cloud cost or a large image on each host.
- **Platforms:** depends on the provider. No common tool covers macOS, Linux and WSL 2.
- **Fails closed:** yes. No VM is `check-not-run`.

## Comparison

| | A env scrub | B check user | C OS sandbox | D container | E CI only | F VM runner |
|---|---|---|---|---|---|---|
| Key and token file safe | no | yes | yes | yes | yes | yes |
| Other files of the home safe | no | by mode | yes | yes | yes | yes |
| Shared `.git` safe | no | needs a clone | yes | yes | yes | yes |
| Network limited | no | no | yes | on or off | by the runner | by the provider |
| Stops code that stays on the host | no | in part | yes | yes | yes | yes |
| Needs administrator rights | no | yes | no (Linux: maybe) | for the tool | no | depends |
| macOS code on macOS | yes | yes | yes | no | yes (paid runner) | with a macOS VM |
| Linux and WSL 2 | yes | yes | yes (to verify) | yes | yes | depends |
| Cost to build | small | medium | high | medium | none | very high |
| Cost to run | medium | high | low | high | medium | high |
| Fails closed | no | yes | yes, with a probe | yes | yes | yes |

## Recommendation

Ship E as the answer for a company now, build C as the local level, add D later for teams that
already use containers. Do not build A as a level of its own, and do not build B or F.

Reasons:

- E has no build cost and the strongest boundary that exists today. A company has CI.
- C is the only local option that needs no administrator, no image and no daemon, and that
  runs macOS code on macOS. Its build cost is the highest, so it comes in stages.
- A gives a false sense of safety when it has a name. Its useful part (a temp `HOME`) is a
  part of C and D.
- B moves the cost to each host administrator and leaves the network open.
- F is a product of its own. E with ephemeral runners covers the need.

### Staged path

Status (2026-12-05): the owner accepted the recommended answers to the questions below. Stage 0
is built: `doctor` prints the `check isolation` line and `doctor --setup` the warning. The Linux
back end of stage 1 is Landlock, not `bwrap`: a measurement on a default Ubuntu 24.04 host showed
that `bwrap` needs an administrator there and Landlock does not (option C). The owner left that
choice to the maintainers on the same day. Stage 1 is built for Linux: the keys
`check_isolation`, `check_network` and `check_read` (the last two came forward from stage 2,
because a sandboxed check needs a readable toolchain to be usable), the Landlock back end, the
clone without hardlinks, the empty `HOME`, the isolation clause in the verify line, and the
rule of `merge` and `tick`: with the key at `sandbox`, a tool-run line without the clause does
not count (an older binary ignores the key and runs the checks as the host user). Stage 2 is
built for macOS on the same day: the back end `sandbox-exec` with a profile that crewboard writes
from the same policy, a probe that applies a real profile and reads a canary file, and the clause
`isolation sandbox(seatbelt, network off)`. The profile also denies the paths of the secret dirs
when a read path holds them or links to them.

Status (2026-12-08): a security check found two ways out of the sandbox of stages 1 and 2
(crewboard 0.23.0 to 0.24.1), both measured with a probe that wrote a marker file outside:

- macOS: the profile allowed every service of the system. A check built an app in its clone and
  started it with `open`; LaunchServices ran it outside the sandbox. The check could also read
  the pasteboard.
- Linux: Landlock does not control a connect to a Unix socket (ABI 8, kernel 7.0). Over the bus
  socket of the user, `systemd-run --user` ran a command outside the sandbox; the sockets of
  Docker and of the GPG agent were in reach, and UDP was open with the network off.

The fix (0.24.2, generation 2 of the rules):

- macOS: the profile denies by default. It allows process start and signals inside the sandbox,
  the file rules of the policy, a list of nine system services (names of users, notifications,
  the log, the temp dir, the check of a TLS certificate; four more with the network), a Unix
  socket only below the write paths, and IP sockets only with the network. The list was found by
  test: `git`, `cc`, `python3` with `multiprocessing`, `cargo test` and `curl` over HTTPS run.
- Linux: a seccomp filter denies `socket` for every family but IPv4, IPv6 and netlink with the
  network, and for every family without it; it denies `io_uring_setup` and every syscall of
  another architecture. `socketpair` stays. Landlock has no path rule for a Unix socket, so the
  filter cannot allow one in the work tree only: a check that needs a Unix socket does not run
  in the sandbox on Linux. No opt-in key exists for it, because the key would open the same way
  out again.
- Both: `/dev` is not readable as a whole and no rule names a terminal; the device files are
  `null`, `zero`, `random` and `urandom` (Linux also `full`).
- With the network on Linux, the file that `/etc/resolv.conf` links to is readable (on a host
  with systemd-resolved it is in `/run`, and a name lookup failed without it since 0.23.0).
- The verify line names the generation (`gen 2, ...`), and `merge` and `tick` do not count a
  line of generation 1 on a board with `check_isolation: sandbox`.
- The probes are tests now: on macOS the app that must not start, the pasteboard and a socket
  outside the write paths; on Linux the socket families; on every OS the filter program, run by
  a small interpreter. Opening the macOS profile again makes the app test fail (checked).

Limits that stay: a fault in the kernel or in a service that the list allows; on Linux before
kernel 6.12 a check can signal other processes of the user; `/proc` is readable on Linux (the
command lines of other processes); Python `multiprocessing` needs `/dev/shm` and does not run
in the Linux sandbox.

| Stage | What ships | Contract change |
|---|---|---|
| 0 | `doctor` and `doctor --setup` print the isolation level of the host (today always `none`) and one warning when `checks` is set. The guides name `ci_mode: ci` as the mode for a company. | One new output line. No key. |
| 1 | The key `check_isolation` with the values `none` and `sandbox`. The Linux back end (Landlock). The probe. The level in the verify line. | Key, line clause. |
| 2 | The macOS back end (`sandbox-exec`). `check_network` and `check_read`. | Two keys. |
| 3 | The value `container` with `check_image`. `bwrap` as a second Linux back end, for a host whose administrator allows it. | One value, one key. |

### Proposed keys of `AUTHORITY.md` (all proposals)

| Key | Values | Without the key | Meaning |
|---|---|---|---|
| `check_isolation` | `none`, `sandbox`, `container` | `none` | The lowest level that a run of a check must have. A host that cannot give it refuses with `check-not-run`. A host may give a higher level. |
| `check_network` | `false`, `true` | `false` when the level is not `none` | A check may use the network. With `none` the key has no effect, and `doctor` says so. |
| `check_read` | a list of absolute paths, `~` allowed | empty | More directories of the host that a check may read (a toolchain, a read-only cache). A path in the config dir or the state dir of crewboard, in `.ssh` or in the config dir of `gh` is a parse error. |
| `check_image` | an image name with a digest | none | The image of the level `container`. A name without a digest is a parse error. |

The policy is in `AUTHORITY.md`, because that file is on the default branch and a PR that
changes it is for the owner. The mechanism is chosen by the host: crewboard takes the first
back end that passes the probe. No key of the host config is needed in stages 1 and 2.

Inside the sandbox, for each level above `none`:

- `HOME` and `TMPDIR` are a new empty directory of the run. It is removed with the work tree.
- The work tree is a clone without hardlinks in place of a `git worktree`, so the `.git`
  directory of the checkout is not in reach.
- Writes are allowed in the work tree and in that temp directory only.
- Reads are allowed for the system paths, the directories of `PATH` and the paths of
  `check_read`. The config dir and the state dir of crewboard are always denied.
- The log file is written by crewboard, outside the sandbox, as today.

### Proposed flags and output (all proposals)

- No new flag for `verify`, `done`, `check` or `tick`. The level comes from `AUTHORITY.md`
  only. A flag that lowers the level would be a way around the owner.
- `crewboard check --isolation <level>`: a dev may ask for a higher level than the key, to try
  a check before the owner raises the key. Never lower.
- The verify line gets one clause: `tool-run <host>: tests rc=0 12s; isolation sandbox(landlock 6);
  clean checkout of <sha>; logs <dir>`. The line already has an optional clause that older
  readers skip (`src/ops/tickets/run_checks.rs:1253`). A run with `none` writes no clause, so
  the line of an existing board stays byte for byte the same.

### How `doctor` reports the level

`doctor` (plain) prints one line, from a local probe with no network call:

```text
check isolation: none (AUTHORITY.md asks for: none). Checks run as user <user> with its files.
check isolation: sandbox, back end landlock ABI 6, TCP off (AUTHORITY.md asks for: sandbox). ok
check isolation: FAIL. AUTHORITY.md asks for sandbox; this host has no back end (landlock: not
  in the active security modules). No check runs on this host. Fix: <one command or one doc link>
```

`doctor --setup` adds one check line with `ok`, `FAIL` or `skip`, as its other checks
(`src/ops/doctor.rs:232-236`). With `checks` set and the level `none`, both modes print one
warning that names this page of the spec and `ci_mode: ci`. The warning never changes the exit
code, like the warning for unprotected check files (`src/ops/doctor.rs:267-281`).

### The default and the upgrade

- **The default is `none`.** A board without the key behaves as today. No run breaks after an
  upgrade, and no line of a signed message changes.
- **New boards.** The `init` template (`src/ops/init.rs:150`) gets a commented line
  `# check_isolation: sandbox`, next to `# check_env`. It turns nothing on.
- **The upgrade of a board.** The owner merges one PR that adds `check_isolation: sandbox`
  after `doctor` says `ok` on each host that runs checks. A host that is not ready then
  refuses with `check-not-run`, which is "no fault of the dev" (`docs/design/spec/ci.md:357`),
  so no ticket goes back to its agent for it.
- **An older binary.** An unknown key of `AUTHORITY.md` is only noted (`src/authority.rs:5`).
  An older binary therefore ignores `check_isolation` and runs the check as today. Its
  verify line has no isolation clause. So with the key above `none`, `merge` and `tick` of a
  new binary must not accept a `tool-run` line without a clause of the asked level.
- **The unattended tick.** Recommended for a later release with its own decision: `tick
  --work-dir` runs checks only when the level is above `none`. That is a behaviour change for
  boards that use a `checks:` Gate with the headless coordinator today, so it needs a notice
  one release before.

## Open questions for the owner

1. **Is E plus C the right pair, with D later and no B and no F?**
   Recommended: yes.
2. **Does stage 0 ship now, during the freeze, as measurement and docs?**
   Recommended: yes. It adds one output line and no behaviour.
3. **Linux first or macOS first for the sandbox back end?**
   Recommended: Linux first. Linux has CI runners, and Landlock needs no administrator (the
   measurement under option C moved the Linux back end from `bwrap` to Landlock).
   macOS follows when the "to verify" items of `sandbox-exec` are answered (answered and built
   on 2026-12-05).
4. **Is a deprecated `sandbox-exec` acceptable as the macOS back end?**
   Recommended: yes, with the probe at each run and `ci_mode: ci` as the fallback. If Apple
   removes it, the host fails closed and the board uses CI.
5. **Is the network off by default at each level above `none`?**
   Recommended: yes. A check that downloads packages needs `check_network: true`, and the
   owner then sees the choice in a PR. No allow list in this design.
6. **Does the default for a new board change to `sandbox` at some release?**
   Recommended: not before the back ends of both platforms ran on real boards for one release.
   Then at a release with a notice, for new boards only.
7. **Must the unattended tick refuse checks at the level `none`?**
   Recommended: yes, one release after stage 2, with a notice in the release before.
8. **Does the verify line carry the isolation clause?**
   Recommended: yes. A signed line that says how the check ran is evidence for an audit. A
   run with `none` writes no clause.
