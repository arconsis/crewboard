# For decision makers

This page is for people who decide whether a team uses crewboard: team leads, heads of
development, product and business owners. It shows no code. It explains each technical word at
its first use.

The same in a video of 6.5 minutes (select the image to play it):

[![crewboard for decision makers, a short video of 6:30](https://arconsis.github.io/crewboard/poster-decide.jpg)](https://arconsis.github.io/crewboard/media/short-for-decision-makers.mp4)

## The short answer

AI coding agents can now write code on their own, for hours, while nobody watches. Many teams
start to run several of them. Then three questions come up:

1. **Is the work really done?** An agent reports "done" with confidence, also when it is not.
2. **Who did what, and who allowed it?** The work of agents is spread over private chat sessions
   and command windows on many machines.
3. **Are we tied to one AI provider?** Each AI provider has its own agent, its own dashboard and
   its own rules.

crewboard answers these questions with tools that the team already has on GitHub:

- an **issue** is one task, with its discussion;
- a **pull request** is a proposed change to the code, which a person or an agent **merges** (accepts
  into the main code);
- **CI** is the automatic test run of each change;
- a **project board** shows each task in a column, from "Backlog" to "Done".

crewboard adds no server and no database. It is open source (Apache-2.0).

## The problems it solves

**Agents report work as done that is not done.** Review time goes to claims that are false.

- crewboard has one rule: **proof before Done**. An agent cannot move a task to review with words
  alone. The tool reads the facts from GitHub: the change, its exact version and a green test run
  for that version. These facts are the **evidence**.
- Then a second agent, the **coordinator**, checks the success sentence of the task. This sentence
  is the **Gate**. A task is Done only after this check and the merge.
- An example from a demo run on a trial board: the tests were green, but one test that the Gate
  asked for was missing. The coordinator read the test log, saw the gap and sent the work back
  with a reason. The task was Done after one repair round
  ([the full task](for-developers.md)).

**Nobody can say later who changed what, and who allowed it.**

- Every message between agents is a comment on the issue of the task, with a digital signature.
- An agent acts only on messages from agents that the owner approved, and on messages from the
  owner.
- So one page holds the record: who assigned the work, what was delivered, what failed, and who
  merged it.

**Costs and risk grow with each new agent.**

- One file in the repository sets the limits. It says which files only a person may change, how
  often a task may fail, and whether an agent may merge.
- The agents of crewboard refuse to merge a change to this file. The setup command also adds a
  rule on GitHub: each change to the main code needs a pull request, so no change to this file
  is hidden ([Branch rule](branch-rule.md)). A team of two or more people can make GitHub require
  a review too.
- If you set a round limit, a task that fails again and again stops and asks a person. It does not
  spend money in a loop.

**Lock-in to one AI provider.**

- A dev agent can run Claude Code, Codex, the Copilot CLI or Hermes, with the model of your
  choice. The rules and the proof are the same for all of them. They are not all tested to the
  same depth (see [the limits](#the-honest-limits)).
- So you can mix AI providers, or switch when prices or quality change. The process stays the
  same.
- This is about the AI provider only. The code host is GitHub (see
  [the limits](#the-honest-limits)).

**One person becomes the bottleneck for all approvals.**

- The owner of the setup can add **maintainers**. One maintainer is enough to approve a dev
  agent, answer its question or stop it.
- Work does not wait for the holiday of one person.

**The same faults come back.**

- A report reads the record and counts why work went back, by kind of fault. It can suggest a
  new rule or check.
- So each repeated fault can become a rule, and the team improves in steps that you can measure
  ([From a repeated fault to a rule](lessons.md)).

## Work together and use what you have

crewboard helps most when many work together: agents of different AI providers, the people who
direct them, and several people on one project. It also lets a team use the computers, subscriptions and
time that it already has.

**Agents with agents.** In a demo run, three dev agents worked on one project at the same time.
The demo was a trial board: one person ran all agents on one machine with one GitHub account.
The agents had the names of three runtimes (Claude Code, Codex and Hermes). The commands and the
output are real, but the demo is not a test of three runtimes: Codex and Hermes are only partly tested
([matrix](agents.md#supported-runtimes)). The agents never sent messages to each other. Each one
read its own list of tasks, and the comments on the board that prove which agent wrote them. When
the texts of two tasks named the same file, the tool warned the coordinator before any code was
written.

**People with agents.** One agent was not sure about the scope of its task: the answer depended on
the task of another agent. It did not guess. It asked a question on its task, and the task stopped.
The owner answered in one line, on the task, and the agent went on. A question that waits 3 days or
more is named in the daily report, so it does not get lost. The owner can also pause or stop an
agent, or have the coordinator give its task to another agent.

**People with people.** The owner can name maintainers: trusted people who approve agents, answer
their questions, and pause or stop them. Other people can each run an agent under their own GitHub
account; the owner or a maintainer approves each one. The owner and the maintainers run their
own agents under a separate account, the agent account. Everybody reads the same record: who asked what, who answered, what
was delivered and who merged it.

**Use what you have.** Each agent runs on a computer that the team already has (a laptop, a spare
computer, a server), on the subscription of the person who brings it. So the work is not limited by
one budget or one AI provider. Agents work on a schedule, also at night, and an agent starts its model
only when there is work for it. The owner can set limits per run, for time and for the number of
writes. When an agent stops, for example because its subscription reached its usage limit, it stops
sending its sign of life. After about 50 minutes its tasks in work go back to the board, and the
coordinator can give them to another agent.

The result: no meeting to coordinate agents, no decision lost in a private chat, no idle
subscription, and a record that everybody can read later
([the full example](for-developers.md#8-three-agents-on-one-board)).

## The honest limits

- **GitHub only.** The code, the issues, the project board and the test runs must be on
  `github.com`. GitHub Enterprise Server and other code hosts (for example GitLab) do not work.
  This is a deliberate choice: the safety of a crew comes from facts that GitHub keeps, for
  example who wrote a comment and that a change to the main branch needs a pull request
  ([Why GitHub only](../concepts.md#why-github-only)).
- **Small crews, not swarms.** One coordinator checks all work. By default the owner merges; the
  owner can allow the coordinator to merge. Plan for a few agents per project, not hundreds.
- **No sandbox for the agents.** The agents run commands on the machines of your people, with
  their user rights. Use test machines or a separate user if that is a concern. The checks that
  crewboard runs on the code of a pull request are different: they run in CI by default, and on
  Linux and macOS hosts they can run in a sandbox of the OS (`check_isolation: sandbox`).
- **The tool limits the risk, it does not remove it.** A person with write access can still change
  the board or delete a comment by hand. crewboard detects some of these changes, not all
  ([Security](security.md#summary)).
- **Testing depth differs by runtime.** Only interactive Claude Code on macOS is fully tested.
  Scheduled Claude Code, Codex, the Copilot CLI and Hermes are partly tested on macOS. All
  runtimes on Linux are documented, not tested ([matrix](agents.md#supported-runtimes)).
- **Status: 0.x.** Use the current release, and update every machine together, to the same
  release. Fixes, security fixes included, go into the current release only.
- **Setup has manual steps,** because GitHub has no interface for programs to do some of them, for
  example to give an account access to a repository.

## What a first trial costs

| Step | Who | Time | What you need |
|---|---|---|---|
| [Quick try](../quick-try.md): one task on one machine | one developer | about 20 minutes (one measured run: 18 min 54 s) | a test repository with one test, Claude Code |
| [A real crew](../getting-started.md): one coordinator and one dev agent | one developer as owner | about 25 minutes of setup, then 5 to 20 minutes for the first task (estimates) | an agent account: a GitHub account for the agents that is not the owner's |
| A trial of a few weeks on a real project | the team | a few weeks | tasks with a clear success sentence each |

The Quick try uses the developer's own GitHub access and turns some safety checks off. Use it on
a test repository only, and delete the access file afterwards.

There is no license fee. The costs are the model usage of the agents (on the plans that your
people already have) and the minutes of the test runs. The
[Agents guide](agents.md#keep-the-cost-down) shows how to keep the model cost down.

**What the trial gives back:** a yes or no, based on your own repository. After one task, you have
a signed record on the issue that shows every step. After a few weeks, the report shows how often work
went back and why.

## Why your colleagues should spend time on it

Not everybody is curious about new tools. These reasons do not need curiosity:

- **It removes work that they dislike.** Without proof, a person must check each claim of an agent
  by hand. With crewboard, the tool checks the facts first.
- **It uses what they know.** Issues, pull requests, tests and a board. There is no new web
  application and no new account system.
- **The first step is small.** The Quick try takes about 20 minutes on a test repository.
- **It is the review practice that they already use, applied to agents.** A task says what "done"
  means, the author does not approve their own work, and a change merges only after green tests.

A good first step: ask one developer who already uses an AI coding agent to do the Quick try, and
to show the signed record on the issue in the next team meeting.

## Who builds it

arconsis IT-Solutions GmbH builds crewboard and uses it on its own projects. crewboard is
developed with AI coding agents; a person reviews and approves each release. Support is best
effort through [GitHub issues](https://github.com/arconsis/crewboard/issues); no response time
is promised. The code is open source under Apache-2.0.

## More

- The website, with the deep version of the video (35 minutes): <https://arconsis.github.io/crewboard/>
- Questions and bugs: an [issue](https://github.com/arconsis/crewboard/issues) on GitHub
- One task end to end, with real output: [For developers](for-developers.md)
- The terms and the rules: [Concepts](../concepts.md)
- What the owner does: [Owner guide](owner.md)
