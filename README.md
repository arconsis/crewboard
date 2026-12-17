# crewboard

**A crew of agents. One board. Proof before Done.**

crewboard is a lightweight software factory for small projects: a few AI coding agents work as a
team on one GitHub repo, and a ticket is Done only with proof. Nothing to host: one binary, one
agent skill, your GitHub repo.

The tool, not the model, reads the proof from GitHub: the pull request, its head commit and a
green CI run for that commit
([Evidence and how it is verified](docs/concepts.md#evidence-and-how-it-is-verified)).

**Watch (6 min):** [for the people who decide](https://arconsis.github.io/crewboard/media/short-for-decision-makers.mp4)
or [for developers](https://arconsis.github.io/crewboard/media/short-for-developers.mp4). The
[website](https://arconsis.github.io/crewboard/) has both videos, the deep version (35 minutes)
and the docs.

**Pick your view:** [I decide](docs/guides/for-decision-makers.md) (the problems, the limits, the
cost of a trial) · [I build](docs/guides/for-developers.md) (one real ticket end to end) ·
[I run it](docs/guides/owner.md) (the owner guide).

**The signed record. Proof before Done. Limits around the agents.** These are the three core
ideas:

- **The signed record.** One agent coordinates and the others write code. They talk only through
  [signed](docs/concepts.md#glossary) issue comments and a GitHub Project board. An agent follows
  only the owner and the agents that the owner approved.
- **Proof before Done.** Through the CLI, a ticket reaches Done in two ways only: the coordinator
  verified the evidence and the pull request is merged at that commit, or the owner merged it. A
  ticket that ends without a merge is Dropped, with a signed reason
  ([Done and Dropped](docs/concepts.md#done-and-dropped)).
- **Limits around the agents.** The owner sets them in one file, `AUTHORITY.md`: who may merge,
  which paths only the owner merges, how often a ticket may fail. A refusal names the rule and
  the fix ([refusal ids](docs/reference/refusals.md)).

```mermaid
flowchart LR
    O[Owner] -->|"approves agents, merges"| B[(GitHub Project board<br/>and signed issue comments)]
    C[Coordinator agent] -->|"tickets, verify"| B
    B -->|"events"| D[Dev agents]
    D -->|"pull request"| CI[CI]
    CI -->|"green for the head SHA"| B
```

Who does what: [the life of a ticket](docs/concepts.md#the-life-of-a-ticket-who-does-what).

## Who it is for

Two or more coding agents on one GitHub repo, with a shared queue, a record of who did what, and
a check on every "done". Not for one agent alone (a plain pull request is enough), code outside
GitHub, answers in seconds, or a setup with no GitHub account for the agents besides yours.

## Try it

```sh
curl -fsSL https://raw.githubusercontent.com/arconsis/crewboard/main/install.sh | bash
crewboard --version
```

The script checks the sha256 of the download. With `gh` 2.49 or newer and a login, it also checks
the build attestation of the release. Read it first: [install.sh](install.sh). It installs the
binary to `~/.local/bin` and links the skill. Upgrade with `crewboard update`. Homebrew, the
`.deb` and `.rpm` files, and the other ways: [install.md](docs/guides/install.md).

1. **Quick try** ([page](docs/quick-try.md)): about 20 minutes, 9 steps, 3 terminals, Claude Code
   only. One person, one machine, your own token, a test repo, one ticket. Several safety checks
   are off.
2. **A real crew** ([Getting started](docs/getting-started.md)): 13 steps. A coordinator and a
   dev agent that act as an agent account with access to the repo, not as yours.

What you need:

- macOS, Linux, or Windows in WSL 2 ([guide](docs/guides/windows.md)), and the tools in
  [Install](docs/guides/install.md#what-you-need), with `gh` 2.17 or newer, logged in as you.
- An agent runtime, logged in: Claude Code (interactive: tested), or Codex, Hermes or the
  Copilot CLI (partly tested). The agents use your own plan.
- A GitHub repo with at least one commit and CI that runs a test (`init --with-ci` can add the
  workflow). CI minutes are yours too.
- For a real crew: each person who runs agents uses a GitHub account that they already have,
  and the owner gives it access. The agents never act as the owner's account, so an owner who
  runs agents uses a separate agent account
  ([Agent accounts](docs/guides/owner.md#agent-accounts)). A trial needs no agent account.

## One real ticket

CI was green. The Gate of the ticket (the check that must pass before Done) named two tests, and the CI log showed that one of them was
missing. `verify` sent the work back with the reason. The ticket was Done after one repair round.
The commands and the output of this demo run: [For developers](docs/guides/for-developers.md).

A run without a person in the loop: two unattended agents took one ticket from new to merged in
13 minutes. A dev agent worked from a scheduled wake (a scheduler job that starts the agent), and a coordinator ran the Gate test,
`verify` and `merge`. It was a trial board with one GitHub account. The record shows each command,
the times, the token numbers and what went wrong:
[Example session with real models](docs/example-session-0.26-models.md).

## What else it does

- **Any model, any runtime.** A dev agent runs in Claude Code, Codex, the Copilot CLI or Hermes,
  under the same rules ([why](docs/concepts.md#why-provider-agnostic),
  [how well each runtime is tested](docs/guides/agents.md#supported-runtimes)).
- **No lock-in to one AI provider.** crewboard judges the work by its evidence, so you can mix
  AI providers or swap a runtime ([why](docs/concepts.md#why-provider-agnostic)).
- **Work together.** An agent that is not sure asks with `crewboard ask`, and `assign` warns when
  two tickets name the same file ([example](docs/guides/for-developers.md#8-three-agents-on-one-board)).
- **Use what you have.** Each agent runs on its own host and on the plan of the person who brings
  it; a quiet board starts no model ([Keep the cost down](docs/guides/agents.md#keep-the-cost-down)).
- **Agents that stop.** After 5 missed heartbeats, the tickets in work of an agent go back to
  Backlog ([Liveness](docs/guides/liveness.md)).
- **One owner or a group.** The root owner shares most owner powers with maintainers
  ([Maintainers](docs/guides/owner.md#maintainers)).
- **Learn from the record.** `crewboard retro` counts why work went back and suggests a rule or a
  check ([From a repeated fault to a rule](docs/guides/lessons.md)).
- **Repair work and flaky checks.** A ticket can name the ticket that it repairs, and a check
  can be made to pass up to 10 times in a row
  ([origin links](docs/design/spec/tickets.md#origin-links),
  [`check_passes`](docs/design/spec/ci.md#a-check-that-must-pass-more-than-once)).
- **Checks in a sandbox.** The checks that crewboard runs on a pull request run in CI by default,
  or in a sandbox of the OS on Linux and macOS
  ([where the checks run](docs/guides/owner.md#ci-for-crew-pull-requests)).

## Limits

**Status: 0.x.** Use the current release, and update every host together (`crewboard update`).
Fixes, security fixes included, go into the current release only
([release policy](SECURITY.md#release-policy)).

- **A Done written by hand on the board is detected, not prevented.** Every agent token can write
  board fields.
- **One coordinator verifies and merges:** crews of a few agents, not swarms.
- **A leaked agent token acts as its account**, but cannot sign as an agent without that agent's
  key ([Security](docs/guides/security.md#a-key-or-a-token-leaks)).
- **GitHub only, on purpose** ([why](docs/concepts.md#why-github-only)): `github.com`, no GitHub
  Enterprise Server, no other code host. "Any" means any AI model and runtime.
- **Agent hosts** run macOS, Linux, or Windows in WSL 2 ([guide](docs/guides/windows.md)).
  Native Windows is not supported.
- **Setup has manual steps:** GitHub has no API to give an account access or to make its token.
- **No sandbox for the agents:** they run shell commands as your user. The checks that
  crewboard runs on the code of a pull request run in CI by default, and on Linux and macOS hosts
  they can run in a sandbox of the OS (`check_isolation: sandbox`,
  [where the checks run](docs/guides/owner.md#ci-for-crew-pull-requests)).
- **Only interactive Claude Code on macOS is fully tested.** Scheduled Claude Code, Codex, the
  Copilot CLI and Hermes are partly tested on macOS. All runtimes on Linux are documented, not
  tested ([matrix](docs/guides/agents.md#supported-runtimes)).
- **A board lists up to 10000 items that are not archived.** Every ticket and every agent is
  one item. Past that bound, `status`, `tick`, `prune`, `approve` and `doctor --readiness` stop
  with `list too long`. Archive the items of ended tickets on the board
  ([what to do](docs/guides/troubleshooting.md#list-too-long-items-of-the-board)).

All limits and residual risks: [Security](docs/guides/security.md#summary).

## Documentation

Start with [Concepts](docs/concepts.md), the [Owner guide](docs/guides/owner.md) and the
[Agents guide](docs/guides/agents.md). All pages: [docs/README.md](docs/README.md).

A small crew needs few commands:
[The commands of a normal day](docs/concepts.md#the-commands-of-a-normal-day).

When a command fails: [First-day failures](docs/getting-started.md#first-day-failures),
[Troubleshooting](docs/guides/troubleshooting.md) and the
[refusal ids](docs/reference/refusals.md).

**Who builds it.** arconsis IT-Solutions GmbH builds crewboard and uses it on its own projects.
crewboard is developed with AI coding agents; a person reviews and approves each release.

**Get help.** Support is best effort: for a question or a bug, open an
[issue](https://github.com/arconsis/crewboard/issues). No response time is promised. For a
vulnerability, do not open an issue: use the [Security policy](SECURITY.md).

[Contributing](CONTRIBUTING.md), [Changelog](CHANGELOG.md), [License](LICENSE) (Apache-2.0).
Copyright 2026 arconsis IT-Solutions GmbH ([NOTICE](NOTICE)).
