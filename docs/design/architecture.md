# Architecture

This page maps the code in `src/` and `crates/` and shows how data moves in one cycle. The behaviour is defined in
the [specification](spec/README.md). The module comments in each file name the spec section they
implement, in the short form `spec/<file>#<anchor>` (for `docs/design/spec/<file>.md#<anchor>`).

crewboard is one binary (`src/main.rs`) on top of a library (`src/lib.rs`), in a Cargo workspace
with two library crates below it:

```text
  crewboard (src/: main, lib, every module below that is not in a crate)
     |                         \
  crewboard-protocol           host-lock
  (crates/crewboard-protocol:  (crates/host-lock: the lock, and the host seams
   the wire; sha2, ssh-key)     clock, spawn, fsutil, ignore; libc)
```

The two crates depend on no crate of the workspace (`tests/layering.rs` checks their manifests),
so they build in parallel and Cargo stops them from importing the rest. `src/lib.rs` re-exports
them under the module names they had (`protocol`, `lock`, `clock`, `fsutil`, `spawn`,
`base::ignore`), so the code and the tests name them as before.

The library holds the other modules, so the integration tests in `tests/` can reach them. Only
`cli` and `exit` (used by the binary) and the modules that the integration tests need are `pub`,
and those are `#[doc(hidden)]`: they are not a supported API. The others are `pub(crate)`, so
rustc reports dead code in them. In the two crates, everything that the binary uses is `pub`, and
rustc does not report an unused `pub` item there; the modules that only the crate uses stay
private.

## Layers

```text
  cli/ (command tree in args.rs, one module per command group, scope.rs for the headless verdict)
     |
  wake/ (the wake flow; calls the commands of ops)
     |
  ops/*.rs (one file or family per command; reads, decides, writes)
     |      \
     |    lock/ (host lock; ops and wake import it), repeat/ (`repeat` verdicts; pure, ops imports it)
     |
  ctx/ (Global, Ctx, AgentCtx, World, token checks; ops, wake and unread import it)
     |
  services/*.rs (read from GitHub, then judge)
     |            \
     |         rules/*.rs, domain/*.rs, ticket/, events.rs, registry.rs, late/ ...  (pure logic)
     |
  board.rs, feed.rs, labels.rs, builtin_workflows.rs  (board and comment IO)
  items.rs, comments.rs  (the types of the answers; no client)
     |
  github/ (GraphQL and REST client, `api/` for the typed REST calls, `projects.rs` for the raw calls of `init`,
           and the implementations of the traits of backend/)
     |
  backend/ (the traits of the seam and their types; imports only base)
```

`ops/` also imports `rules/`, `ticket/`, `board.rs` and `feed.rs` directly, not only through
`services/`. `services/` imports the GitHub layer, the pure modules, `config`, `state` and `base`,
and no command. Only `ops/` and `ctx/` import `services/` (`ctx/` for `Ctx::reader`). `ops/`
imports neither `cli/` nor `wake/`. `tests/layering.rs` fails when:

- a module imports another one that is not on its list of allowed imports, or an allowed import is gone;
- a service imports upward, or anything but `ops/` and `ctx/` imports a service;
- `domain/` imports anything but `base`, `rules` and `authority`;
- the command layer (`cli`, `wake`, `ops`, `ctx`, `headless`, `unread`) or the module graph has an import cycle;
- the core modules (`agent_env` up to `ticket`) import upward;
- the files of `ops/` or of `lock/` have an import cycle, or one of them uses `super::super::`.

The rule of the design: modules that decide are pure. They take facts and return a verdict. The
modules that call GitHub, directly or through a trait of `backend/`, are `github/`, `board.rs`,
`feed.rs`, `labels.rs`, `builtin_workflows.rs`, `services/`, `ctx/` and `ops/`. `domain/` imports no module that does
I/O. `tests/layering.rs` freezes the import graph.

## Module map

### Protocol

`crates/crewboard-protocol/` is the wire of protocol v1, a crate of its own. It depends on no
other crate of the workspace (`tests/layering.rs` checks its manifest), and `src/lib.rs` re-exports
it as `protocol`, so the binary names it `crate::protocol`. `src/error.rs` maps its errors to
refusal ids.

