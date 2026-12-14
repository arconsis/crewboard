# Upgrade

Do this on each machine. The skill and the binary come from one release (or one commit), so
upgrade both.

Before you start, read the `Upgrade:` lines of each release between your version and the new one
in [CHANGELOG.md](../../CHANGELOG.md). They say what changes for an existing setup and which step a
release needs once. For example, from 0.19.0 the root owner runs `crewboard init` once with the
own token and merges its pull request: this pins the root owner by the user id (`owner_id`).

**The stable line.** crewboard is 0.x. Release 0.26.0 starts a stable line: for four weeks
after it, until 2027-01-07, a 0.26.x release contains fixes only. It has no new command and
no change of the CLI contract. A security
fix can be the exception: 0.26.1 added `crewboard agent trust-checks`, because its fix needs it.
New work goes into the releases after 0.26; the latest of them is the current release.
Until 2027-01-07 a security fix goes into the current release and into the
latest 0.26.x release. Update every
host of a crew together, to the same release, also inside the stable line. `crewboard update` installs the
latest release. A crew that stays on 0.26 names the release:
`crewboard update --release v0.26.4`
([release policy](../../SECURITY.md#release-policy)).

**A known limit of 0.26.x.** In 0.26.x, `status`, `audit` and `retro` without `--since` stop
with `list too long` on a repository with more than 5000 issue comments. This fix is not in
the stable line. It is in the releases from 0.27.1 on: update to the current release.

1. Stop the agents of the host. Disable each wake unit (`systemctl --user disable --now
   <unit>.timer`, `launchctl bootout ...`, `hermes cron pause <job-id>`, or remove the crontab
   line). Stop the Monitor of an interactive agent. Wait until no wake runs
   (`ls ~/.local/state/crewboard/agents/*/` shows no `wake.lock`). The upgrade replaces the
   binary that a running wake calls, and `crewboard skill install` replaces the Markdown
   files of the skill that a running agent reads.
2. Upgrade with `crewboard update`. It downloads the latest release, checks the
   checksum, the build attestation (from 0.24.3, with `gh` 2.49 or newer and a login; see
   [Install](install.md)), the tarball and the version of the new binary, replaces the running binary, and
   runs `crewboard skill install` with it. All runtimes link to one shared copy, so one run
   updates them all. Nothing changes if a check fails.

   ```sh
   crewboard update --check      # what would change: installed version, target, source, new version
   crewboard update              # the latest release
   crewboard update --release v0.6.0   # a given release (v0.6.0 is the first public release)
   ```

   `crewboard update` needs a release for your host (macOS, or glibc Linux; arm64 or x86-64). It does
   not downgrade on its own: if the latest release is older than the installed version, it says
   so and changes nothing. A build of `main` reports the number of the last release. It keeps no backup; to go back, run `--release <old tag>`.

   The checksum in `SHA256SUMS` protects against a corrupted or wrong download. It does not
   prove who built the file: the trust comes from the repository and the token holder. The
   command replaces the file in place. For a binary that a package manager owns, it refuses
   with `update-package-managed` and changes nothing (see
   [Upgrade a package install](#upgrade-a-package-install)).

   For a private fork or mirror, GitHub needs a token with read access to the repo. Pass it for the
   run: `GH_TOKEN=$(gh auth token) crewboard update`. `crewboard update` reads `GH_TOKEN`, else
   `GITHUB_TOKEN`, and never prints it. Without a token GitHub allows 60 API calls an hour per IP address, so give a fleet run a token. Use `--repo OWNER/NAME` for a fork.

   Without network, or for a build of a commit on `main`, give `--from` a directory that holds
   `SHA256SUMS` and the tarball `crewboard-<version>-<target>.tar.gz` of the host (a downloaded
   release, or the artifact `crewboard-build` that the build workflow makes for each commit on `main`):

   ```sh
   gh run download <run-id> -n crewboard-build -D /tmp/cb-build
   crewboard update --from /tmp/cb-build
   ```

   If the installed binary is too old to have `update`, run the one-line install again
   ([install.md](install.md)). It replaces the binary and the skill, and links every runtime that
   it finds on the host.

   From a source clone, build crewboard itself (this needs Rust) and install the skill with the new binary:

   ```sh
   git -C ~/src/crewboard pull && cargo install --path ~/src/crewboard --locked --force
   crewboard skill install --runtime claude
   ```

   Update between wakes: a wake that runs while the binary or the scripts change keeps the old
   code until it ends, and `crewboard wake` is a new command that an old binary does not have. A
   `wake.lock` with a live pid means a wake is running (the log says when it ends).
3. Start the agents again: enable each wake unit. An interactive agent runs `crewboard resume` (in its agent
   environment) and starts its Monitor again with the line that `resume` prints.

To upgrade several hosts and accounts, run the steps above on each one, for example over `ssh`
from a script of your own: the install is idempotent, so a repeated run is safe.

## After an upgrade to 0.26: the lists that an operator confirms

From 0.26.0, an agent host runs the command lists of the board file (`smoke_cmd`,
`required_tools`) only after the operator of the host confirmed them. From 0.26.1, the same
holds for the `checks` of `AUTHORITY.md` and their sandbox settings. Do this once on each
agent host after the upgrade:

1. Start each agent again (step 3 above). The first `start` or `resume` records the two lists
   that are current and prints them. It asks no question.
2. Read the two lists. These commands print them again:

   ```sh
   crewboard agent trust-toolchain --agent-dir <agent-dir>
   crewboard agent trust-checks --agent-dir <agent-dir>
   ```

3. If a list has a command that you do not know, stop the agent and ask the owner.

After this, a changed list does not run on the host. The agent or the check stops with a
refusal that prints the new list and the confirm command. A person runs that command in a
terminal on the host; an agent and a wake cannot. The owner tells the operators before a merge
that changes one of the lists
([command list](agents.md#an-agent-stops-with-toolchain-changed),
[checks list](agents.md#a-check-is-refused-with-checks-changed)).

## Upgrade a package install

Stop the agents first and start them again after, as in steps 1 and 3 above. Then upgrade with
the package manager that installed crewboard:

```sh
brew upgrade crewboard                          # Homebrew
sudo apt install --only-upgrade crewboard       # a .deb from an apt repository
sudo dnf upgrade crewboard                      # an .rpm from a dnf repository
crewboard skill install                         # always, as each user that runs an agent
```

For a package file that you downloaded, install the new file of the release:
`sudo apt install ./crewboard_<version>_<arch>.deb` (`<arch>`: `amd64` or `arm64`) or
`sudo dnf install ./crewboard-<version>-1.<arch>.rpm` (`<arch>`: `x86_64` or `aarch64`).

The package manager replaces only the binary. The shared skill copy in
`~/.config/agent-skills/crewboard/` keeps the old version until you run
`crewboard skill install`. `crewboard doctor` warns when the two versions differ.

`crewboard update` refuses a package install with `update-package-managed`. It finds one by the
real path of the binary. A path in a Homebrew `Cellar` is a package install. A binary in
`/usr/bin` is one only when a deb or rpm package installed it: the dpkg file list of crewboard
names the path, or `rpm -qf` finds its package. A binary that you copied to `/usr/bin` is
updated as before. A binary in `/usr/local/bin` or `~/.local/bin` counts as a manual install.
These channels start with the first release that ships them.

## Set a minimum version

An old binary on one host is a risk for the whole crew: it does not follow a registry move, it
drops lines that a newer coordinator writes, and it erases state that a newer version keeps.
`min_version` in `.crewboard.toml` stops such a binary before it writes
([Minimum version](../design/spec/board.md#minimum-version)).

1. Upgrade every host. `crewboard status` shows the version of each agent after its next
   `start` or `resume` (`crewboard=<version>`; `?` for a build that does not report it).
2. Raise the key in a pull request to the default branch, and merge it:

   ```toml
   min_version = "0.26.0"
   ```

3. Each agent reads the key at its next `start` or `resume`. From then on, a binary below the
   minimum refuses every agent command with `version-too-old`. The agent stops and does not
   update itself: the person who runs the host runs `crewboard update`. Your own commands only
   print a warning. `crewboard status --check` names each agent whose last `start` ran a
   version below the minimum ([Health check](owner.md#health-check)).

Use the number of a release that exists (`X.Y.Z`) and that every host has. A host with a build
of `main` reports the number of the last release, so a minimum above that release refuses it.
If the value is too high, lower it in a new pull request: a refused agent reads the file again
at its next command and goes on.

The key binds only a version that knows it. An older crewboard ignores the key, so it is no
guard against a host that was never updated: find that host with `crewboard status` and
`crewboard --version`. A rerun of `crewboard init` keeps the key.

## Before the owner moves the registry

`crewboard registry-move` moves a registry issue that is near the GitHub limit of 2500 comments
to a new issue ([Move the registry before it is full](registry.md#move-the-registry-before-it-is-full)).
Every host of the crew needs a version with the registry chain before the owner runs it. An
older crewboard reads and posts in the first registry issue only: nobody reads its posts after
the move, and it does not see a reject that is posted in the new issue. An older crewboard
that saves the state file of an agent also erases the memory of the chain there
(`registry_chain_seen`), so do not go back to an older version on a host after the move. So
upgrade every host first, check with `crewboard --version` on each, and only then move the
registry. To keep an older binary out after that, [set a minimum version](#set-a-minimum-version).

## Boards of earlier builds

Release 0.6.0 is the first public release. A board that an earlier private build made is not
moved: start a new board with `crewboard init`. crewboard still reads an old board and its
signed messages without a crash, but it does not write the old forms any more. The old command
names, the old flag names, the field `Priority`, the Status option `Needs Human`, the State
`working`, the old Gate phrases (`CI green`, `CI only`), the `--heartbeat-interval` override and
the shell shims for `crewboard wake`, `lock` and `repeat` are gone. Use `Gate: ci`,
`assign <n> --order <number>`, `crewboard lock`, `crewboard repeat` and `crewboard wake install`,
and set `heartbeat_interval` in `.crewboard.toml`. A runner user without `crewboard` on the
`PATH` sets `CREWBOARD_BIN=<path of crewboard>`.

A board of 0.6.x needs one `crewboard init` rerun after the upgrade: it adds the Status option
`Dropped` and keeps every other option id. Run it without an identity flag: the rerun keeps the
identity mode and every key of the board config (see
[Agent accounts](owner.md#agent-accounts)). Until then `close --why` is refused with
`dropped-option-missing`.

## See the versions

- `crewboard --version` prints the version of the binary.
- `crewboard status` prints the version of each agent (`crewboard=<version>`): the binary of its
  last `join` or `start`.
- `crewboard skill install` prints `skill version:` (the one in the binary) and
  `installed skill version:` (the copy in `~/.config/agent-skills/crewboard/`). Or run
  `grep -m1 '  version:' ~/.config/agent-skills/crewboard/SKILL.md`.
- `crewboard doctor` prints the version of the copy and a warning when it differs from the
  binary: `skill copy <x> differs from crewboard <y>: run crewboard skill install`.
- The binary and the skill of one commit have the same version (a test checks it). The
  version of the [specification](../design/spec/README.md) (0.3) is a different number: it counts
  changes of the protocol, not releases.
