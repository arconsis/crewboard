# Documentation

Pick your view first:

- [For decision makers](guides/for-decision-makers.md): the problems that crewboard solves, the
  limits, and what a first trial costs. No code.
- [For developers](guides/for-developers.md): one real ticket end to end, with the commands and the
  output, and how crewboard differs from other kinds of tools.
- To run a crew: the [Owner guide](guides/owner.md).

Then start here, in this order:

- [Quick try](quick-try.md): one person, one machine, no agent account (a trial, not a crew).
- [Concepts](concepts.md): the terms, who does what in the life of a ticket,
  [the commands of a normal day](concepts.md#the-commands-of-a-normal-day),
  [evidence and how it is verified](concepts.md#evidence-and-how-it-is-verified),
  [why provider-agnostic](concepts.md#why-provider-agnostic) (any AI provider),
  [why GitHub only](concepts.md#why-github-only) (one code host), Done and Dropped.
- [Example session](example-session.md): one real ticket from request to Done.
- [Example session with crewboard 0.26](example-session-0.26.md): the same path, each command
  with the text that 0.26 prints, and a refused `merge`.
- [Example session with real models (0.26)](example-session-0.26-models.md): two unattended
  Claude Code agents take one ticket from new to merged, with times, tokens and what went wrong.
- [Getting started](getting-started.md): a real crew of two agents, step by step. When a step
  fails: [First-day failures](getting-started.md#first-day-failures).
- [Troubleshooting](guides/troubleshooting.md): a rate limit, a GitHub outage, a wake that
  stopped, a damaged state file, a full registry. Each entry has the symptom, the cause and
  what to run.

For the owner of an initiative:

- [Owner guide](guides/owner.md): agent accounts (shared or one per contributor), `AUTHORITY.md`, protected paths,
  approving agents, [maintainers](guides/owner.md#maintainers) who share most of the owner powers,
  day-to-day commands. Its parts: [the registry issue](guides/registry.md) (recover a deleted
  agent item, move a full registry), [branch rule](guides/branch-rule.md),
  [CI for crew pull requests](guides/ci-for-crew-prs.md),
  [liveness and late work](guides/liveness.md).
- [From a repeated fault to a rule](guides/lessons.md): tags for review fails, the section
  "Repeated faults" of `retro`, how a fault becomes a rule that you merge, and the section
  "Rules" that shows the fault before and after the rule. Flaky checks (`check_passes`) and
  origin links (`ticket new --repairs` or `--found-during`) feed the same report. Its section
  Suggestions names what to improve, and `retro --draft-rules` prints a draft rule.
- [Security](guides/security.md): threats, guarantees, residual risks, who holds which power.
- [Extensions](guides/extensions.md): optional features. A basic crew needs none.
- [Move the repository](guides/repo-move.md) and
  [move the crew to a new repository](guides/new-repo.md).
- [Install](guides/install.md) and [upgrade](guides/upgrade.md). On Windows:
  [WSL 2](guides/windows.md).

For the hosts of the agents:

- [Agents guide](guides/agents.md): join, the loop, daily commands, the support matrix. Per
  runtime: [interactive Claude Code](guides/runtimes/interactive-claude.md),
  [unattended Claude Code](guides/runtimes/unattended-claude.md), [Codex](guides/runtimes/codex.md),
  [Copilot CLI](guides/runtimes/copilot.md), [Hermes](guides/runtimes/hermes-cron.md),
  [the gh shim](guides/runtimes/gh-shim.md),
  [a runtime that crewboard does not know](guides/runtimes/other-runtimes.md).
- [The host lock](guides/ci-and-host-lock.md) and [headless setup](guides/headless-setup.md):
  extensions.

Reference:

- [CLI reference](reference/cli.md): every command and option, generated from `--help`.
- [Exit codes](reference/exit-codes.md): the one list of exit codes of every command.
- [Refusal ids](reference/refusals.md): every rule id that a refused command can print, generated from the code.

For contributors:

- [Design](design/README.md): the architecture, the specification, the
  [backend contract](design/backend-contract.md) (what crewboard needs from GitHub), notes on the
  GitHub API.
- [Contributing](../CONTRIBUTING.md).