- `crates/crewboard-protocol/src/acts/`: what a message means. `mod.rs` is the one parser of message acts; `ticket.rs`, `close.rs`, `evidence.rs` and `lifecycle.rs` write the act lines of every act (assignment, creation info, reassign, park, close, merge and drop notices, `done` evidence and verify result, stop, leave and late notices). `verify_fail.rs` holds the failures of a verify result: `verify` writes each `failed:` line from it, and `retro` reads the class of a line back. `golden_tests.rs` pins the bytes of each writer and reads them back. Callers still add their own lines to some texts: the assignment's priority, order and reason lines, the full text of a late report, and the `adopts-pr:` line of a `take` ack.
- `crates/crewboard-protocol/src/names.rs`: typed header fields (agent names, kinds, addressees, references, timestamps).
- `crates/crewboard-protocol/src/header.rs`: parse and print the hidden header, the visible line and the body.
- `crates/crewboard-protocol/src/canonical.rs`: the canonical form that is signed.
- `crates/crewboard-protocol/src/signature.rs`: Ed25519 `sshsig` signatures in namespace `crewboard`, made in-process.
- `crates/crewboard-protocol/src/interop_tests.rs`: proof that crewboard and `ssh-keygen` accept each other's signatures.
- `crates/crewboard-protocol/src/former.rs`: former names of the main repo with a cutoff, so old signatures still verify after a move.
- `crates/crewboard-protocol/src/replay.rs`: the replay window inside one issue.
- `src/base/ci.rs`: the results of the checks of one commit as plain values (`Run`, `CheckRun`, `CombinedStatus`, `StatusItem`), and `Shaped`: a list that was read, or the text of the error when the answer had another shape. A backend makes them; the judgement of the CI reads them.
- `src/base/ids.rs`: the catalog of refusal ids. A `Refusal` names its rule with a `RuleId` of this catalog, so a misspelt id does not compile. The [refusal ids](../reference/refusals.md) page is generated from it.
- `src/base.rs`: base types (`Role`, `Actor`, `Refusal`, `Verdict`, `BackendError`, `MAX_PAGES` (the page bound of a list read), `FEED_MAX_PAGES` (the page bound of one read of the comment feed of a repo, over all its windows), `FEED_FULL_MAX_PAGES` (the same bound for the read of the whole feed by `status` and `audit`), and `TicketRef`: one ticket as repo and number, printed `owner/repo#n`, compared with the repo in lower case), and `base::ignore` (`crates/host-lock/src/ignore.rs`) with the named reasons to drop a result on purpose (`best_effort_output`, `best_effort_cleanup`, `child_may_have_ended`). Every module may import it. It imports nothing.
- `src/secrets.rs`: secret scan for every signed post and `ticket new`. It reports the kind and the line, never the secret.
- `crates/host-lock/src/clock.rs` (`clock`): UTC time as `YYYY-MM-DDTHH:MM:SSZ`, without a time crate. It keeps its own copy of the calendar rule of `protocol::names`; `tests/calendar_copies.rs` keeps the two equal.

### Rules

- `src/rules/mod.rs`: the rules as data and pure functions. An answer is `Ok(())` or a refusal that names the rule.
- `src/rules/fields.rs`: the board fields as a type (`Field`, with the name on the board) and which role may write which field (one writer per field). `Board::write` in `src/board.rs` asks this table before every field write.
- `src/rules/status.rs`: ticket status transitions and their writers. `status/table.rs` is the test table of every move.
- `src/rules/reassign.rs`: the reasons of `reassign` and the status they lead to.
- `src/rules/protected.rs`: a PR that changes an authority file is merged by the owner only.
- `src/rules/text.rs`: text helpers (issue reference, `ci:` value).
- `src/rules/lifecycle.rs`: agent lifecycle, single coordinator, coordinator cannot take.
- `src/rules/evidence.rs`: what `done`, `verify` and `merge` need as evidence (PR, SHA, CI).
- `src/rules/limits.rs`: size limits for text fields and message bodies.
- `src/rules/options.rs`: single-select options, written only as a complete list that keeps every id.
- `src/authority.rs`: parse the `AUTHORITY.md` front matter. Unknown syntax is refused.
- `src/capabilities/mod.rs`, `src/capabilities/facts.rs`, `src/profile.rs`: agent profiles, detected host facts, the history of profile changes.

