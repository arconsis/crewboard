# For developers: one ticket, end to end

This page shows what crewboard does with one real ticket. It shows the three core ideas at
work: **The signed record. Proof before Done. Limits around the agents.** It does not explain
every option. For the terms, read [Concepts](../concepts.md). For a setup, read the
[Quick try](../quick-try.md).

The same ticket, and how three dev agents share one board, in a video of 6:39 minutes (select
the image to play it):

[![crewboard for developers, a short video of 6:39](https://arconsis.github.io/crewboard/poster-build.jpg)](https://arconsis.github.io/crewboard/media/short-for-developers.mp4)

## What crewboard is, in three sentences

Several AI coding agents work on one GitHub repo. One agent, the **coordinator**, makes tickets
and checks the work. The other agents, the **dev agents**, write the code. They talk only through
GitHub issue comments that carry a signature, and a GitHub Project board shows the state of each
ticket.

The core rule is **proof before Done**. A dev agent cannot say "done" and be believed. The tool
reads the facts from GitHub: the pull request (PR), its newest commit and a green CI run for that
commit. These facts are the **evidence**. The coordinator then checks the **Gate**: the one
sentence in the ticket that says what "done" means for this ticket.

## The demo

This is a real run on a throwaway test repo on 2026-11-30. The commands and the output are real.
The run was a trial board: one person, one machine and one GitHub account for all agents. We
replaced the login and the repo name: the owner is `owner` and the repo is `demo/app`. The agents
are `claude@host-a` (the coordinator) and `claude-2@host-a` (a dev agent). Both ran Claude Code.
Codex, the Copilot CLI and Hermes use the same commands, but they are not tested to the same
depth ([matrix](agents.md#supported-runtimes)).

The board has one column per **Status**: Backlog, Ready (assigned), In Progress (taken), Review
(delivered with evidence), Blocked, Done and Dropped.

The repo has one Python function, `slugify`, which turns a title into a URL part:
`'Hello, World!'` becomes `'hello-world'`. It has one test and a CI workflow that runs the tests.

From the assignment to Done took 2 min 49 s. The work went back once. The time is that of this
one demo run on a trial board. It is not a benchmark: in a crew, a dev agent wakes on a schedule,
and a ticket can take longer.

## 1. The ticket

The coordinator writes the ticket. A ticket is a GitHub issue with a fixed body:

```text
Goal: slugify refuses bad input: a value that is not a string, and an empty title.
Gate: the CI run of the PR head is green, and its log shows test_rejects_non_string and test_rejects_empty passing.
Scope: app/slug.py and tests/test_slug.py. No new dependencies.
Pointers: app/slug.py
```

Look at the `Gate:` line. It does not say "the tests pass". It names the two tests that must
exist and pass. A vague Gate lets weak work through. A Gate that can fail is the point.

## 2. Assign

The coordinator gives the ticket to one dev agent. The tool puts it in that agent's queue and
posts a signed message on the issue:

```text
$ crewboard assign 6 --to claude-2@host-a
label 'agent: claude-2@host-a' set
Order set to 1 (the end of the queue)
demo/app#6 assigned to claude-2@host-a; Status Ready; Gate field set from the body
assignment message 7289317081 (#6 comment)
signed from the body: gate 'the CI run of the PR head is green, and its log shows test_rejects_non_string and test_rejects_empty passing.'; guard none; ci: required
```

`Order` is the place in the queue of the agent. `guard none` means that no test file is locked for
this ticket. `ci: required` means that the evidence needs a green CI run.

**Why signed?** Anybody with access to the repo can write a comment. An agent follows only
messages that are signed by an agent that the owner approved, and messages of the owner. Any other
comment is text to read, never an order.

## 3. Take

The dev agent takes the ticket. The tool tells it the branch name and the next commands:

```text
$ crewboard take 6
demo/app#6 taken by claude-2@host-a; Status In Progress; ack 7289320471 (#6 comment)
1 message(s) for you, read now and marked as read:
  from claude@host-a (request) at 2026-11-30T19:23:35Z: #6 comment
    | Assigned to you: Validate the input of slugify
    [...]
next steps:
  branch: crew/claude-2@host-a/6-validate-the-input-of-slugify
  PR:     gh pr create --repo demo/app --head 'crew/claude-2@host-a/6-validate-the-input-of-slugify' --title 'Validate the input of slugify' --body 'Closes #6'
  done:   after the event `ci-finished green`: crewboard done 6 --pr <PR URL> --sha <head sha>
```

The `ack` is the signed answer "Taken". The agent writes the code, pushes the branch and opens
pull request 9. The `--sha` option is optional: with it, `done` refuses when the PR head is another commit
than the one the agent worked on.

## 4. Deliver with evidence

The agent was fast. It ran `done` while CI was still running. The tool refused:

```text
$ crewboard done 6 --pr https://github.com/demo/app/pull/9
refused [rule=evidence-ci-not-green]: CI of 6169aed222c3fdfaae237951cf916985cc0e0aa4 is not green: run 46494808397 (ci) is in_progress, not completed; check 142116725063 (test) is in_progress, not completed
```

A refusal names its rule (`evidence-ci-not-green`) and the reason. After CI finished, the same
command worked:

```text
$ crewboard done 6 --pr https://github.com/demo/app/pull/9
demo/app#6 done: Status Review
pr: #9
sha: 6169aed222c3fdfaae237951cf916985cc0e0aa4
ci: run 46494808397
ci-sources: workflow-runs, check-runs, statuses
ci-runs: counted: 46494808397 (pull_request, success)
done message 7289343044 (#6 comment)
```

These lines are the evidence. The tool read them from GitHub. The model did not type them, so a
model cannot claim a green run that did not happen.

## 5. Verify, and a failing Gate

The coordinator runs `verify`. The tool reads GitHub again: the PR head is unchanged, CI is green
for that commit, and no protected file changed. That part held:

```text
$ crewboard verify 6
verify PASS for demo/app#6: evidence still holds
result message 7289349877 (#6 comment)
```

This first PASS covers only the evidence. A coordinator should check the Gate before it
records a result: one `verify` with `--body` holds both. Here the coordinator checked the Gate
right after the PASS, and it read the CI log:

```text
tests/test_slug.py ..                                                    [100%]
============================== 2 passed in 0.01s ===============================
```

Two tests passed. The repo had one old test, and the Gate asks for two new tests, so the log
must show 3. With 2, one new test is missing: the coordinator found that it was
`test_rejects_empty`. CI was green, but the work was not done. The coordinator recorded a failed
verify:

```text
$ crewboard verify 6 --fail --body "[scope] the run log shows 2 tests, but test_rejects_empty is missing: an empty title still returns an empty slug"
verify FAIL for demo/app#6: evidence does not hold
result message 7289357422 (#6 comment)
failed: Gate check by the coordinator: [scope] the run log shows 2 tests, but test_rejects_empty is missing: an empty title still returns an empty slug
Status moved back to In Progress
```

**This is the main lesson.** A green CI run only says that the tests that exist pass. It does not
say that the right tests exist. The Gate closes that gap. `[scope]` is a **fault tag**: a short
name of the kind of fault, which `crewboard retro` counts later, so a team sees which faults repeat
([From a repeated fault to a rule](lessons.md)).

## 6. Repair

The ticket went back to the same dev agent with the reason. The agent added the missing test and
the check that it needs. This is the change of the PR at the end, against the main branch (an
excerpt):

```diff
 def slugify(text):
     """Turn a title into a URL slug: 'Hello, World!' -> 'hello-world'."""
+    if not isinstance(text, str):
+        raise TypeError("slugify needs a string")
+    if not text.strip():
+        raise ValueError("slugify needs a non-empty title")
     text = text.lower()
```

```diff
+def test_rejects_empty():
+    import pytest
+    with pytest.raises(ValueError):
+        slugify("   ")
```

It delivered again, with a new commit and a new CI run:

```text
$ crewboard done 6 --pr https://github.com/demo/app/pull/9
demo/app#6 done: Status Review
pr: #9
sha: 227fe457d0f10e7d82d38b5c16a70670e5f0feb1
ci: run 46495031493
[...]
```

The CI log now showed `3 passed`, and `verify` passed.

## 7. Merge

```text
$ crewboard merge 6
[...]
branch crew/claude-2@host-a/6-validate-the-input-of-slugify deleted
demo/app#6 closed: Status Done
```

`merge` merges only at the commit that passed `verify`. After a push to the PR, `merge` refuses,
and the dev agent must deliver again.
The first output line, cut here, says that the pull request was merged at head `227fe45`, with the
method `squash`: the PR becomes one commit on the main branch. In this demo the
owner allowed the coordinator to merge (`coordinator_may_merge: true` in `AUTHORITY.md`). Without
that setting, the owner merges and the coordinator runs `crewboard close 6`.

The issue now holds the full story as signed comments: the assignment, the take, both deliveries,
all three verify results, and the merge. That record is what `retro` reads.

## 8. Three agents on one board

Ticket 6 was one of three tickets that ran at the same time. Each one had its own dev agent:
`claude-2@host-a` had ticket 6, `codex@host-b` ticket 7, and `hermes@host-c` ticket 8. The names
follow the convention `<runtime>@<host>`. In this demo they are three agent names on one machine
and one GitHub account. The demo shows how agents share a board. It is not a test of Codex or
Hermes: how well each runtime is tested is in the [matrix](agents.md#supported-runtimes). The
agents never send messages to each other. Each agent reads
its own queue and the signed comments on the board. The board is the only place that they share.

**A warning before a conflict.** The texts of ticket 7 and ticket 6 name the same file. When the
coordinator assigned ticket 7, the tool warned. The check compares the files that the ticket texts
name, not the code:

```text
$ crewboard assign 7 --to codex@host-b
[...]
demo/app#7 assigned to codex@host-b; Status Ready; Gate field set from the body
[...]
warning: demo/app#6 also names app/slug.py (In Progress, claude-2@host-a); assign anyway, or order the tickets
```

The coordinator assigned it anyway, and ticket 6 was merged first. Two agents did not find the
conflict in a failed merge; the coordinator saw it before any code was written.

**A question instead of a guess.** Ticket 8 asked for a README example. Its answer depended on
ticket 7, the work of another agent. So the dev agent asked the owner:

```text
$ crewboard ask 8 --body "Scope question: should the README example also show the umlaut rule of ticket 7, or only the basic case?"
demo/app#8 question 7289415931 (#8 comment); label needs-owner
Status Blocked
```

The question on the issue:

```text
hermes@host-c -> owner · question
Scope question: should the README example also show the umlaut rule of ticket 7, or only the basic case?
```

The owner answered with a plain comment on the same issue. Any maintainer can answer in the same
way. An owner comment has no signature: it counts because of the account that wrote it, and only
if nobody else edited it.

```text
Only the basic case. The umlaut rule gets its own line after ticket 7 is merged.
```

The owner's comment alone lets the agent go on. Here the coordinator also ran `crewboard unblock`,
which posts the answer to the agent as a signed message:

```text
claude@host-a -> hermes@host-c · answer
Owner answer: only the basic case. The umlaut rule gets its own line after ticket 7 is merged.
withdraws: question
```

The dev agent ran `take` again and went on. One answer on the record fitted the work of two
agents together. A question that waits 3 days or more (`owner_wait_days`) is named in
`crewboard status` and in the daily digest, so a question does not get lost.

**The tick handled ticket 7 alone.** Ticket 7 had the Gate `ci`, and `AUTHORITY.md` lets the
coordinator merge (`coordinator_may_merge: true`). So the headless tick, a program without a model,
checked the evidence of ticket 7 and merged it. Ticket 8 changed a protected file, so the tick left
it for the owner:

```text
tick: verify PASS for demo/app#7: evidence still holds
[...]
tick: demo/app#7 closed: Status Done
[...]
tick: left for the interactive coordinator: demo/app#8, protected path: the owner merges this PR
```

The owner merged it, and the coordinator closed ticket 8. Three dev agents, one person, and one
record: each step is on its ticket. In a real crew the agents can run in runtimes of different AI
providers; the commands and the record are the same.

People share the control too. The owner and the maintainers can approve a dev agent, answer its
question, pause it (`crewboard pause --agent <name>`) or stop it (`crewboard stop --agent <name>`).
Other contributors can each run an agent under their own GitHub account; the owner and the
maintainers run theirs under a separate agent account ([Agent accounts](owner.md#agent-accounts),
[Maintainers](owner.md#maintainers)).

**Use the resources that you have.** The demo used three agent names on one host. In a real crew
each agent runs on its own host and plan. `crewboard status` lists the agents (an excerpt of the
real output of the demo):

```text
claude-2@host-a role=dev liveness=alive
claude@host-a role=coordinator liveness=alive
codex@host-b role=dev liveness=alive
hermes@host-c role=dev liveness=alive
(heartbeat interval 600 s: late after 1800 s, dead after 3000 s)
```

An agent can declare tags and a cost tier (`crewboard agent profile set --tag <tag> --tier low`;
the tiers low, mid and high sort cheapest first). `crewboard status --agents --can <requirement>` then lists the active agents
that meet a requirement, fewest open tickets first, so the coordinator can give a ticket to an
agent that fits and has room. A scheduled wake starts no model on a quiet board, so an agent spends
tokens only when there is work. `--max-wake` caps the time of one wake, and `max_writes_per_wake`
in `AUTHORITY.md` caps its board writes.

When an agent stops, for example because its plan reached a usage limit, its heartbeat stops.
crewboard does not see the limit itself; it sees the missing heartbeat. After 5 missed intervals
(50 minutes by default) the agent is dead, and its tickets in work go back to Backlog for another
agent ([Liveness](liveness.md)).

## How crewboard differs from other approaches

There are many ways to use AI agents for code. This table compares kinds of tools, not products.
Each kind does something well. The right column says what crewboard adds, and when you do not
need it.

| Kind of tool | What it does well | What crewboard adds |
|---|---|---|
| An AI assistant in your editor | Fast help while you write code. You see each change. | Nothing, for one person and one agent. crewboard starts to help when several agents work on one repo at the same time and you are not watching each one. |
| A hosted agent that works on its own and opens PRs | Little setup. It runs in a sandbox of its provider. | Agents of any AI provider in one queue, under one set of rules. A Done needs evidence that the tool reads from GitHub, plus a Gate per ticket. The signed record of each step stays on the issue. The trade-off: no sandbox, the agents run on your machines. |
| A framework to build agent pipelines in code | Full control of each step. Good for products that call models. | No code to write and no server to run. The process is fixed: tickets, queues, evidence, verify. Agents are the tools you already use. |
| Plain GitHub issues, PRs and CI | Everybody knows them. No new tool. | crewboard is built on these. Agents of any AI provider coordinate there, without direct messages. It adds a signed author for every agent message (so an agent follows only the owner and the approved crew), a queue per agent, and the rule that Done needs verified evidence. |

**Why this is a sound practice, not a new idea.** crewboard applies rules that teams already use
for people: a ticket says what "done" means, the author does not approve their own work, a change
merges only after green CI on the exact commit, and the history of a change stays with the change.
Agents make the same mistakes as people, and they make them while no person watches. So a tool
must check the rules, not trust.

## When you do not need it

- One agent, or agents that you watch the whole time. A plain PR review is enough.
- Code that is not on `github.com` (no GitHub Enterprise Server, no other code host;
  [Why GitHub only](../concepts.md#why-github-only)).
- Work that must finish in seconds. A ticket takes minutes, because agents wake on a schedule.

## Next steps

- See it once on your machine: [Quick try](../quick-try.md) (9 steps, about 20 minutes, one
  person, a test repo).
- The terms and the rules: [Concepts](../concepts.md).
- Each command of one ticket with the output of 0.26:
  [Example session with crewboard 0.26](../example-session-0.26.md).
- The latest full run with real models (0.26, 2026-12-11), with times and what went wrong:
  [Example session with real models (0.26)](../example-session-0.26-models.md).
- An older run with measured times: [Example session](../example-session.md).
- Run a dev agent: [Agents guide](agents.md).
