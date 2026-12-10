# Contributing

This page tells you how to change crewboard itself. If you only run an initiative, read
[docs/guides/owner.md](docs/guides/owner.md) instead. For the map of the code, read
[docs/design/architecture.md](docs/design/architecture.md). For the behaviour, read the specification in [docs/design/spec/](docs/design/spec/README.md).

## Build

You need Rust 1.89 or newer (`rust-version` in `Cargo.toml`; edition 2024) and a C compiler:
the TLS library (`aws-lc-sys`) builds C code. On some targets it also needs `cmake` or NASM.
Rust is the language of crewboard itself, to build and test it. The projects that use crewboard
can be written in any stack; crewboard runs whatever their `.crewboard.toml` and tickets say.

The gate: run these before you push. CI runs the same commands. The repo is a Cargo workspace:
the binary `crewboard` at the root and the library crates under `crates/`. A plain command at the
root covers all of them (`default-members` in `Cargo.toml`); `--workspace` says so explicitly.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
```

CI also builds the workspace for Windows (the binary and the test targets; no clippy and no test
run there, because crewboard runs on Windows only in WSL 2). Code that is `#[cfg(unix)]` on one
side only can pass on a Mac and fail there. Type-check the Windows target on a Mac or Linux host
before you push such a change:

```sh
rustup target add x86_64-pc-windows-msvc
cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```

This checks types, names and lints. It does not link or run anything. The C build of
`aws-lc-sys` needs the Windows headers, which a Mac does not have. If the build script fails with
`windows.h file not found`, point it at stand-ins that only make empty files, because a type check
needs no object code. Set `CC_x86_64_pc_windows_msvc` to a shell script that writes an empty file
for its `-o` argument and exits 0. Set `AR_x86_64_pc_windows_msvc` to one that writes an empty file
for its `-out:` argument. Or install a real MinGW toolchain and use `x86_64-pc-windows-gnu`.
The `dead_code` lint is off on non-Unix hosts (`src/lib.rs`, `crates/host-lock/src/lib.rs`),
because the wake and lock engines have no command there.

The shell tests (see "Test tiers", item 3) need no built binary. Run them when you change
`install.sh` or anything under `scripts/`:

```sh
bash scripts/tests/test-install-release.sh
scripts/shellcheck.sh
```

The code has three lint rules that clippy enforces (`Cargo.toml`, `clippy.toml`): no `unwrap` or
`expect` outside tests, no `let _ =` that drops a `Result`, and no function over 150 lines.
`tests/layering.rs` keeps the module layers apart.

Tests that need no real GitHub use a fake GitHub on 127.0.0.1 (`tests/support/mod.rs`). The CLI
reads `CREWBOARD_API_BASE` and accepts only an `http://` loopback host. Only a build with debug
assertions reads it (the builds of `cargo test`); a release build ignores it and always uses
`https://api.github.com`.

Two tests prove interop with OpenSSH: crewboard signs and `ssh-keygen -Y verify -n crewboard`
accepts, and `ssh-keygen -Y sign` signs and crewboard accepts. If `ssh-keygen` is not in `PATH`
they print `SKIPPED` and pass. Set `CREWBOARD_REQUIRE_SSH_KEYGEN=1` to make a missing `ssh-keygen`
a failure (CI does this on Linux).

## Test tiers

Use the lowest tier that can prove your change.