### Operations (`src/ops/`)

One file or family per command group. `src/ops/mod.rs` is the index. A file may import the
modules on the `ops` list of `tests/layering.rs`.

- Setup and join: `init.rs`, `init_ci.rs` (`init --with-ci`), `init_rule.rs` (the branch rule of `init`), `join.rs`, `approve.rs`, `start.rs`, `restart.rs` (the `resume` command), `selftest.rs`.
- Agent setup: `agent/` (`agent add`, `exec`, `env`, `with-env`, `shim`; `add.rs`, `coordinator.rs`, `install_wake.rs`, `wait.rs`, `scheduler.rs`). `install_wake.rs` imports no `wake`: the command layer passes the installer. `crew_token/` (`agent token`, `tty.rs` reads without echo).
- Messages: `say.rs` (signed post), `watch.rs` (`watch` and `poll`), `monitor.rs` (a silent loop around `watch`), `acted.rs` (hidden: the event receipts of a wake), `duties.rs` (the duties of each cycle: owner commands, draining, the dead-agent path).
- Cycle duties: `registry_post.rs` (two writes that the duties share), `log_check.rs` (board `Status` against the signed log), `needs_owner_sync.rs` (keeps the `needs-owner` label true).
- Tickets: `tickets/mod.rs` (the shared pieces) with one file per command or command group:
  `tickets/assign.rs`, `take.rs`, `done.rs`, `block.rs` (`block`, `unblock`, `ask`), `verify.rs`,
  `close.rs`, `reassign.rs`, `merge.rs`, `new.rs`, `order.rs`, `split.rs` and `tick.rs`. The shared
  reads and checks live in `pr_evidence.rs` (PR head, files and named CI runs), `local_gate.rs`
  and `in_progress.rs` (the busy and idle checks). `assign_checks.rs` (checks before an
  assignment) and `board_put.rs` (put an issue on the board) serve `assign`, `new`, `order` and
  `reassign`. `earlier_work.rs` finds the work that an earlier agent left. `pr_read.rs` reads a
  merged PR for `merged_pr.rs` (merged while the dev works), `merged_unverified.rs` (merged
  without `verify`) and `owner_merge.rs` (`close` without `--verified`). `owner_net.rs` and
  `owner_applied.rs` are the safety net of the owner route.
- Reading state: `status.rs`, `queue.rs` (`status --queue`), `agent_row.rs` (one row per agent), `pr_state.rs` (the PR column), `review_wait.rs` (the wait for `verify`), `behind.rs` (how far a PR head is behind its base), `mine.rs`, `agents.rs`, `audit.rs`, `retro.rs` (`retro`: the reads and the output of `src/retro.rs`; it writes nothing).
- Late work: `ops/late.rs` (the reads through the traits of `backend/`, the `poll` duty and the `status` section for the waits of `src/late/`).
- Board config refresh: `board_refresh.rs` (`start` re-reads `.crewboard.toml` from the default branch).
- Agent and crew admin: `lifecycle.rs` (`pause`, `resume`, `stop`), `force_stop.rs` (`stop --force`), `profile.rs`, `prune.rs`, `report_status.rs`.
- Local checks: `doctor.rs` (`doctor`: the headless scope and the branch protection), `repo_migration.rs` (`doctor --repo-move`, a read-only dry run).
- Host tools: `lock_cmd.rs` (`crewboard lock`: the environment and the board probe for `crates/host-lock/`), `repeat_cmd.rs` (`crewboard repeat`: runs a command N times, `src/repeat/` judges), `skill_cmd.rs` (`skill install`, `skill path`), `update_cmd.rs` (`crewboard update`: replace the binary, then `skill install`).

