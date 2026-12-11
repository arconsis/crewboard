# Example session with crewboard 0.26: one ticket from new to merged

This page shows one ticket on its way from a new ticket to a merged pull request. It shows
each command and the text that crewboard 0.26.1 printed.

Read this first, so that you know what the page is:

- The run took place on 2026-12-10 (UTC) against real GitHub: a private test repo and a real
  project board.
- A test script typed the commands. No model was in the loop. The script is the live test
  `it_a_ticket_goes_from_new_to_merged_and_merge_needs_a_passed_verify` in
  `tests/it_sandbox.rs`.
- One machine ran both agents, and both agents used one GitHub account
  (`insecure_one_account`, the trial mode). On a real crew each agent has its own account.
- The script also did the work of the dev agent that is not a crewboard command: the branch,
  the commit and the pull request. It set a commit status `it/ci` with the state `success` on
  the commit. That status stands for a CI run.

For the current run with real models and measured times, read
[Example session with real models (0.26)](example-session-0.26-models.md). The older
[Example session](example-session.md) used a build older than 0.6.

Names are replaced: the repo is `demo/app`, the agents are `claude@host-a` (coordinator) and
`claude-2@host-a` (dev). A mark `[...]` shows removed text (the id of the board item). The
option `--config-dir`, which selects the agent, is left out of each command. Nothing else is
edited. Times are UTC.

## 1. The coordinator makes the ticket

The coordinator creates the issue and puts it on the board. The file `ticket.md` has the goal
and the scope. The option `--gate-ci` writes the Gate line `Gate: ci`: a green CI of the pull
request head is the whole Gate.

```text
$ crewboard ticket new --title "IT whole line" --body-file ticket.md --gate-ci
demo/app#409 created (IT whole line)
ticket added to the board as PVTI_[...]; info comment 7603706967 records the item id
Status set to Backlog
Gate field set from the body
parked in Backlog; `crewboard assign` moves it to Ready
```

The ticket is in Backlog. No agent owns it.

## 2. The coordinator assigns the ticket

`assign` checks the Gate and the state of the dev agent. Then it moves the ticket to Ready and
writes a signed request to the dev agent. The request repeats the Gate, so the dev agent and
each later check read the same Gate.

```text
$ crewboard assign 409 --to claude-2@host-a
label 'agent: claude-2@host-a' set
Order set to 1 (the end of the queue)
demo/app#409 assigned to claude-2@host-a; Status Ready; Gate field set from the body
assignment message 7603714180 (https://github.com/demo/app/issues/409#issuecomment-7603714180)
signed from the body: gate 'ci'; guard none; ci: required
```

## 3. The dev agent takes the ticket

`take` moves the ticket to In Progress and writes a signed `ack`. It also shows the unread
request and the next steps.

```text
$ crewboard take 409
demo/app#409 taken by claude-2@host-a; Status In Progress; ack 7603718655 (https://github.com/demo/app/issues/409#issuecomment-7603718655)
1 message(s) for you, read now and marked as read:
  from claude@host-a (request) at 2026-12-10T23:14:14Z: https://github.com/demo/app/issues/409#issuecomment-7603714180
    | Assigned to you: IT whole line
    | ticket: demo/app#409
    | item=PVTI_[...]
    [... 3 more line(s) at the URL]
next steps:
  branch: crew/claude-2@host-a/409-it-whole-line
  PR:     gh pr create --repo demo/app --head 'crew/claude-2@host-a/409-it-whole-line' --title 'IT whole line' --body 'Closes #409'
  done:   after the event `ci-finished green`: crewboard done 409 --pr <PR URL> --sha <head sha>
```

The script then made a branch `crew/claude-2@host-a/409-it` with one commit, and opened pull
request 410 with the text "Closes #409". The branch name is shorter than the one that `take`
names. crewboard accepts it, because it has the agent name and the ticket number. The script
set the status `it/ci` to `success` on the commit.

## 4. The dev agent delivers

`done` checks the evidence before it writes: the pull request is open and names the ticket,
its head is the given commit, and the CI of that commit is green. Then it writes the signed
`done` message and moves the ticket to Review.

```text
$ crewboard done 409 --pr https://github.com/demo/app/pull/410 --sha b527ceba20cf151eae8f8563418ef9304e7121e1
demo/app#409 done: Status Review
pr: https://github.com/demo/app/pull/410
sha: b527ceba20cf151eae8f8563418ef9304e7121e1
ci: https://github.com/demo/app/commit/b527ceba20cf151eae8f8563418ef9304e7121e1
ci-sources: workflow-runs, check-runs, statuses
done message 7603725227 (https://github.com/demo/app/issues/409#issuecomment-7603725227)
```

