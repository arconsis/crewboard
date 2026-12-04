# The backend contract

crewboard works with GitHub only today: GitHub Projects, issues, pull requests and checks (for
example Actions) on `github.com`. GitHub Enterprise Server is not supported. This is a deliberate
choice. The security of a crew comes from facts that the server keeps and that no agent can change.
GitHub gives all of them in one place, so a crew needs no server and no database of its own.

This page lists these server facts. In this page the **backend** is the system that holds the
record (the signed comments), the board, the git repo and the checks. Each row says what
crewboard uses the fact for, which security property depends on it, and where the code is.

The list is the basis for a decision about another host. A host that cannot give one of these
facts cannot keep the security property of that row without a change to the design. This page
promises no other host.

## The twelve server facts

| # | The server fact | What crewboard uses it for | The security property that depends on it | Code |
|---|---|---|---|---|
| 1 | A thread has an address `owner/repo#number`. The address changes only when the repo moves or gets a new name. | The signature of a message contains the address of its issue. After a move, the owner lists the old name in `AUTHORITY.md`. | A signed message cannot be replayed on another issue or in another repo ([Signature](spec/messages.md#signature)). | [canonical.rs](../../crates/crewboard-protocol/src/canonical.rs), [former.rs](../../crates/crewboard-protocol/src/former.rs), [backend/record.rs](../../src/backend/record.rs) (the issue itself) |
| 2 | Each comment has an id that never changes. The ids rise with time over all issues and repos of the host. | The reference `re` of an answer, the list of seen comments in the watch cursor, and the question "who was an agent when this comment was posted" (a span of comment ids in the registry log). | An agent that left cannot speak with an old approval. A message from before the approval does not count. | [names.rs](../../crates/crewboard-protocol/src/names.rs), [cursor.rs](../../src/cursor.rs), [registry.rs](../../src/registry.rs) |
| 3 | Each comment has a creation time and an update time that the server sets, not the writer. The server gives the comments of a repo that changed after a time. | The replay window: the signed time of a message must be near the creation time of its comment. The watch cursor reads the comments that changed after its time. | An old signed message cannot be posted again later as a new one. | [replay.rs](../../crates/crewboard-protocol/src/replay.rs), [cursor.rs](../../src/cursor.rs) |
| 4 | The server shows that a comment was edited. | The first rule of the check of a signed comment: an edited comment does not count. | The text that was read is the text that was posted. | [comments.rs](../../src/comments.rs), [registry/signed.rs](../../src/registry/signed.rs) |
| 5 | The server shows who edited a comment, with the user id of each editor. | A comment of the owner or of a maintainer counts only if it was never edited, or if every edit has the user id of its author. | The holder of an agent token cannot rewrite an answer or a command of the owner ([Edited owner comments](spec/security-details.md#edited-owner-comments)). | [github/comments.rs](../../src/github/comments.rs) (the read of the edit history), [feed.rs](../../src/feed.rs), [comments.rs](../../src/comments.rs) (`EditFacts`) |
| 6 | Each comment has an author account with a login. | The approval binds each agent to one account, by its login. A comment of another account is "foreign". | A stranger cannot speak as an agent. A valid signature from the wrong account does not count. | [events.rs](../../src/events.rs), [registry/signed.rs](../../src/registry/signed.rs) |
| 7 | The server authenticates the owner and each maintainer as an account. An account has a numeric id that stays the same after a rename. | Owner commands (`/crew approve` and the others) are plain comments without a signature. crewboard trusts them because of their author account. The root owner (`owner_id`) and each maintainer are known by the numeric id. | "The owner said yes" is the word of the owner. An agent command refuses the token of the owner or of a maintainer. | [ctx/token.rs](../../src/ctx/token.rs), [owner_cmd.rs](../../src/owner_cmd.rs) |
| 8 | A file can be read from the default branch, at the state of that branch. | `AUTHORITY.md` and `.crewboard.toml` are read from the default branch, never from the branch of a PR. | A PR cannot change the rules that judge it. | [github/api/contents.rs](../../src/github/api/contents.rs), [ctx/authority_file.rs](../../src/ctx/authority_file.rs) |
| 9 | The server refuses a direct push to the default branch. | `init` creates the rule if none exists. `start` and `doctor` check it. | The two files of fact 8 change only through a pull request, never through a direct push. The rule that `init` creates asks for 0 approvals. A required review of the owner is an extra rule that the owner adds ([Branch rule](../guides/branch-rule.md)). | [ops/init_rule.rs](../../src/ops/init_rule.rs), [github/hosting.rs](../../src/github/hosting.rs) (the body of the rule), [services/branch_guard.rs](../../src/services/branch_guard.rs) |
| 10 | The server keeps the facts of a pull request: its head commit, its changed files and who merged it. The merge call names a commit, and the server refuses the merge when the head is another commit. | `merge` sends the SHA that `verify` judged. `verify` and `merge` read the changed files. A merge by the owner counts as the owner's Done. | The merged code is the code that was verified. An agent does not merge a PR that changes a protected path. | [ops/tickets/merge.rs](../../src/ops/tickets/merge.rs), [backend/hosting.rs](../../src/backend/hosting.rs), [github/hosting.rs](../../src/github/hosting.rs), [github/api/pulls.rs](../../src/github/api/pulls.rs), [rules/protected.rs](../../src/rules/protected.rs) |
| 11 | The server gives the results of the checks for one commit. | The evidence of `done`, and the second read of `verify` and `merge`. | A Done with CI proof needs green runs for the exact commit. The tool reads them, not the model ([CI proof](spec/ci.md#ci-proof)). | [backend/checks.rs](../../src/backend/checks.rs), [github/checks.rs](../../src/github/checks.rs), [services/ci_evidence.rs](../../src/services/ci_evidence.rs), [domain/ci/evaluate.rs](../../src/domain/ci/evaluate.rs) |
| 12 | A shared table has one row per ticket and per agent, with typed fields. A row can be read by its id, and a row names its board. | The board: `Status`, `Agent`, `Order`, the heartbeat and the cursor of each agent. | None directly. The board is a copy, and the signed record decides. A row is read by the id from the signed record, and the row names its project, so a row of another board cannot take its place ([Fields](spec/board.md#fields)). | [backend/board.rs](../../src/backend/board.rs), [github/board.rs](../../src/github/board.rs), [board.rs](../../src/board.rs) |

## What is not in the contract

- **A record of deleted comments.** GitHub keeps no trace of a deleted comment. crewboard finds a
  deleted note of the coordinator on its own side
  ([Deleted notes](spec/security-details.md#deleted-notes)).
- **Signatures.** The server stores no key of an agent and verifies no signature. The public key
  of an agent is in its signed join request, and every reader verifies in its own process.
- **Every read.** The list covers the record, the trust root, the merge and the checks. Reads
  that only help the reader (labels, the views of the board) are not in it.
- **Prevention of a hand edit on the board.** A board field that was written by hand is detected,
  not prevented.

## Where the code depends on GitHub

The wire of the protocol (`crates/crewboard-protocol`) has no code that calls GitHub. It needs
facts 1 to 3 only, and it uses a comment id as a name, not as an order. The modules that decide
(`rules/`, `domain/`, `ticket/`, `events.rs`, `registry.rs`) are pure. The modules that call GitHub
are named in the [architecture](architecture.md#layers). What GitHub does in detail, and what
crewboard does about it, is in the [GitHub API notes](github-api-notes.md).

In the code, five traits in `src/backend/` name the calls behind these facts, and `src/github/`
implements them: `Record` the facts 1 to 6 (the threads and their comments), `Identity` the
fact 7 (accounts and their ids), `Hosting` the facts 8 to 10 (the default branch, its rule, the
pull requests and the merge), `Checks` the fact 11, and `BoardStore` the fact 12. The facts 5
and 9 are read in two places: the editors of a comment through `Record`, their ids compared in
`src/comments.rs`; the rule of the default branch through `Hosting`, and through `Checks` where it decides
which checks are required. A second implementation of the traits, the memory backend, exists
only for the unit tests of crewboard, and tests run the same cases on it and on the GitHub
adapter. It checks this mapping; it is no second host, and this page still promises no other
host. The [architecture](architecture.md) has the traits and what still calls GitHub directly.