### Host lock and repeat

- `crates/host-lock/` (`lock`): the host lock, a directory with an owner file that a dead agent cannot hold. Inside the crate it imports only `clock`, `fsutil`, `ignore` and `spawn`.
  - `mod.rs` (the lock), `run.rs` (the dispatch, `--pid runner`, `run`), `args.rs` (the command line, exit 64), `help.rs`, `log.rs` (log and answer lines).
  - `owner.rs` (the owner file, a public contract), `snapshot.rs` (all disk reads), `fsmeta.rs` (change time), `judge.rs` (is the lock stale; pure), `takeover.rs` (one atomic winner).
  - `procs.rs` (process facts behind a trait), `board.rs` (the board probe trait: owner dead or gone), `ci.rs` (CI first), `sys.rs` (signals, new session).
  - `detach.rs` (`run --detach`) and `result.rs` (the result file that `wake` reads).
- `src/repeat/` (`mod.rs`, `verdict.rs`, `evidence.rs`): the verdict of one run and the evidence block of `crewboard repeat`. Pure. It imports no crate module.

### Services (`src/services/`)

- `src/services/ticket_index.rs`: the one place that finds tickets. It lists the `crew:work` issues
  (open, newest closed, or all), takes the item id from the signed info comment, learns it into the
  local ticket index, and reads items by id. An id that GitHub cannot resolve any more is dropped and
  the read repeats. It never finds tickets from the item listing.
- `src/services/ticket_loader.rs`: the one way to load a ticket. `load_ticket` reads the issue, its
  valid signed messages and the board item by id. `read_messages` is the message half for a command
  that needs no item.

### GitHub

GitHub is the one backend. What crewboard needs from it, fact by fact, is in the
[backend contract](backend-contract.md).

**The seam.** Five traits in `src/backend/` name what the commands need from the server. A trait
there names no path and no call of GitHub, and the production code of `src/backend/` imports only
`base`. In production each trait is implemented in one adapter file of `src/github/`:

| Trait | What it covers | Adapter |
|---|---|---|
| `Record` (`src/backend/record.rs`) | An issue: read, create, write the body, reopen, close, the lists by label, the pull requests that refer to it, the labels. The comments: of one issue and the feed of a repo (both with an ETag), the edit history, post, edit and delete. | `src/github/record.rs`, `src/github/comments.rs` |
| `Identity` (`src/backend/identity.rs`) | Who the token belongs to (login and user id), its scopes, an account by its login, the write access to a repo, the request budget. The compare of logins and user ids stays in `base` and in the callers. | `src/github/identity.rs` |
| `Hosting` (`src/backend/hosting.rs`) | The trust root (a file of the default branch, with no ref argument, and the reads of the branch guard), a pull request and its files, the merge at the verified SHA, the delete of a branch, reads of a repo (a file, a directory, a comparison, the branches, the commits from a time on), and the rule of the default branch that `init` makes. | `src/github/hosting.rs` |
| `Checks` (`src/backend/checks.rs`) | The results of the checks of a commit as typed values (`src/base/ci.rs`), so the judgement in `src/domain/ci/evaluate.rs` reads no JSON key of GitHub; the workflow files and branch rules that decide whether checks run and are required. | `src/github/checks.rs` |
| `BoardStore` (`src/backend/board.rs`) | The reads and the writes of the board and the built-in workflows of the project. An item is named by an `ItemId` (`src/base/item_id.rs`), stored as plain text. | `src/github/board.rs` |

`Board` (`src/board.rs`) is the one caller of a write of a value, a row or an option list, and
it checks the rules of the crew first. The delete of a built-in workflow has one caller,
`src/builtin_workflows.rs`, and a status update is posted from `src/ops/report_status.rs` only.
A context loads only from a `Backend` (`src/ctx/backend.rs`): `Backend::agent` and
`Backend::owner` are the only ways to make one, so every context has a client from one of the
two orders of a token.

