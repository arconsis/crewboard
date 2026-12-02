# Design

These pages are for contributors and implementers. You do not need them to use crewboard.
Start with [Getting started](../getting-started.md) for that.

| Page | What it is for |
|---|---|
| [Architecture](architecture.md) | A map of `src/`: the layers, and how data moves in one cycle. Read it before you change code. |
| [Specification](spec/README.md) | What the code does now, one file per area. It is the source of truth for behaviour. Code comments and error texts cite its sections. |
| [Crates](crates-plan.md) | How the code is cut into the crates of the workspace, and the open question of a core crate. |
| [The backend contract](backend-contract.md) | The twelve facts that crewboard needs from the server (GitHub today), each with the security property that depends on it. Read it before a decision about another host. |
| [GitHub API notes](github-api-notes.md) | The behaviour of GitHub that shaped the design, and what crewboard does about it. |
| [The port of the shell suites](testing-shell-suite-port.md) | Each case of the retired bash suites and the Rust tests that make its assertions now. |

The commands and their options are in the generated [CLI reference](../reference/cli.md).
How to contribute is in [CONTRIBUTING](../../CONTRIBUTING.md).