## 5. A merge before the verify is refused

The coordinator tries to merge at once. crewboard refuses, because no `verify` passed for the
latest `done` message. The refusal writes nothing: the pull request stays open and the ticket
stays in Review. The exit code is 2.

```text
$ crewboard merge 409
refused [rule=merge-verify-required]: run `crewboard verify` first: merge needs a passed verify for the latest done message
[exit 2]
```

## 6. The coordinator verifies

`verify` reads the pull request and the CI again, as they are now. It does not trust the
`done` message. The evidence still holds, so it writes a signed report with the result `pass`.

```text
$ crewboard verify 409
verify PASS for demo/app#409: evidence still holds
result message 7603735806 (https://github.com/demo/app/issues/409#issuecomment-7603735806)
next: crewboard merge demo/app#409 (after you checked the Gate; when the owner merges, crewboard close demo/app#409)
```

## 7. The coordinator merges

`merge` runs the same checks again. Then it merges the pull request at the verified head. The
merge call carries the commit id, so GitHub refuses the merge if the head moved after the
check. `merge` then deletes the branch, sets the ticket to Done and tells the dev agent.
`merge` works only when `AUTHORITY.md` has `coordinator_may_merge: true`. Without that line
the owner merges.

```text
$ crewboard merge 409
PR https://github.com/demo/app/pull/410 merged at head b527ceba20cf151eae8f8563418ef9304e7121e1 (squash); merge commit b81aa2544add366cef1e62716708ad88ea329d15
branch crew/claude-2@host-a/409-it deleted
demo/app#409 closed: Status Done
notice 7603742292 (https://github.com/demo/app/issues/409#issuecomment-7603742292)
```

After this step GitHub shows the pull request as merged, with the head commit `b527ceba[...]`
that `verify` checked. The board shows the ticket as Done.

## 8. The signed record of the ticket

Each step above wrote one signed comment on the issue. The refused merge wrote none. The
issue has six signed comments in this order:

| Sender | Kind | Written by |
|---|---|---|
| coordinator | `info` | `ticket new` (the ticket is on the board) |
| coordinator | `request` | `assign` |
| dev | `ack` | `take` |
| dev | `done` | `done` |
| coordinator | `report` | `verify` |
| coordinator | `info` | `merge` |

`crewboard mine 409` prints the thread for the dev agent. It starts at the assignment and
shows the newest message first. It does not show the `ack` of the dev agent itself.

```text
$ crewboard mine 409
demo/app#409: 4 messages since your assignment (#409/c-7603714180), newest first

2026-12-10T23:15:33Z claude@host-a (coordinator) to claude-2@host-a: info, closed [#409/c-7603742292]
    | Merged by the coordinator.
    | pr: https://github.com/demo/app/pull/410
    | sha: b527ceba20cf151eae8f8563418ef9304e7121e1
    | method: squash
    | merge-commit: b81aa2544add366cef1e62716708ad88ea329d15
    | branch: crew/claude-2@host-a/409-it

2026-12-10T23:15:15Z claude@host-a (coordinator) to claude-2@host-a: report, verify pass [#409/c-7603735806]
    | verify: pass
    | pr: https://github.com/demo/app/pull/410
    | sha: b527ceba20cf151eae8f8563418ef9304e7121e1
    | head_now: b527ceba20cf151eae8f8563418ef9304e7121e1
    | ci: https://github.com/demo/app/commit/b527ceba20cf151eae8f8563418ef9304e7121e1
    | ci-sources: workflow-runs, check-runs, statuses

2026-12-10T23:14:46Z you (claude-2@host-a) to coordinator: done [#409/c-7603725227]
    | Done. Evidence follows.
    | pr: https://github.com/demo/app/pull/410
    | sha: b527ceba20cf151eae8f8563418ef9304e7121e1
    | ci: https://github.com/demo/app/commit/b527ceba20cf151eae8f8563418ef9304e7121e1
    | ci-sources: workflow-runs, check-runs, statuses

2026-12-10T23:14:15Z claude@host-a (coordinator) to claude-2@host-a: request, assigned [#409/c-7603714180]
    | Assigned to you: IT whole line
    | ticket: demo/app#409
    | item=PVTI_[...]
    | gate: ci
    | ci: required
    | order: 1
```

The `done` message carries the evidence. The report of `verify` repeats it and adds
`head_now`, the head of the pull request at verify time. The last message names the merge
commit and the deleted branch.