**The memory backend.** `src/backend/memory.rs` implements the five traits for the unit tests of
the crate only (`#[cfg(test)]`; a release build never has it). It holds issues, comments, one
board, pull requests, files, check results and accounts, and the login, user id and scopes of
the token, logs each call, and lets a
test edit or delete a comment as another account, move the head of a pull request or fail a
call. A method that it does not model returns the error "memory backend: <call> is not
modelled"; the three methods without an error type (`branch_protected`, `branch_has_rules`,
`rule_state`) and `Checks::counted` panic with that text. None of them gives a default. `src/backend/contract_tests.rs` runs two lists of cases (the comments; the
repo, its pull requests, its checks and the token) on it and on the GitHub adapter over a
loopback server, so the two cannot drift. It sits beside the HTTP fake of `tests/support`,
which stays the proof of the adapter and of the binary.

**What still names GitHub.** The commands still hold the concrete client (`Ctx::client`), so
the seam is not closed. `tests/layering.rs` keeps the rest as named lists. Each list fails
for a new entry and for an entry that is not true any more, so it can only shrink:

- Rule 1, `rule1_only_the_named_files_name_a_concrete_github_type`: the files outside
  `src/github/` that name `Client`, `Rest`, `paging` or `reqwest`. Seven for good, each with its
  reason (`PERMANENT_GITHUB_TYPES`: the client of a context, the check of a token that
  `crew-token` was given, the read of the board file with the token of `agent add --env-file`,
  the three setup files of `init`, the release download of `update`), and twelve that only the
  stage below would remove (`WAITS_FOR_THE_CTX_STAGE`).
- Rule 2, `no_new_file_outside_the_github_module_names_a_github_call`: no file outside
  `src/github/` names a REST path, a GraphQL call or a raw call of the client, except
  `src/ops/selftest.rs` (it waits for a decision of the owner) and `src/ops/update_cmd.rs`.
- Rule 3, `the_backend_seam_imports_only_base`.
- Rule 4, `rule4_the_command_layer_names_only_the_listed_github_items`: each file of `ops/`,
  `services/`, `ctx/`, `wake/` and `board.rs` names exactly the `github` items of its line in
  `COMMAND_LAYER_GITHUB_ITEMS`. `wake/` and `board.rs` name none.
- Rule 5, `rule5_the_judging_modules_import_no_backend_and_no_command`: `domain`, `events`,
  `registry`, `rules` and `ticket` import no backend and no command.
- Rule 6, `the_memory_backend_is_compiled_only_for_the_unit_tests`, and
  `each_seam_trait_has_one_production_implementation_the_github_adapter`.
- `the_uses_of_the_concrete_client_of_a_context_only_go_down` counts the uses of `ctx.client()`
  and `ctx.board_and_client()` outside `src/ctx/` and `src/github/` (about 130).

**A follow-up, not started.** The stage "`Ctx` over `&dyn` backends" would give each command the
traits instead of the client: about 130 call sites. It would empty `WAITS_FOR_THE_CTX_STAGE` and
let a whole command run on the memory backend. The owner decides whether it is done; it is not
a planned step.

- `src/github/mod.rs`: the client for GraphQL and REST.
  - A GraphQL answer with HTTP 200 and an `errors` array is a failure.
  - A temporary conflict on a write is retried up to 3 times (`retry_conflict`).
  - A transient network failure is retried a bounded number of times (`retry_transient`).
  - Conditional requests use ETags. A 304 is a result, not an error.
  - The base URL is `https://api.github.com`. In a build with debug assertions (the builds of `cargo test`),
    `CREWBOARD_API_BASE` may replace it only with an `http://` loopback host (`test_api_base`,
    `parse_api_base`), so the token never leaves the machine. A release build ignores the variable.
    `get` follows only absolute URLs under the base.
  - The token of an agent command comes from the env file of the agent, else `GH_TOKEN` or `GITHUB_TOKEN`, else `gh auth token` (`github/token.rs`, `resolve_token`). An owner command takes `--env-file`, else the owner's own `gh auth token` (`resolve_owner_token`). Both orders are in `ctx/backend.rs`: `Backend::agent` and `Backend::owner` are the only ways to make a `Backend`, and `Ctx::load` takes a `Backend`, so every context has a client from one of the two orders. The `Backend` is a private field of `Ctx`: `Ctx::client()` lends the client out, and no code can replace the client of a loaded `Ctx`. `tests/layering.rs` fixes the files that turn a token into a client and, per file, the calls of each order. `ctx` passes the token of the loaded env file as a value; each `Client` holds its own token, and nothing in `github/` reads it from a process global. `Debug` hides it.