1. **Offline tests.** `cargo test --locked` needs no network and no token. It runs:
   - the unit tests in `src/`;
   - the tests with a fake GitHub on a loopback port (`tests/component/fake_*.rs`, one module each
     of the binary `tests/component.rs`, for example `tests/component/fake_board.rs`,
     `tests/component/fake_tickets.rs`, `tests/component/fake_queue.rs` and `tests/component/fake_init.rs`;
     helpers in `tests/support/`; run one with `cargo test --test component fake_tickets::`);
   - the guard `tests/md_links.rs`: every relative link in a tracked Markdown file must resolve;
   - the guard `tests/cli_reference.rs`: `docs/reference/cli.md` must match `--help`. After you
     change a command or an option, run `CREWBOARD_UPDATE_DOCS=1 cargo test --test cli_reference`
     and commit the page;
   - the guard `tests/refusal_reference.rs`: `docs/reference/refusals.md` must match the refusal
     codes of the code. After you add or change a refusal, run
     `CREWBOARD_UPDATE_DOCS=1 cargo test --test refusal_reference` and commit the page;
   - the guard `tests/exit_codes_reference.rs`: `docs/reference/exit-codes.md` must name the codes
     of `src/exit.rs`, `src/wake/exit.rs` and `crates/host-lock/src/exit.rs`. The page is written
     by hand: after you add or change an exit code, edit it;
   - the guard `tests/tickets_spec_codes.rs`: the refusal codes of the status table
     (`src/rules/status/table.txt`) and of `docs/design/spec/tickets.md` must match;
   - the request traces `tests/component/seam_trace.rs`: each traced command must make the same
     GitHub calls as its recorded trace. If you change the calls on purpose, run the tests with
     `CREWBOARD_SEAM_BLESS=1`, read the diff of the traces and commit them;
   - the guard `tests/neutral_names.rs`: no tracked file may name a project, agent,
     host or account (the list is a private maintainer file, see "Project-neutral rule");
   - the guard `tests/history_refs.rs`: no `issue #N`, `PR #N` or `(#N)` in `src/`, `tests/`,
     `skill/` or `docs/`. A comment says the rule and the failure it prevents, not a tracker number.
     A Rust comment says what the code does now, not its history, and a script `<name>.sh` that a
     comment or a doc names must exist in the repository;
   - the guard `tests/skill_eval.rs`: each situation of the agent skill must name its action in the
     same rule. A change to `skill/SKILL.md` or `skill/references/` must keep it passing. To add a
     case, append a `[[case]]` to `tests/fixtures/skill-eval/cases.toml` with a `role`, a
     `situation` and an `action`, copied from the skill text. Both texts must stand in one list
     item or one paragraph. If you reword a rule on purpose, change the case in the same commit;
   - the guard `tests/third_party_licenses.rs`: `THIRD-PARTY-LICENSES.md` lists every crate of
     `Cargo.lock` (see "Third-party licenses").
