# Retro recommendations and a maintainer group

Status: approved 2026-12-01 by the owner, and built in 0.18.0:
Design A as the retro section "Suggestions" and `retro --draft-rules`, Design B as the maintainer
group (`crewboard maintainer add|remove|list`). This page keeps the design and its reasons. The
behaviour is in [retro.md](../spec/retro.md#suggestions) and
[Maintainers](../spec/security-details.md#maintainers).

Owner decisions (2026-12-01):

- Design A: options A1 and A2, with the recommended defaults (thresholds as code constants;
  "comes back" grouped by Gate kind and repo). No model summary (A3).
- Design B: option B1. The root owner (`owner_login`) keeps `init`, the maintainer list, the
  merges of the trust root files and the coordinator role. No keys per maintainer. After a
  security review the list moved from `AUTHORITY.md` to comments in the registry issue (see the
  revision at the top of Design B).

The questions at the end of the page record the choices that the owner had.

This page has two designs. Design A lets `crewboard retro` suggest improvements. Design B
replaces the one owner with a group of maintainers. Each design states what is true today,
with the file that implements it, then gives options, cost, risk and a recommendation. The
questions for the owner are at the end.

## Design A: retro recommendations

### Today

`crewboard retro` reads the signed log and prints a report about the past
([spec/retro.md](../spec/retro.md), [retro.rs](../../../src/retro.rs) for what counts,
[ops/retro.rs](../../../src/ops/retro.rs) for the reads and the output). Facts that bind this
design:

- `retro` writes nothing: no comment, no board field, no cursor, no state file. It makes no
  model call. A headless coordinator may run it.
- The text names no agent. The text and `--json` hold the same data.
- Thresholds are constants of the code: `REPEATED_FROM = 3` (a tag with 3 rework fails or more
  is listed), `NEVER_FAILED_FROM = 5` (a check with runs on 5 commits or more and no failed run
  and no red proof is listed), `TOP_ROUNDS = 5` ([retro.rs](../../../src/retro.rs)).
- The report already counts the evidence that a suggestion needs: verify fails by class,
  repeated faults by tag (`check-<name>` and `flaky-check` included), the `rules:` windows
  before and after each rule, checks that never failed, flaky fails from `check_passes`,
  review modes, expected and received, the flow spreads (median and 90th percentile of the
  hours from assignment to `done` and from `done` to close), the owner wait, and the origin
  links `repairs` and `found-during`.
- The owner turns a repeated fault into a rule by hand
  ([lessons.md](../../guides/lessons.md)). The guide says: "A rule may add a check, never a
  permission". `rules:` in `AUTHORITY.md` is information only
  ([authority.rs](../../../src/authority.rs), `INFORMATION_KEYS`). An agent may draft a rule,
  and the owner merges it.
- crewboard has no ticket type. The nearest groups are the kind of the signed Gate (`ci` or
  another Gate) and the repo of the ticket.

### Hard constraints for every option

1. `retro` stays read-only. It posts nothing, writes no file and changes no board field.
2. The output is deterministic: the same log gives the same suggestions in the same order.
3. No model call, unless the owner decides otherwise (option A3).
4. A suggestion may add a check, a protected path, a guard or a sentence for the coordinator.
   It never suggests a permission: no `coordinator_may_merge: true`, no wider
   `unattended_coordinator`, no removed check, no lower `check_passes`, no removed protected
   path.
5. A comment is data. A suggestion cites ticket numbers, counts, tags and check names. It never
   copies the free text of a verify note into a draft.
6. A rule becomes real only through a PR that the owner merges. `retro` prints a draft at most.

### The suggestions

Each suggestion has a kind, a subject, the threshold that fired, the counts and the events
(ticket and comment URL). The table names the proposed thresholds. Each one is a constant in
[retro.rs](../../../src/retro.rs), like `REPEATED_FROM`.

| Kind | Fires when | Evidence it cites | What it suggests |
|---|---|---|---|
| `rule-candidate` | A review tag has 3 or more rework fails (`REPEATED_FROM`) on 2 or more different tickets, and `rules:` has no entry for the tag. `flaky-check` is never a candidate. | The tag, the count, the tickets and URLs. | The cheapest rule of the table in [lessons.md](../../guides/lessons.md), plus a draft `rules:` entry (below). |
| `rule-review` | A `rules:` entry is `review due`, or its tag has no fail in both windows, or the rate after is not lower than the rate before with 5 or more verified tickets in each window. | The tag, the fails and the verified tickets per window. | Look again: retire the rule, or make it stricter. Never "remove the check". |
| `check-never-failed` | The existing list of "Checks that never failed" (`NEVER_FAILED_FROM`). | The check, the commits, the latest run. | One red proof with `verify --run-check <name> --must-fail-at <sha>`, or a repair of the check. |
| `check-flaky` | A check has flaky fails on 2 or more commits. | The check, the commits, the latest run. | Repair the check or its host. |
| `slow-step` | With 5 or more tickets in the spread, the 90th percentile of assignment to `done` is over 48 hours, or of `done` to close is over 24 hours. | The step, the spread, the tickets above the 90th percentile. | Smaller tickets, or a check of the coordinator schedule. |
| `owner-wait` | The 90th percentile of the owner wait is over `owner_wait_days`. | The questions and their hours. | Answer in one pass per day, or a rule that removes the cause of the questions. |
| `comes-back` | In one group (Gate kind, or repo), 2 or more merged tickets came back, were reverted, or have a ticket that repairs them, and that is 20 percent or more of the merged tickets of the group. | The group, the tickets, the repairing tickets. | A check or a `protected_paths` glob for that group. |
| `untagged-fails` | 3 or more review fails have no tag, and they are half or more of all review fails. | The count and the fails. | Tag each review fail (step 1 of [lessons.md](../../guides/lessons.md)). |
| `mode-holds-up-badly` | A review mode has 5 or more merged tickets, and 20 percent or more of them came back or were reverted. | The mode row of "Review modes". | A check for the Gate, or a stricter mode (for example `unattended_coordinator: verify` instead of `verify-and-merge`). |

The draft `rules:` entry of a `rule-candidate` uses only values that `retro` can prove: the
tag (its form is fixed: lower-case letters, digits and `-`, at most 24), the ticket numbers, and
the UTC day of the report. The `rule` text is a fixed placeholder, so no note text goes into it:

```yaml
rules:
  - tag: formatter
    since: 2026-12-01            # replace with the day of the merge
    review: 2026-12-31           # since + 30 days
    evidence: "#41, #44, #47"    # from retro, cut to 200 bytes
    retire_when: "no formatter fail in 30 days"
    rule: "TODO: the owner writes the rule"
```

### How to keep the noise low

- **Sample floors.** Every kind has a minimum count (table). A period with fewer than 5
  verified tickets gives no `rule-review`, `slow-step`, `comes-back` or `mode-holds-up-badly`.
- **Two tickets at least.** One ticket that fails three times is a ticket problem, not a line
  problem. "Rounds" already shows it.
- **One suggestion per subject.** A tag with a `rules:` entry gives `rule-review`, never
  `rule-candidate` again. A check that is flaky is not also `check-never-failed` (it failed).
- **A cap.** The text prints at most 10 suggestions, the most evidence first, then the kind
  order of the table. `--json` lists all.
- **The cut of `--since`.** A suggestion that rests on a window that `--since` cut says so, as
  the section "Rules" does.
- **No agent names.** A suggestion names tickets, tags, checks, repos and modes, never an agent
  and never a maintainer.

### Options

**A1: printed suggestions with fixed thresholds.** A new last section "Suggestions" in the
text, and `suggestions.rows` in `--json` (per row: `kind`, `subject`, `threshold`, `counts`,
`events`, and `draft` for a `rule-candidate`). All values come from the counts that the report
already has. Two small additions to the pure code: the tickets above the 90th percentile of a
spread, and the merged tickets per Gate kind and repo.

- Cost: about 600 to 900 lines with tests (pure rules in `retro.rs`, one render function, the
  spec section, a paragraph in the guide). No new request, no new key.
- Tests: one positive and one negative fixture per kind, the noise rules, the cap, and a
  check that no note text reaches a draft.
- Risk: low. A wrong threshold makes noise, not a wrong act. The owner still decides.

**A2: A1, plus a draft that the owner can copy.** `crewboard retro --draft-rules` prints only
the YAML of the `rule-candidate` drafts to standard output, so the owner can redirect it to a
file and paste it into the `AUTHORITY.md` PR. `retro` still writes no file itself. (A flag that
writes a file would break the line "writes nothing" of the spec, so this proposal does not use
one.)

- Cost: A1 plus about 150 to 250 lines.
- Tests: the YAML parses with the `rules:` parser of [authority.rs](../../../src/authority.rs)
  once the placeholder is replaced; an empty draft prints nothing and exits 0.
- Risk: low. The placeholder parses, so it does not stop a paste by itself; the `TODO` is visible in
  the review of the PR, and the owner must write the `rule` line.

**A3: an optional summary by a model, off by default.** `retro --summarize --runtime <name>`
passes the JSON report to a model and prints its prose.

- Cost: about 1000 lines or more: runtime selection, a prompt, a budget, tests with a fake
  runtime.
- Risk: medium to high. The output is not deterministic. If the model reads note text, a
  comment can steer it. It breaks "no model call" of `retro`.

### Recommendation for A

Build A1 and A2 together. A2 adds little cost, and the draft removes the hand work of step 4
of the guide while the owner keeps the merge. Do not build A3 now: the counts already say what
a model would say, and a model would add a path from comment text into owner advice.

## Design B: from one owner to a maintainer group

**Revision 2026-12-01.** A security review changed where the list lives. The check "the root
owner merged the last change of `AUTHORITY.md`" reads the git history, and any account with
Write could spoof it. So the list is no longer in `AUTHORITY.md`. The root owner (`owner_login`)
adds and removes maintainers with comments in the registry issue: `/crew maintainer add <login>`
and `/crew maintainer remove <login>` (CLI: `crewboard maintainer add|remove|list`). The GitHub
user id of each maintainer is pinned. A maintainer's acts count from the add to the remove. A
restriction by a former maintainer (reject, stop, pause) still counts. Only the root owner may
run `init`, change the maintainer list, merge the trust root files and approve the coordinator
role. The rest of this page shows the first version (a list in `AUTHORITY.md`) and stays as the record
of the decision; where it differs, this note wins.

### Today: one owner, one login

The owner is one GitHub login, `owner_login` in `.crewboard.toml`
([config/board.rs](../../../src/config/board.rs)). `owner:` in `AUTHORITY.md` is deprecated and
may only agree with it ([authority.rs](../../../src/authority.rs), [board.md](../spec/board.md)).
Facts that bind this design:

- **The owner has no key.** An owner message is a comment of the owner account without a crew
  header ([messages.md](../spec/messages.md), [events.rs](../../../src/events.rs) `classify`).
  Trust rests on the GitHub author, not on a signature. An owner comment that somebody else
  edited stops counting ([comments.rs](../../../src/comments.rs) `untrusted_owner_edit`).
- **The trust root is pinned.** `owner_login` is an identity key. `start` never takes a new
  value from the file: a difference is refused with `board-identity-changed`
  ([agents.md](../spec/agents.md), Board config refresh). So a merged change of the file cannot
  change who the owner is for a joined agent.
- **`AUTHORITY.md` is read from the default branch, and nothing checks who merged it.** `init`
  sets a ruleset that requires a pull request with 0 approvals
  ([init_rule.rs](../../../src/ops/init_rule.rs), [branch-rule.md](../../guides/branch-rule.md)).
  crewboard refuses its own merge of a protected path, but an account with Write can still merge
  such a PR on GitHub. This matters for any list that lives in `AUTHORITY.md`.
- **Agents may not act as the owner.** On a crew board every agent command refuses the owner
  token (`agent-uses-owner-token`, [ctx/token.rs](../../../src/ctx/token.rs)), `approve` refuses
  a join of the owner account (`approve-owner-account`, [registry.rs](../../../src/registry.rs)
  `owner_account_refusal`), and `crew_login` must differ from `owner_login`.

### Today vs proposed, per owner power

"Proposed" is the recommended option B1 (below). "Root owner" is `owner_login`. "Maintainer" is
any login of the group, the root owner included.

| Owner power | Today | Code location | Proposed |
|---|---|---|---|
| Who the owner is | `owner_login`, one login, pinned at join | [config/board.rs](../../../src/config/board.rs) | `owner_login` stays and is the root owner. `maintainers:` adds logins. |
| `init` (board, registry, ruleset) | Owner token only | [ops/init.rs](../../../src/ops/init.rs) | Root owner only. |
| Approve or reject an agent (`/crew approve`, `/crew reject`) | Owner comment in the registry; `approve` needs the owner token | [ops/approve.rs](../../../src/ops/approve.rs), [registry.rs](../../../src/registry.rs) `resolve`, [owner_cmd.rs](../../../src/owner_cmd.rs) | One maintainer for a dev agent. Root owner for the coordinator role (question 6). |
| Pause, resume, stop an agent | Owner token | [ops/lifecycle.rs](../../../src/ops/lifecycle.rs) `run_owner` | One maintainer. |
| `stop --agent <name> --force` | Owner or coordinator | [ops/force_stop.rs](../../../src/ops/force_stop.rs) | One maintainer, or the coordinator. |
| Set the profile of another agent | Owner token | [ops/profile.rs](../../../src/ops/profile.rs) | One maintainer. |
| Move a ticket by hand (`/crew move`) | Owner token | [ops/owner_move.rs](../../../src/ops/owner_move.rs) | One maintainer. |
| `audit` | Owner token | [ops/audit.rs](../../../src/ops/audit.rs) | One maintainer. |
| Answer a question to the owner | Any later owner comment closes it | [ticket/messages.rs](../../../src/ticket/messages.rs) `question_open` | Any later maintainer comment closes it. The address `owner` stays one address for the group. |
| Owner-wait warning (`owner_wait_days`, `[late] owner`) | Names an open question to the owner in `status` and the digest | [ticket/owner_wait.rs](../../../src/ticket/owner_wait.rs), [ops/digest.rs](../../../src/ops/digest.rs), [config/board.rs](../../../src/config/board.rs) | Unchanged. The wait is for the group, not for a person. |
| Merge a PR that changes a protected path | crewboard refuses its own merge (`protected-path-owner-merge`); a person merges on GitHub | [rules/protected.rs](../../../src/rules/protected.rs) | Unchanged refusal. Which merges count: next row. |
| Close after a merge by hand | Counts only when `merged_by` is `owner_login` | [ops/tickets/owner_merge.rs](../../../src/ops/tickets/owner_merge.rs) `owner_of` | Counts when `merged_by` is a maintainer. A PR that changes a built-in protected path counts only from the root owner (question 5). |
| Workflow files (owner route) | The owner applies the patch and merges | [owner_route.rs](../../../src/owner_route.rs) | Same rule as the row above. |
| Trust root files (`AUTHORITY.md`, `.crewboard.toml`, CODEOWNERS) | Protected paths; owner merges | [rules/protected.rs](../../../src/rules/protected.rs) | Root owner only. A change of `maintainers:` counts only when the root owner merged it (below). |
| Release, credentials, delete, new scope, new repo | `needs_owner` advice: the models read it, crewboard enforces nothing; crewboard has no release command | [authority.rs](../../../src/authority.rs) `ADVICE_KEYS` | Unchanged advice. It then means "a maintainer". |
| Agents may not act as the owner | Owner token and owner join refused; `crew_login` differs | [ctx/token.rs](../../../src/ctx/token.rs), [registry.rs](../../../src/registry.rs) | The same for every maintainer login. |
| Owner comments in `retro` | Counted for the owner account | [ops/retro.rs](../../../src/ops/retro.rs) | Counted for the group, with no name. |

### Design questions and the answers of this proposal

- **Signatures.** Today the owner signs nothing. The group keeps this: a maintainer message is
  a headerless comment of a maintainer login. Keys per person would add key handling for every
  person and a second trust list, and owner signing was deferred in an earlier audit. Keys can come
  later without a change of the list format.
- **Edits.** A maintainer comment counts only when it was never edited, or edited only by its
  own author. An edit by another maintainer voids it. This keeps the rule of
  `untrusted_owner_edit` per person.
- **Conflicts.** The registry is read in comment id order, and after an approval or a
  rejection later joins of the name are ignored ([security-details.md](../spec/security-details.md)).
  So the first decision of any maintainer binds, and a `/crew reject` of any maintainer ends the
  agent. Two maintainers cannot race to different keys.
- **One-of-n or quorum.** One-of-n for every crewboard act. A quorum inside crewboard would need
  a second comment type and a wait state. GitHub already has a quorum for merges: with two or
  more people, a ruleset can require 1 approval and code owner review, which a single owner
  cannot use today (GitHub does not let an author approve their own PR).
- **Revocation.** An entry gets `until: <time>`, as `former_repos` does
  ([authority.rs](../../../src/authority.rs)). A comment of that login counts only when GitHub
  created it before `until`. So the past acts stay valid, and the power ends at a fixed time
  that the history shows. Deleting the entry voids all past acts of the login (fail closed):
  its approvals stop binding, and `status` shows those agents as not approved until another
  maintainer approves them. The owner also removes the repo access of the person.
- **What stays single.** The root owner: `init`, the trust root files, the list itself, and
  (question 6) the coordinator role.
- **Migration.** Without `maintainers:`, the group is `[owner_login]`. Every path then gives
  the result of today: same refusals, same counts, same texts. A test runs the existing owner
  fixtures with an empty list and with a list that holds only the owner.

### Options

**B1: a `maintainers:` list in `AUTHORITY.md`, one-of-n, no keys.** A block list of
`{ login: <login>, until: <time> }` items (`until` optional). The root owner stays
`owner_login`. Every command that classifies comments reads the list from the default branch.
The list counts only when the latest commit that changed `AUTHORITY.md` came from a PR that the
root owner merged; otherwise crewboard falls back to `[owner_login]` and `status` and `doctor`
print one line with the reason. This check closes the gap of the 0-approval ruleset.

- Cost: about 1200 to 1800 lines with tests. Every `by(&cfg.owner_login)` call becomes a
  group check with a time (`registry.rs`, `events.rs`, `ticket/messages.rs`, `ctx/token.rs`,
  `owner_merge.rs`, `say.rs`, `status.rs`, `retro.rs` and others). The merge check costs about
  2 requests per read of the file (the commit of the file, then its PR), cached by the blob SHA.
- Risk: medium. The main risk is a missed call site that still compares with `owner_login`
  only; that fails closed (a maintainer's act does not count), not open. A list is reviewed and
  versioned in the repo history.

**B2: a GitHub team, resolved live.** `.crewboard.toml` names `maintainers_team = "org/slug"`,
and crewboard asks GitHub for the membership of each author.

- Cost: about 1000 lines, plus a cache and an error path for each read.
- Risks: high. Org owners and team maintainers change the team outside the repo history, so a
  change of who may approve agents leaves no reviewed trace. Every reader that classifies
  comments (every agent in `watch`) needs a token that can read the org teams, and a repo of a
  personal account has no teams. GitHub answers with the membership of now, so an old comment of
  a person who left stops counting, and a new member's old comments start counting. The
  history of a ticket can change after the fact.

**B3: B1 plus a quorum for high-risk acts.** As B1, and two maintainers must agree for the
coordinator role, for `unattended_coordinator: verify-and-merge`, and for a change of
`maintainers:` (two approving reviews on the PR, checked by crewboard).

- Cost: B1 plus about 800 lines: a second registry comment (`/crew confirm`), a pending state,
  the PR review read, and the texts of `status`.
- Risk: medium. More states give more paths to test. A crew of one or two people cannot use it.

### Recommendation for B

Build B1, with the root owner as the only person who may change the list, the trust root files
and the coordinator role. Leave quorum to GitHub rulesets (required approvals and code owner
review on the protected paths), not to crewboard, and do not build B2, because a team changes
outside the reviewed history and needs an org scope on every agent token.

## Questions for the owner (answered above)

1. Design A: which option? (a) A1 only, (b) A1 and A2 (recommended), (c) A1, A2 and A3.
2. Design A: are the thresholds of the table right for a first release? (a) yes, as constants
   (recommended), (b) yes, but as keys of `AUTHORITY.md` that may only raise them.
3. Design A: may `retro` group "comes back" by Gate kind and repo, with no new ticket type?
   (a) yes (recommended), (b) no, add a ticket type first (new behaviour).
4. Design B: which option? (a) B1 (recommended), (b) B2, (c) B3, (d) none now.
5. Design B: who may merge a PR that changes a built-in protected path (the trust root files,
   CODEOWNERS, workflows) so that `close` counts it? (a) the root owner only (recommended),
   (b) any maintainer.
6. Design B: who may approve the coordinator role? (a) the root owner only (recommended),
   (b) any maintainer.
7. Design B: where does the list live? (a) `AUTHORITY.md`, with the check that the root owner
   merged the change (recommended), (b) `.crewboard.toml` as an identity key, pinned at join,
   so each change needs `join` again on every agent host.
8. Design B: when an entry is deleted instead of closed with `until`, what happens to the past
   acts of that login? (a) they stop counting, fail closed (recommended), (b) they stay valid,
   which needs a read of the file history.
9. Design B: per-person keys for maintainers? (a) not now (recommended), (b) yes, with B1.