- `src/github/paging.rs`: bounded paging of REST lists that follows `Link: rel="next"`: at most `MAX_PAGES` pages, and a cut list is an error (`complete`) or a flag that the caller sees (`truncated`). The list reads of `github::api` go through it, except the open PR search (`api::pulls::OpenPrPages`, behind `Hosting::open_pull_pages`), which reads one page at a time with the same bound and stops at the first page with a hit. The CI reads of a commit (`github/checks.rs`) follow the same links through their GET function; a source past `MAX_PAGES` is unreadable, never green. Still one page without a flag: the branch rules (`github/checks.rs`) and the rulesets (`ops/init_rule.rs`).
- `src/github/api/`: typed REST calls of the endpoints that the commands use, so a command formats no REST path for them. `pulls.rs`: the open PR list, the files of a PR. `issues.rs`: one issue, the issues by label, the newest closed ones, the timeline. A whole list is read through `paging.rs`; a read that is one page on purpose (a sample of closed issues, any one selftest issue) says so in its name.
- `src/github/projects.rs`: the raw calls that `init` makes to find or create a project, link repos, create fields and views. `ops/init.rs` decides what is missing.
- `src/github/setup.rs`: the raw calls that `init` makes for the repos: the facts of a repo, the labels, the registry issue with its lock and pin, the permission of the agent account, the two view calls with the REST root of the owner, and the branch, the files and the pull request of the first files. `ops/init.rs` checks each repo name and decides what to create; it formats no REST path and no GraphQL document. These calls are GitHub setup and are not behind a trait of `backend/`.
- `src/board.rs`: the board with its rules: the schema, item reads by id, field writes (every text write checks the size limit). Each call that reads or writes the board takes the store (`&dyn BoardStore`), not the GitHub client.
- `src/items.rs`: the name `ItemSnapshot` for the commands. The type is in `src/backend/board.rs`, its parser in `src/github/board.rs`.
- `src/feed.rs`: comment IO over `Record`. It makes a `Comment` of each comment of the backend, reads the whole feed of a repo for `status` and `audit` (`whole_feed`: for `status` from the local copy plus the changes), keeps the ETag cache of the comments of one issue, reads who edited a comment of a maintainer, and posts a comment once only (`post_once_safely`).
- `src/comments.rs`: the comment type (the shape of the comment cache on disk) and the edit rule: `Comment::edit_facts` gives `EditFacts` (not edited, or edited by the author only, by another account, or by editors that are not known). Unknown editors count as another account.
- `crates/host-lock/src/spawn.rs` (`spawn`): start a child process and retry on "Text file busy".

### Events, state and liveness