2. **Sandbox integration tests (optional, for maintainers).** `tests/it_sandbox.rs` and
   `tests/it_user_board.rs` talk to a real sandbox project that you provide. CI does not run them.
   They are `#[ignore]`d and run only with `CREWBOARD_IT=1` and
   `-- --ignored`. Without them plain `cargo test` lists them as ignored. `tests/it_sandbox.rs` also
   needs five variables, and skips with a message when one is unset or bad:
   `CREWBOARD_IT_OWNER` (login of the org or user that owns the project), `CREWBOARD_IT_PROJECT`
   (the project number), `CREWBOARD_IT_REPO` and `CREWBOARD_IT_REPO2` (two repos, each `owner/name`;
   repo 1 holds the registry issue), and `CREWBOARD_IT_REGISTRY` (the number of that issue, the
   `registry_issue` of the `.crewboard.toml` of repo 1). `tests/it_user_board.rs` needs `CREWBOARD_IT_USER=1` and
   `CREWBOARD_IT_CREW_LOGIN`. Recorded fixtures and unit tests use the placeholder `example-org`. Rules:
   - The `.crewboard.toml` of repo 1 must have `insecure_one_account = true`. The suite runs the
     owner and the agents with one token and writes the agent copy of the board with this key.
     Without it in the repo, the agents refuse the board with `board-identity-changed`.
   - The `AUTHORITY.md` on the default branch of repo 1 must let the coordinator merge: it has
     `coordinator_may_merge: true`, and `needs_owner` does not list `merge`. The test of the
     whole line (`it_a_ticket_goes_from_new_to_merged_...`) runs `crewboard merge`. Without the
     two lines `merge` refuses with `authority-needs-owner` or `authority-merge-not-allowed`.
     The suite never writes this file.
   - Run one run at a time per sandbox project, because one run retires the agents of another run.
   - Keep a reserve of REST quota. All `gh` calls of one owner share 5000 requests per hour, and one
     test can use more than 1500. Start a run only when `gh api rate_limit --jq .resources.core.remaining`
     shows at least 2000.
   - `scripts/maintainer/live-suite.sh` runs the whole suite this way, one test at a time, and can
     be run again after a stop. By hand, run one test filter at a time, with `-- --test-threads=1`:

     ```sh
     CREWBOARD_IT=1 CREWBOARD_IT_OWNER=<owner> CREWBOARD_IT_PROJECT=<n> \
       CREWBOARD_IT_REPO=<owner>/<repo> CREWBOARD_IT_REPO2=<owner>/<repo2> \
       CREWBOARD_IT_REGISTRY=<issue> \
       cargo test --test it_sandbox -- --ignored --test-threads=1
     ```

   The sandbox board is shared by every run, and each run makes new agent names
   (`<runtime>@it-<suffix>` and the `@itx-` agents of the lifecycle tests). Each name gets an option
   of the `Agent` field, and GitHub allows 100 options per field
   ([Option limit](docs/design/spec/board.md#option-limit)). The sandbox stays under the limit in two ways:
   - A run retires its agents when its process ends: a watcher process posts `/crew reject` and sets
     `State = left` for the three standing names and for every agent that a test made (they are
     noted in the run record under `~/.cache/crewboard-it/runs/`). `setup()` also retires the
     agents of earlier runs that provably finished.
   - `approve` in the setup prunes the options of retired agents that no item uses, oldest first,
     when the field is full. If `approve` still refuses with `agent-field-full`, run
     `crewboard status --initiative sandbox` as the owner, retire the agents it lists as running,
     or clear the `Agent` field of the leftover items.

   GitHub allows 2500 comments on one issue, and each run adds comments to the registry issue.
   When `join` in the setup fails with "Commenting is disabled on issues with more than 2500
   comments", make a new registry issue in repo 1 (label `crew:registry`, the same title, locked),
   close the full one, and put the new number in the `.crewboard.toml` of repo 1 and in
   `CREWBOARD_IT_REGISTRY`.

   The test of the registry chain (`it_registry_move_...`) makes and moves a registry issue of
   its own, so each run of this test leaves two closed issues in repo 1 (without the label
   `crew:registry` and without a pin).

   The test of the whole line merges its pull request, so each run of this test leaves one
   merged pull request, one closed issue and one small file under `crew-it/` on the default
   branch of repo 1. With `CREWBOARD_IT_TRANSCRIPT=<file>` it also writes the commands of the
   ticket and their output to that file (the arguments and the output only; the paths and the
   name of the host are replaced). [The example session of 0.26](docs/example-session-0.26.md)
   comes from such a file.
3. **Shell tests.** `scripts/tests/test-install-release.sh` tests the release installer
   (`install.sh`) with fakes. It runs on macOS bash 3.2, so use no `declare -A` and no `mapfile`.
   The commands of the binary (`monitor`, `wake`, `hook`, `lock`, `repeat`, the agent commands)
   are tested in Rust only; [the port of the shell suites](docs/design/testing-shell-suite-port.md)
   maps the cases of the retired bash suites to those tests. The skill has no script.
   `crewboard skill install` is tested by `tests/skill_install.rs`.

Every rule needs two tests: one that passes and one that is refused. A check that can never fire is
worse than no check.

## Pull requests

1. Make one branch and one PR per change.
2. Write "Closes #n" in the PR body when the PR fixes an issue. A PR for a step of a larger issue
   says "step k of #n" and does not close the issue.
3. Run the gate (see "Build") before you push.
4. Wait for CI. The workflow `.github/workflows/ci.yml` runs format, clippy, the tests and the
   docs build on Ubuntu, a build of all targets on Windows, and the shell tests on Ubuntu. These checks
   must be green. macOS is covered by `.github/workflows/build.yml`, which builds the release
   binaries, and by a local run of the gate on a Mac.
5. A maintainer reviews the PR. The maintainer merges with the full head SHA of the reviewed
   commit, so a head that moved is refused:
   `gh pr merge <n> --merge --match-head-commit <full sha>`.
6. A maintainer does not merge a PR that only the author has seen.

## Scope

crewboard is small on purpose. These changes are welcome without a prior discussion:

- bug fixes of existing behaviour;
- tests;
- docs, including a simpler `skill/SKILL.md`;
- measurement;
- release tooling;
- generality for other teams and stacks.

A new command, flag, rule or status transition changes the contract that agents rely on. Open an
issue first and describe the failure it prevents and the workaround with the current commands.

## Release process

A release is a tag `vX.Y.Z` on a commit of `main`. The version in `Cargo.toml` (one line in
`[workspace.package]`, which every crate of the workspace shares) must be `X.Y.Z`;
the test `version_from_metadata_not_top_level` in `tests/skill_install.rs` keeps the skill version
equal to it.

1. Update `CHANGELOG.md`, set the version in `Cargo.toml`, run `scripts/third-party-licenses.sh`
   and merge the change.
   Before the tag, run the live sandbox suite on that commit of `main`:
   `scripts/maintainer/live-suite.sh` (see "Sandbox integration tests"). It runs each test alone,
   keeps a log per test and a pass marker per commit, and waits for the REST budget, so a second
   run after a stop runs only what has not passed. Tag only when it ends with "every test
   passed". It needs the sandbox and takes about four hours, so CI does not run it. A test
   that fails with `HTTP 403: rate limited` hit the REST budget inside the test: run the
   suite again after the reset. Do not use the same token for other work while the suite runs.
2. Push the tag. Only a repository admin can create a `v*` tag, and nobody can move or delete
   one (two tag rulesets); a published release cannot be changed (immutable releases). The
   workflow stops when the tag is not a commit of `main`. `.github/workflows/release.yml` calls
   `build.yml` for the tag. The build makes
   `crewboard-<version>-<target>.tar.gz` for each target (the binary, `README.md`, `LICENSE`,
   `NOTICE` and `THIRD-PARTY-LICENSES.md`), a `.deb` and an `.rpm` for each Linux target and a
   `SHA256SUMS` file, and the release job creates the GitHub release from them. The job
   `homebrew-tap` then updates the Homebrew formula (see below).
3. If the macOS job failed, no release is created: the checksum and release jobs need all four
   tarballs. Fix the cause and rerun the failed jobs of the run (`gh run rerun <run id> --failed`).
   `scripts/maintainer/release-macos.sh vX.Y.Z` is only for a draft release that already holds the
   Linux tarballs and `SHA256SUMS` but no macOS assets: it builds both macOS targets on a Mac,
   adds them and publishes the draft.

Install and upgrade paths are in [docs/guides/install.md](docs/guides/install.md) and
[docs/guides/upgrade.md](docs/guides/upgrade.md). The shell script `install.sh` and
`scripts/install-release.sh` install from the release assets.

### Linux packages and the Homebrew tap

Each Linux build job makes two packages from its tarball with
`scripts/maintainer/linux-packages.sh`: `crewboard_<version>_<amd64|arm64>.deb` (`dpkg-deb`) and
`crewboard-<version>-1.<x86_64|aarch64>.rpm` (`rpmbuild`, Ubuntu package `rpm`). Both install
`/usr/bin/crewboard` and the four documentation and license files. They depend on `git` and on
glibc 2.35 or newer; the script stops when the binary needs a newer glibc or another library.
They do not depend on `gh`, because not every distribution has it: the description says that
crewboard needs gh 2.17 or newer. The job installs the `.deb` on its runner and runs
`crewboard --version`; it only reads the `.rpm`. `SHA256SUMS`, the attestations and the release
assets include the packages.

The build of a tag needs `scripts/maintainer/linux-packages.sh` in the tree of that tag, so
`release.yml` cannot rebuild a tag from before the packages (v0.16.0 and older).

The workflow `homebrew-tap.yml` writes the Homebrew formula. `release.yml` starts it as a run of
its own on `main` after the release is published (a called workflow does not get the secret of
its environment), and a maintainer can start it for an existing release. It runs
`scripts/maintainer/brew-formula.sh <X.Y.Z> SHA256SUMS` with the `SHA256SUMS` of the release and
pushes `Formula/crewboard.rb` to `arconsis/homebrew-tap` (branch `main`, commit
`crewboard <X.Y.Z>`). Users then run `brew install arconsis/tap/crewboard`. Without the secret
`HOMEBREW_TAP_TOKEN` the run fails and pushes nothing. A start by hand for a tag without a
published release fails. It never replaces the formula of a
newer version. A failure does not change the release: fix the cause and start the workflow
again. Runs of the workflow wait for each other, so two releases do not race; only a push to
the tap from outside the workflow can make its push fail. For a draft release (no macOS
tarballs yet), start it after `release-macos.sh` has published the release:

```sh
gh workflow run homebrew-tap.yml --repo arconsis/crewboard -f tag=vX.Y.Z
```

One-time setup by the owner:

1. Create the public tap repository with a README:

   ```sh
   gh repo create arconsis/homebrew-tap --public --add-readme \
     --description "Homebrew formulae of arconsis (crewboard)"
   ```

2. Create a fine-grained personal access token on GitHub (Settings, Developer settings,
   Fine-grained tokens, Generate new token). Resource owner: `arconsis`. Repository access:
   only `arconsis/homebrew-tap`. Repository permissions: Contents, read and write (Metadata,
   read, is added automatically). Set an expiry date and note it. If the organization requires
   approval of fine-grained tokens, approve the request in the organization settings.

3. Create the environment `homebrew-tap` and let only `main` and the tags `v*` use it. The job
   of `homebrew-tap.yml` names this environment, so a run from any other branch cannot read the
   token:

   ```sh
   gh api -X PUT repos/arconsis/crewboard/environments/homebrew-tap \
     -F 'deployment_branch_policy[protected_branches]=false' \
     -F 'deployment_branch_policy[custom_branch_policies]=true'
   gh api -X POST repos/arconsis/crewboard/environments/homebrew-tap/deployment-branch-policies \
     -f name=main -f type=branch
   gh api -X POST repos/arconsis/crewboard/environments/homebrew-tap/deployment-branch-policies \
     -f name='v*' -f type=tag
   ```

4. Store the token as a secret of that environment, not of the repository. The command asks for
   the value, so it does not go into the shell history:

   ```sh
   gh secret set HOMEBREW_TAP_TOKEN --repo arconsis/crewboard --env homebrew-tap
   ```

5. Publish the formula of the latest release, without a new build (the workflow runs on
   `main`):

   ```sh
   gh workflow run homebrew-tap.yml --repo arconsis/crewboard -f tag=vX.Y.Z
   ```

Renew the token before it expires: create a new one and run step 4 again.

## Third-party licenses

The binary contains the Rust crates of `Cargo.lock` and the C code of `aws-lc-sys`. Their licenses
require the license text and copyright notices with the binary. `THIRD-PARTY-LICENSES.md` holds
them, and every release archive ships it. After a change of `Cargo.lock`, run
`scripts/third-party-licenses.sh` and commit the file. It needs `cargo-about`
(`cargo install --locked --version 0.9.2 --features cli cargo-about`); the settings are in
`about.toml` and `about.hbs`. `scripts/third-party-licenses.sh --check` tells whether the file is
current, and `tests/third_party_licenses.rs` fails when a crate is missing. A new dependency
needs a license that is on the `accepted` list of `about.toml`: Apache-2.0, MIT, BSD, ISC and similar
permissive licenses. Ask before you add a copyleft crate.

## Dependabot

Dependabot opens weekly pull requests for Cargo crates and GitHub Actions (`.github/dependabot.yml`).
Dependabot cannot run `cargo-about`, so a Cargo update fails `tests/third_party_licenses.rs`
until the license file is current. Fix it like this:

1. Check out the PR branch and merge `origin/main` into it.
2. Run `scripts/third-party-licenses.sh`.
3. Commit `THIRD-PARTY-LICENSES.md` to the PR branch and push.

For an Actions update, the PR's own CI must be green. Read the release notes of every major
version between the old and the new one, and look for breaking changes in the inputs and
outputs that `.github/workflows/` uses. Merge only after that check.

## Workflow rules of the repository

The repository settings limit what a workflow can do. A change of `.github/workflows/` must
follow them, or the run does not start.

- **Allowed actions.** Only actions that GitHub owns (`actions/*`, `github/*`),
  `Swatinem/rust-cache` and `EmbarkStudios/cargo-deny-action`. A maintainer with admin rights
  must add any other action to the list first. Ask in the pull request, and say why a shell step
  does not do the work.
- **Pin by commit.** Write each `uses:` line with the full commit sha and the version as a
  comment (`actions/checkout@<40 hex digits> # v7.0.1`). A tag or a branch is refused.
- **Manual builds.** A manual start of `build.yml` builds only a tag or a commit of `main`. To
  build a branch, open a pull request that changes `build.yml`.
- **Code scanning.** CodeQL (default setup) scans Rust, Python and the workflows on each pull
  request and on `main`. Fix a real finding in the same pull request. For a false finding, a
  maintainer dismisses the alert with a written reason, for example "test fixture".
- **Release tags.** See step 2 of "Release process".

## Writing style

- Write documents and ticket text in ASD-STE100 (Simplified Technical English): one idea per sentence,
  short sentences, active voice, the same word for the same thing.
- Do not use em-dashes. Use a hyphen or a new sentence.
- Keep domain terms as they are. Do not force the approved word list where it harms the meaning.

## Project-neutral rule

crewboard names no specific project, agent setup, host or account. Use placeholders in examples:
`<owner>/<repo>`, `<initiative>.env`, `claude@host-a`, `hermes@host-b`, `codex@host-c`. Rotate the
runtimes in examples, and write `--model <model>`: a model name reads as a requirement.
Name no person and no personal tool; the git log credits authors. Say "the sandbox project that the
`CREWBOARD_IT_*` variables name", not its owner or repo names. Fixtures and unit tests use
`example-org`.
The test `tests/neutral_names.rs` keeps private names out of the tree. A failure prints `file:line`
and the hit. The comments in the test say how to extend it.
Maintainers keep a private name list for this test, outside the tree (the path in
`CREWBOARD_NEUTRAL_NAMES_FILE`, default `~/.config/crewboard-dev/neutral-names.txt`). Without that
file the scan for these names cannot run. The list check then writes a line that starts with
`SKIPPED` to standard error and passes, so your run is green. CI has no list: its run shows the
notice "The scan for private names did not run", and a maintainer runs the scan in the local gate
with `CREWBOARD_REQUIRE_NEUTRAL_NAMES=1`, which turns a missing list into a failure. The word check
and the structure checks need no list and always run.

## Host lock for heavy jobs

On a host that several agents share, a heavy job (a build, a full test run) takes the host lock first,
so it does not starve the others. See [docs/guides/ci-and-host-lock.md](docs/guides/ci-and-host-lock.md).
The command is `crewboard lock` (`crates/host-lock/`); it has no shell wrapper.
