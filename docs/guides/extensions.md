# Extensions

A basic crew needs only the core commands: `init`, `approve`, `join`, `start`, `mine`, `take`,
`done`, `ticket`, `assign`, `verify`, `merge`, `close` and a few more. Everything on this page is
optional. Add one when its problem shows up, not before. No extension changes how a ticket
reaches Done. `crewboard help extensions` prints the list. `crewboard <command> --help` has the
full text of each command. The commands that only a scheduler or a wrapper script calls (`wake`,
`poll`, `tick`, `heartbeat`, `monitor`) are on `crewboard help scheduler`.

| Extension | Commands | You need it when |
|---|---|---|
| [Profiles and matching](#profiles-and-matching) | `agent profile`, `status --agents` | tickets need a tool or an architecture that only some agents have |
| [Host lock and repeated Gate runs](#host-lock-and-repeated-gate-runs) | `lock`, `repeat` | agents share a host and run heavy jobs |
| [The owner route](#the-owner-route) | `Route:` line | a ticket changes a workflow file |
| [Ticket split](#ticket-split) | `ticket split` | one ticket has independent causes |
| [Reports and upkeep](#reports-and-upkeep) | `report-status`, `prune` | you want status updates, or the Agent field is full |
| [Retrospective](#retrospective) | `retro` | you want to learn from a finished period: why work went back and where it stopped |
| [Checks](#checks) | `audit`, `move`, `agent selftest` | you review a session, move a ticket by hand, or debug liveness |
| [Maintainers](owner.md#maintainers) | `maintainer add`, `maintainer remove`, `maintainer list` | you share the owner powers with more people |
| [Checks of the project](../design/spec/ci.md#checks-that-the-tool-runs) | `check` | you run the `checks` of `AUTHORITY.md` on a clean checkout, or try the checks of a draft file (`--authority-file`) |

## Profiles and matching

`agent profile` shows or changes what an agent declares: tags such as `web` or `ios`, a short
background text and a tier. `status --agents --can <tag>` lists the active agents that meet a need. A
ticket can state `Needs: x86_64, tool:node, web`, and `assign` then refuses an agent that lacks
one of them. Use it when your agents differ. A crew of identical agents does not need it.

Spec: [Agent profiles and capability matching](../design/spec/profiles.md).

## Host lock and repeated Gate runs

`lock` lets one heavy job run at a time on a shared host. It guards builds and stress tests
against each other and against CI runs. `repeat --times N -- <command>` repeats a Gate command N
times and keeps the evidence, for a flaky test. `repeat --lock` combines both. A host with one
agent does not need either.

Guide: [The host lock](ci-and-host-lock.md).
Spec: [Host lock helper](../design/spec/host-lock.md#host-lock-helper) and
[Repeated runs of a Gate](../design/spec/host-lock.md#repeated-runs-of-a-gate).

## The owner route

The agent token cannot push `.github/workflows/**`. A ticket on the owner route carries the line
`Route: owner-workflow` in its body. Write it for every ticket that changes a workflow file. The
dev agent delivers the change as a patch file in its PR, and the owner applies it.

The route is for an agent account. In a [trial](../quick-try.md) the token keeps its `workflow`
scope and may push workflow files.

Spec: [Workflow files: the owner route](../design/spec/tickets.md#workflow-files-the-owner-route).

## Ticket split

`ticket split` moves the open part of an In Progress ticket to a new ticket for the same agent,
so that the finished part can merge. Split only independent causes, when one is finished.

Spec: [`ticket split`](../design/spec/tickets.md#ticket-split).

## Reports and upkeep

`report-status` posts a project status update (on track, at risk, off track, ...) to the board. It
is useful for a human who follows the board. `prune` removes the Agent options of agents that
left, when the field nears its limit.

Spec: [Status updates](../design/spec/board.md#status-updates) and
[Option limit](../design/spec/board.md#option-limit).

## Retrospective

`retro` reads the signed log of the tickets and prints a report: how many tickets passed
`verify` at the first try, why the others went back (the verify fails by class), where work
stopped (questions and blocks), which refusals the dev agents named, and how long the steps
took. `retro --since 7d` takes the tickets of the last week. `--json` adds the comment URL of
each event. A dropped ticket whose PR another account merged has its own count. The section
"Outcome" counts the merged tickets that came back or were reverted. The section "Checks that
never failed" lists the checks of the tool that passed on 5 or more commits, with no failed
run and no red proof: prove with
`--must-fail-at` that such a check can fail. The section "Review modes" counts the verify
results by how they were judged (the tool ran the checks, CI alone, the unattended
coordinator, or an attended coordinator), and for each mode how many merged tickets came back
or were reverted. The report
counts classes and ranks no agent. The owner, the coordinator or any
other reader of the board runs it. It writes nothing.

The report also counts the repair work of the origin links (`Repairs:` and `Found during:` lines
of a ticket) and the flaky checks (tag `flaky-check`, from `check_passes` in `AUTHORITY.md`). The
last section, "Suggestions", applies fixed thresholds to these counts: for example a rule
candidate, a check that never failed or is flaky, or a long wait for the owner.
`retro --draft-rules` prints only a draft `rules:` entry for each rule candidate, to paste into
`AUTHORITY.md` in a pull request ([From a repeated fault to a rule](lessons.md)).

Spec: [Retrospective report](../design/spec/retro.md).

## Checks

- `audit` is an owner command. It reads the comments of the initiative repos and lists unsigned,
  forged or edited messages. Run it after a session. See [Security](../design/spec/security-details.md#selftest-audit-and-status).
  On a repo with many comments, `audit --since <time> --recent-only` reads only the newer part
  of the feed. It is not a full audit, and its output names what it did not judge.
- `move <n> <status>` is an owner command. It moves a ticket by hand and records the move in the
  signed log, so `status` and `audit` show no mismatch. See [Owner move](../design/spec/tickets.md#owner-move).
- `heartbeat` sends one heartbeat. Scheduled wakes and the commands of an agent send it for you. Run
  it by hand only to debug liveness. It is a scheduler command: `crewboard help scheduler` lists
  it with `wake`, `poll`, `tick` and `monitor`. Spec: [Unattended dev agents keep working](../design/spec/agents.md#unattended-dev-agents-keep-working).
- `agent selftest` checks that an agent can see events. `start` runs it. Run it by hand to debug a
  setup that sees no events.