- `src/events.rs`: `classify` turns one comment into deliver, security or ignore. Pure.
- `src/registry/signed.rs`: `check`, the one check of a signed comment (not edited, sender, account, signature, replay window, copy). `watch`, the ticket log, the selftest pings, `audit` and the replay of the registry log ask it. Pure.
- `src/cursor.rs`: the watch cursor in the `Cursor` field of the agent item.
- `src/unread.rs`: the unread-message check of `say`, `done`, `block` and `ask`.
- `src/registry.rs`: the registry issue as the source of truth for who may speak.
- `src/registry/chain.rs`: the chain of registry issues from the comments: the valid `/crew registry-next` of the root owner freezes an issue and names the next one, and `chain_cut` compares a chain with the chain memory of a host. Pure; the maintainer group is no input. `src/config/registry_chain.rs` holds the chain of the latest read in the board config (`BoardConfig::registry_post` gives the issue for a post, and an error before a read), `read_registry` in `src/ctx/mod.rs` reads every issue of the chain with its own cache entry, and `src/ops/registry_move.rs` is `crewboard registry-move`.
- `src/late/liveness.rs`: `late` and `dead` are derived from the age of the `Heartbeat` field alone (no ping, no pong), never written.
- `src/ticket/`: ticket facts derived from the board and from signed comments. `messages.rs` (verified messages, questions, blocks, splits), `evidence.rs` (the latest `done` evidence, signed gate and CI lines, verify result), `rows.rs` (creation `info`, board rows, events), `log.rs` (the status that the signed log shows) and `queue_order.rs` (the queue of an agent and the `Order` of a new ticket).
- `src/domain/ci/evaluate.rs`: judge the CI facts of one commit from the answers that were read. Pure.
- `src/domain/ci/triggers.rs`: read the `on:` key of a workflow and judge whether workflows run for crew branches. Pure.
- `src/services/ci_evidence.rs`: `fetch_ci` asks the backend (`Checks`) for the CI sources of a commit (one `CiQuery`) and hands them to `evaluate`.
- `src/services/ci_triggers.rs`: ask the backend (`Checks`) for the workflow files of a repo, the base branch and its rules (`check_repos`, `judge_no_run`) and hand them to `triggers`.
- `src/domain/branch_guard.rs`, `src/services/branch_guard.rs`: is the default branch protected against a direct push of an agent account. The service reads it once per run, the domain judges it.
- `src/late/`: pure rules for late work. `mod.rs`: the table of expected times and `tells()` (who hears of it: dev, coordinator or owner). `scan.rs`: `scan()` (what waits too long) behind the `Probe` trait. `ci.rs`: the CI events. `render.rs`: the texts of a late wait. It also judges the heartbeat of agents. The reads sit behind a probe.
- `src/headless.rs`: the headless scope (rule, reasons, Gate checks); the verdict of each command is in `src/cli/scope.rs`. A scheduled coordinator may only `verify` and `merge` a CI-only ticket.
- `src/owner_cmd.rs`, `src/owner_route.rs`: the owner commands `/crew ...`, and the owner route for workflow files.
- `src/labels.rs`: the labels that make the board readable.
- `src/audit.rs`: what the signed comments show.
- `src/retro.rs`: the retrospective report: what the signed log of the tickets says about a period (verify fails by class, questions and blocks, flow times, the outcome of merged tickets, the checks that never failed). Pure.

### Configuration and checks

- `src/config/` (`board.rs`, `agent.rs`, `dir.rs`, `keys.rs`): `.crewboard.toml` (board config), `<config-dir>/<initiative>.toml` (agent config) and the key folder.
- `src/agent_env.rs`: the env file of an agent (`agent.env`) and the agent token in it. It imports `base`, `error` and `fsutil`.
- `src/state.rs`: the local state file `<config-dir>/state/<initiative>.<agent>.json`. It imports `base`, `clock`, `comments`, `error`, `events` and `fsutil`.
- `src/state/feed_copy.rs`: the local copy of the comment feed of one repo, `<config-dir>/state/feed/<owner>.<repo>.json`: raw comments, checked field by field at each load, written atomically. Only `feed::whole_feed` loads it, and only the report of `status` asks for that (`tests/feed_copy_readers.rs`).
- `crates/host-lock/src/fsutil.rs` (`fsutil`): private-mode check, atomic writes, executable checks. It imports `ignore` and `clock`.
- `src/skill_embed.rs`: the skill files that `build.rs` embeds, with their SHA-256 and version line. It imports no crate module.
- `src/toolchain.rs`, `src/agent_gh.rs`: checks of `start` for build tools and for the identity of the agent's own `gh`.
- `src/error.rs`, `src/exit.rs`: one error type, mapped to the exit codes.
- `src/cli/`: `args.rs` (the clap types), `mod.rs` (`run`, the outcome and the routing of `dispatch`), `scope.rs` (the headless verdict of each command), `overview.rs` (the top-level help) and one module per command group (`crew.rs`, `dev.rs`, `plan.rs`, `review.rs`, `watch.rs`, `host.rs`, `agent.rs`).
- `src/ctx/`: the contexts of a command (`Global`, `Ctx`, `AgentCtx`, `World`); `ctx/backend.rs` makes the client of a command from the agent order or the owner order of a token; `ctx/token.rs` has the token checks (`judge_agent`, `judge_owner`, `require_*`). `authority_file.rs` reads `AUTHORITY.md`, and `registry_view.rs` has the registry reads that several commands share.

### Wake (`src/wake/`)

The unattended wake for a scheduler. It imports `agent_env`, `base`, `clock`, `config`, `ctx`, `error`, `fsutil`, `headless`, `lock`, `ops`, `protocol` and `spawn`, never `cli`.

- One run: `cmd.rs` (`crewboard wake`), `flow.rs` (the phases and what they share), `preflight.rs` (old version, stop file with its hourly try, net back-off), `precheck.rs` (one `poll --quiet` before the lock), `finish.rs` (the wake and its end), `tick.rs` (`--tick`, the headless coordinator without a model), `coordinator.rs` (`--tick --runtime`: after the tick, the model wake of the unattended coordinator; its start rule is in `policy.rs`).
- The wake command: `job.rs` (options and argument vector), `adapters.rs` (the argument vector of each runtime; the runtimes and their facts are one row each in `src/base/runtime.rs`), `runtime.rs` (process group, time budget, signals), `heartbeat.rs`, `procs.rs` (`stop_group`), `words.rs` (shell words), `describe_head.rs` (where the work is after a time-out).
- Events: `events.rs` (the text of the events file), `wake_events.rs` (the file, the receipts, the `.unhandled` copy), `receipts.rs`, `results.rs` (result files of detached jobs), `hook.rs` and `hook_cmd.rs` (`crewboard hook post-tool-use`).
- State and rules: `settings.rs` (flags and `Settings`), `policy.rs` (pure rules, time as an argument), `state.rs` (the state dir), `lockdir.rs` (the wake lock), `steps.rs` (the board calls behind a trait: in process or as a subprocess).
- `install/`: `wake install`, `uninstall` and `status`. `plan.rs` makes the plan, `apply.rs` writes it, `units.rs` has the unit texts, `sys.rs` is the host behind a trait, `foreign.rs` finds jobs under other names.
- Tests of a whole run: `cmd_tests/`, one file per topic. `fakes.rs` scripts the board calls (`Scripted`), `rig.rs` runs the flow in a temp dir with a fake clock.

## Data flow of one cycle

### Message: `say` to `poll`

```text
agent A                                     GitHub                         agent B
-------                                     ------                         -------
say (ops/say.rs)
  secrets.rs scan, unread.rs check
  protocol/header.rs + canonical.rs
  protocol/signature.rs  -> sig
  feed.rs post_comment  ------------------> issue comment (header + body)
                                                                 poll / watch (ops/watch.rs)
                                                                   registry.rs: who may speak, which key
                                                                   feed.rs feed_since (ETag, cursor.rs)
                                                                   events.rs classify:
                                                                     verify signature, to=B, not seen
                                                                   deliver -> printed event
                                                                   cursor.rs moves after printing
```

A comment with a bad signature does not reach the agent as a message. `classify` returns a security
event instead.

### Ticket: `take` to `merge`

```text
coordinator: assign   -> Agent field + signed message          (ops/tickets/assign.rs)
dev:         take     -> Status In Progress                    rules/status.rs checks the transition
dev:         done     -> signed done with pr, sha, ci          rules/evidence.rs + domain/ci judge
coordinator: verify   -> signed verify for that head SHA       (no Status write on a pass)
coordinator: merge    -> PR merge call carries the SHA         (ops/tickets/merge.rs)
                         branch deleted, Status Done, signed message to the dev
```

Every step reads the facts from the board and the signed comments (`services/ticket_loader.rs`,
`ticket/`, `items.rs`), asks the pure rules, and only then writes. A merge is the one write
that cannot be undone, so it is the first write of `merge`.
