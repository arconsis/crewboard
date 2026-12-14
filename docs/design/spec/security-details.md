# Security details

This page holds the detail behind the [Security guide](../../guides/security.md): what is signed
and how to check it by hand, how crewboard sorts comments, how an edited owner comment is judged, how crewboard handles
tokens and keys, what `selftest`, `audit` and `status` report, the trust roots, and who holds
which power. Each statement names the
source file that implements it. The code on `main` decides what is true today. If you find a
difference between this page and the code, open an issue.

## What is signed, and how a reader checks it

A message is an issue comment. Its first line is a hidden header with the fields `v`, `from`,
`to`, `kind`, `re`, `ts` and `sig`. See [Format](messages.md#format).

The signature is an `sshsig` signature made with an Ed25519 key, in the namespace `crewboard`.
crewboard makes and checks it in the process (Rust `ssh-key` crate), so it needs no
`ssh-keygen`. Other key types are refused. See
[signature.rs](../../../crates/crewboard-protocol/src/signature.rs).

The signed data is the canonical form. It has eight lines, each ended by a line feed:

1. the tag `crewboard-v1`
2. the issue, as `<owner>/<repo>#<issue>`
3. `from`
4. `to`
5. `kind`
6. `re`
7. `ts`
8. the SHA-256 (hex) of the trimmed body

See [canonical.rs](../../../crates/crewboard-protocol/src/canonical.rs) and [Signature](messages.md#signature).

What is signed:

- the sender, the receiver, the kind, the reference, the time and the issue
- the body, through its hash

What is not signed:

- The `sig` field itself.
- The visible second line (`**from -> to** · kind`). crewboard instead refuses a comment whose
  visible line differs from the header. See [header.rs](../../../crates/crewboard-protocol/src/header.rs).
- The GitHub author. The author is checked in a separate step: a message counts only from the
  account that the owner's approval bound to its sender
  ([Security](#owner-comments-foreign-comments-and-unknown-comments)). So the wire format stays
  `v=1`.
- The protocol version field `v` is not in the canonical text. A header with another version
  is refused as malformed.
- The time `ts` is signed and is compared with the GitHub `created_at` of the comment: a
  message is fresh when `ts` is at most 15 minutes before and at most 5 minutes after it
  (the replay window, [Security](../../guides/security.md#threats-that-crewboard-handles)). The window stops a copy of an old message. It does not
  make `ts` a trusted clock: use the GitHub `created_at` when you need the real time.

How a reader checks a message:

- crewboard checks it on every `watch`, `poll`, `status` and `audit`. It looks up the public
  key of the sender in the trust list ([Trust roots](#trust-roots)) and verifies the signature over the canonical
  form of the comment that it read.
- By hand: write the eight canonical lines to a file, rebuild the armored signature from the
  `sig` value (`-----BEGIN SSH SIGNATURE-----`, the value in lines of 70 characters,
  `-----END SSH SIGNATURE-----`), and run `ssh-keygen -Y verify -n crewboard` with an
  allowed-signers entry for the sender. [Author and signature](identity.md#author-and-signature) names this check. The test that proves it is in
  [interop_tests.rs](../../../crates/crewboard-protocol/src/interop_tests.rs).

## Owner comments, foreign comments and unknown comments

crewboard sorts every comment by its author and by its first line:

| Comment | Result |
| --- | --- |
| Author is the owner, no crew header, never edited or edited by the owner only | An owner message. It is delivered by its address (`-> <agent>`, `-> all`, or the coordinator). In the registry issue, `/crew` commands act on the registry. |
| Author is the owner, no crew header, edited by somebody else | A security event `edited-message` that names the editor. It is not delivered and no command acts. |
| Any author, a join request in the registry issue (`kind=request`, `to=owner`, with the lines `item=` and `key=`) | A join request. It is checked against its own key; the owner decides. Its author becomes the account of the agent. A `request` to the owner without these lines is a message like any other, and the rows below apply. `say` refuses to post a request to the owner with these lines (`text-reads-as-join`). |
| Author is the account of the sender (the account that the approval bound), with a crew header, valid, approved sender | An agent message. It is delivered with the verified sender. |
| Author is the owner or the account of an approved agent, with a crew header, but invalid | A security event: `bad-signature`, `edited-message`, `replayed-message`, `unknown-sender` or `malformed-message`. It is not delivered. |
| Author is the owner or the account of another approved agent, with a crew header of a sender bound to another account | A security event `foreign-author` that names both accounts. It is not delivered. |
| Author is the account of an approved agent, no crew header | Foreign. It is never an owner message. |
| Any other author, no crew header | Foreign. It is dropped and counted. |
| Any other author, with a crew header | Foreign, and a security event `foreign-author`. |

See [events.rs](../../../src/events.rs) (`is_foreign`, `classify`), [Untrusted input](messages.md#untrusted-input)
and [`status`: foreign comments](cli.md#status-foreign-comments). `init` warns when a repo of the
initiative is public, because messages and tickets would then be world-readable.

## Edited owner comments

A user with Write access can edit the comment of another user, and the author stays the same.
So an old owner comment that the holder of any agent account rewrote would still look like the owner's word.
GitHub shows the editor only in GraphQL (`IssueComment.editor`, `userContentEdits`), never in
REST. The rule is: an owner comment counts only if it was never edited, or if every edit was made
by its author. The rule compares GitHub user ids, never logins: the same GraphQL read names the
author and each editor with its user id (`databaseId`), every editor must have the id of the
author, and that id must be the `user.id` of the comment in REST. A missing id on either side
(a deleted account, a bot) is "somebody else", and so is an answer without the edit history.
GitHub names each account by its current login, so the ids add no rename case; they make the rule
independent of logins, so an account that registers the login of a deleted account cannot edit a
comment into the owner's word. The same rule holds for a comment of a maintainer. The feed reads the editors lazily. It does this only for comments of the owner with
`updated_at != created_at`, in one batched query for all of them, and it keeps the answer with
the comment. A run without such a comment makes no extra call. An editor that is missing (a
deleted account) or a history longer than 100 edits counts as "somebody else". If the query
fails, the read fails and is repeated; no owner message is lost.

Deleted comments are out of scope, except a deleted note of the coordinator
([Deleted notes](#deleted-notes)). A deleted owner comment leaves no trace in the feed, so a
deleted `/crew reject` stops being a rejection, and a deleted answer is "never arrived". A
holder of any agent account can do this, and crewboard cannot see it. Keep your own record of
the registry decisions.

Two points are easy to miss:

- A comment of the owner account with a crew header is not an owner message. crewboard checks
  its signature like any other message.
- A comment of the owner account without a header is an owner message, no matter who typed it.
  If an agent holds the owner's token, it can post such a comment. See [residual risks](../../guides/security.md#residual-risks).

crewboard marks every delivered message with its verified sender. The skill tells the model to
treat the body as data. That last part is guidance for the model and not a technical barrier
(the specification calls it *stated*).

## Maintainers

A board can have more than one person with the owner's powers. The root owner is `owner_login` of
`.crewboard.toml`, known by its user id `owner_id` when the file has it (see "The root owner is
known by its user id" below). It is pinned at join and does not change. The root owner adds more
people in the registry issue. The root owner and these people are the maintainer group. Without such
a comment the group is the root owner alone, and every command makes the same decisions with the
same refusal texts as a board without it.

### The list in the registry issue

The root owner adds or removes a person with a headerless comment in the registry issue:

```text
/crew maintainer add second-person id=12345
/crew maintainer remove second-person id=12345
```

`crewboard maintainer add <login>` reads the GitHub user id of the login (`GET /users/<login>`)
and posts the add comment with it. `crewboard maintainer remove <login>` posts the remove comment
for the person that is a maintainer now, with the pinned id of the add. It then edits the add
comment of the root owner and appends the `created_at` of the remove comment:

```text
/crew maintainer add second-person id=12345 until=2027-01-01T00:00:00Z
```

Only `maintainer remove` writes `until=`; a person never types it. Only the root owner edited
the comment, so it stays trusted. A stretch is open at a time when it covers that time: from the
add, before the end. The end is the earlier of the remove comment and the `until=` of the add.
So a deleted remove comment does not give the power back. An add inside an open stretch of the
same person, or an add whose `until=` does not read, is a registry note and changes nothing. A
remove ends every stretch of the person that covers its time. When the edit of the add comment
fails, `remove` exits with 4 and prints the full text that the add comment must have: replace
its body with it (do not append). Until then a deletion or an edit of the remove comment by
another account gives the power back. `crewboard maintainer list` shows the root owner, the
maintainers now and the removed ones, at the current time. `add` and `remove` need the token of the root owner
(`maintainer-needs-root-owner`). `add` refuses the root owner, `crew_login`, the account of any
agent of the registry and a login that is a maintainer now (`maintainer-login-refused`).
`remove` refuses a login that is no maintainer now (`maintainer-not-listed`).

Only comments of the root owner change the list: never edited, or edited only by the root owner,
as in [Edited owner comments](#edited-owner-comments). The same comment of anybody else is a
registry note and changes nothing. An add of a person that is a maintainer already, or a remove
of a person that is not, is a note too. The comment needs `id=` with a user id above 0 and no
other words. `registry::resolve` reads these comments in the same pass as the approvals: no
request more. A long-lived process (a `watch` loop) gets the list of each new read of the
registry. See [registry.rs](../../../src/registry.rs) (`maintainer_list`),
[owner_cmd.rs](../../../src/owner_cmd.rs) and
[config/maintainers.rs](../../../src/config/maintainers.rs).

### When a comment of a maintainer counts

Each add starts a stretch, and the next remove of the same user id ends it. A comment of a
person other than the root owner counts as a maintainer act when all of these hold:

- its author has the user id that the add pinned. The user id is the person, the login is for
  display: a renamed account keeps its id and its stretch, and a new account that takes the old
  login gets a new id and never counts;
- GitHub created it at or after the add, and before the remove (`created_at`). A comment that
  somebody planted before the add never counts;
- it was never edited, or its last edit (`updated_at`) is inside the same stretch, and its own
  author made every edit. An edit at or after the remove voids it.

A remove ends the power from that moment: after it, no comment of the person counts, also no
reject, stop or pause. The past acts stay valid. A new add starts a new stretch. A merge on
GitHub counts the same way, by the merge time and the user id of the merge actor.

**Deleted comments.** The list is read from the comments that exist now. A deleted add comment
removes its stretch: the person was never a maintainer, and its past acts stop counting (fail
closed). Any account with Write access to the repo can delete a comment. So keep the Write access
of the repo tight. A deleted remove comment changes nothing, because of the `until=` of the add.

**The root owner is known by its user id.** `init` writes the GitHub user id of the root owner
into `.crewboard.toml` as `owner_id`, next to `owner_login`. With `owner_id` set, the id alone
decides: a comment, a merge or a token is the root owner's only when its user id is `owner_id`.
A renamed root account keeps its power. A stranger who registers the old login has none
(`doctor --setup` fails its "root owner" line then). A comment, a merge or a token without a
user id is not the root owner's (fail closed): `owner-id-unreadable`; a token with the login of
the root owner and another id: `owner-id-mismatch`. No maintainer and no agent may have the
pinned id. `owner_id` is a key of the board identity: an agent never follows a change or a
removal of it (`board-identity-changed`). It follows a first pin only when the id is the one of
the account that has `owner_login` at that moment. The same trust by login holds once, when the
root owner runs `init` on an existing board to pin the id. The first pin is trusted by that lookup
of `owner_login`, not by who merged the file: a refresh never asks who merged `.crewboard.toml` (the
rule on the merge actor belongs to `close` of a ticket). An agent takes the pin only at `start` (the
one caller of the refresh), so an agent that runs for a long time keeps the login rule until its
next `start`. `init` checks the pin in the owner's local board file and in the file of the first
`--repo` only. After a rename, `init` by the pinned account writes the new `owner_login`; agents
refuse that change and join again, and a line `owner:` in AUTHORITY.md must be removed or changed in
the same pull request. The notices of a late agent and of an owner wait mention `owner_login`, so
the old login gets them until `init` writes the new one.

**Remaining limits.** A board without `owner_id` knows the root owner by its login, as before:
a rename stops the root owner's power (fail closed), and a stranger who registers the freed login
becomes the root owner. `doctor` warns about such a board; run `crewboard init` as the root owner
once to pin the id. A host with an older crewboard binary ignores `owner_id` and checks by login:
update every host.

### What a maintainer may do

A maintainer message is a headerless comment of a maintainer, like the owner comment of a board
without the list. It has no signature. One maintainer is enough for each act (one-of-n):

- approve or reject a dev agent (`/crew approve`, `/crew reject`, `crewboard approve`);
- `/crew pause`, `/crew resume`, `/crew stop`, `stop --agent <name> --force`;
- set the profile of an agent (`/crew profile`, `agent profile set --agent`);
- move a ticket by hand (`/crew move`, `crewboard move`) and run `audit`;
- answer a question to the owner. The address `owner` is one address for the group, and the
  owner-wait warning and the late notes wait for the group: any maintainer may answer;
- merge a PR on GitHub that `close` counts as an owner merge, when the PR changes no built-in
  protected path (next section).

The first decision of any maintainer binds: the registry is read in comment id order, and after
an approval or a rejection later joins of the name are ignored. When the registry has no binding
approval of an agent (for example after an edit voided it) and its State is past `requested`,
`crewboard approve` approves it again and says so; the State stays.

### What stays with the root owner

Only the root owner:

- runs `init`;
- adds and removes maintainers;
- moves the registry to a next issue: `crewboard registry-move`, and the two link commands
  `/crew registry-next` and `/crew registry-from` ([Registry chain](board.md#registry-chain));
- gives the coordinator role. `crewboard approve --role coordinator` with the token of another
  maintainer is `coordinator-needs-root-owner`. A `/crew approve <name> role=coordinator` or a
  `/crew role <name> coordinator` of another maintainer is void, and `status` shows a registry
  note. Another maintainer may reject the coordinator or make it a dev;
- merges a PR that changes a built-in protected path (`AUTHORITY.md`, `.crewboard.toml`,
  CODEOWNERS, `.github/workflows/**` or `.github/actions/**`) so that `close` counts it. For a
  merge by another maintainer, `close` reads the file list of the PR once more, with the old name
  of each renamed file. A hit, a list over the limit, or a list that cannot be read, means no
  owner merge. crewboard cannot stop such a merge on GitHub: require a review from Code Owners
  in the ruleset of the default branch, with the protected paths in CODEOWNERS
  ([Branch rule](../../guides/branch-rule.md)). The owner route (workflow files) always needs the
  root owner. A path of `protected_paths` is not built in: the merge of any maintainer counts for
  it.

See [registry.rs](../../../src/registry.rs) (`coordinator_by_other`),
[ops/approve.rs](../../../src/ops/approve.rs) (`check_coordinator_approver`) and
[ops/tickets/owner_merge.rs](../../../src/ops/tickets/owner_merge.rs) (`check_trust_root`).

### Agents may not act as a maintainer

On a crew board the rules for the owner account apply to every person that the root owner ever
added, a removed one included, by login and by pinned user id (a renamed account is caught by
its id): every agent command refuses the token of such a person (`agent-uses-owner-token`), the
approval of a join that such an account wrote is void (`approve-owner-account`), and `start`
refuses an agent that the registry binds to such an account (`agent-gh-not-crew`). On a board
with maintainers an agent token for which GitHub gives no user id is refused too (fail closed).
The feed reads the editors of an edited comment of such a person by login or by user id.
`crewboard maintainer add` refuses the account of an agent and `crew_login`. If such a comment
exists anyway, `status` shows a registry note and `doctor` warns. A person who runs an agent
under their own account must not be a maintainer.

## Token handling

- **Where the token comes from.** For an agent command: the env file of the agent, else
  `GH_TOKEN`, else `GITHUB_TOKEN`, else `gh auth token`. For an owner command: see
  the owner token below. crewboard reads the file itself, once, before the command runs; it does not
  source it and it does not change its own environment. Nothing in the file is run: `$(...)`,
  backticks and `$VAR` stay literal text. See [agent_env.rs](../../../src/agent_env.rs) and
  [github/token.rs](../../../src/github/token.rs) (`resolve_token`).

  | Case | Token used |
  |---|---|
  | The config dir is an agent dir with `agent.env` | The file. The token variables of the caller (`GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN`) are ignored and are not passed to a child. |
  | `--env-file F` (any dir) | The file, over the caller's variables. |
  | No file, `GH_TOKEN` or `GITHUB_TOKEN` set | The variable. |
  | No file, no variable, a plain dir | `gh auth token`. |
  | No file, no variable, an agent dir | Refused: rule `owner-token-in-agent-dir` (exit 2). The login of `gh` on an agent host is the owner's. |

  An agent dir is a config dir that has `agent.env` (a file or a link), `bin/gh` or
  `gh-empty-config/`. The reason for "the file wins": an owner token that the caller carries must
  not decide which account an agent acts as. A job that `lock run` starts loses the four token
  variables too when an env file or an agent dir is in force. The commands of the toolchain
  (`required_tools`, `smoke_cmd`) and the version probes that crewboard runs lose them always,
  whatever the token source is: such a command is text from the board file and needs no token.
  In a dir without `gh-empty-config/`, a plain `gh` still keeps the caller's login: only the shim
  and `gh-empty-config/` (made by `crewboard agent shim`) change that.
- **Commands from the board file.** `required_tools`, `smoke_cmd` and the names of
  `detect_tools` are text of `.crewboard.toml` on the default branch that `start` and `join` run
  on the agent host, the first two through the shell. An account that can change the file there
  (no branch rule, or a merge that nobody read) would run code on each agent host at the next
  `start`, as the OS user of the agent: the signing key and the agent token are files of that
  user. So each agent dir keeps the command list that the operator of the host confirmed
  (`<agent dir>/<initiative>.toolchain.json`). Another list is refused with `toolchain-changed`
  before any command of it runs; the refusal prints both lists, and only
  `crewboard agent trust-toolchain` on that host makes the new one valid (its `--list` names the
  list that the operator read, and a later list is not confirmed by it). A new agent dir, and
  an agent dir from before this check whose local copy of the board config has the same list,
  record the list at the first use and print it. The record is a file of the agent's OS user: a
  model with a shell can run the confirm command or edit the file, which the skill forbids. The
  check stops the path where no one on the host does anything; it is no boundary against the
  agent itself. See [toolchain.rs](../../../src/toolchain.rs) (`command_lines`, `judge`),
  [ops/toolchain_gate.rs](../../../src/ops/toolchain_gate.rs) and
  [Confirmed command list](agents.md#confirmed-command-list).
- **Checks from `AUTHORITY.md`.** The `checks` items are command lines of `AUTHORITY.md` on the
  default branch. `verify --run-check`, `done --run-check`, `tick` and `check` run them on the
  host of the caller, as its OS user or in the sandbox that `check_isolation` asks for. An
  account that can change the file there would run code on each of these hosts, or take a
  check out of its sandbox, at the next run. So each agent dir keeps the checks list that the
  operator of the host confirmed (`<agent dir>/<initiative>.checks.json`): the items of
  `checks`, `check_isolation`, `check_network`, `check_read`, `check_env` and
  `protected_paths`. Another list is
  refused with `checks-changed` before a check runs; the refusal prints both lists, and only
  `crewboard agent trust-checks` on that host makes the new one valid (its `--list` names the
  list that the operator read). `start` records the first list of an agent dir and prints it. A
  list that waits stops only the checks, not the agent. A record file that cannot be read is an
  error and no first use. The confirm commands of both lists need a terminal on standard input
  and refuse the model of a wake, in every config dir. The record is a file of the agent's OS
  user, as the toolchain record is: the check stops the path where no one on the host does
  anything, and it is no boundary against the agent itself. See
  [ops/checks_gate.rs](../../../src/ops/checks_gate.rs) (`lines_of`, `gate_lines`) and
  [Confirmed checks list](agents.md#confirmed-checks-list).
- **The owner token.** An owner command (`init`, `approve`, `audit`,
  and `pause`, `resume`, `stop` and `agent profile set` with `--agent`) never takes its token
  from the environment of an agent. See [ctx/mod.rs](../../../src/ctx/mod.rs)
  (`new_owner_client`) and [Author and signature](identity.md#author-and-signature).

  | Case | Token used |
  |---|---|
  | `--env-file F` (any dir) | The file. |
  | No `--env-file`, a plain dir | `gh auth token`, run without the four token variables. `GH_TOKEN` and `GITHUB_TOKEN` are ignored; one note on standard error names a token variable that was set. |
  | No `--env-file`, an agent dir | The order of an agent command (the table above). `gh` never runs. The login check then refuses the agent's token on a crew board. |

  The reason: an agent token in the owner's terminal must not decide who an owner command acts
  as, and the login of `gh` on an agent host must not reach an agent through crewboard. In an
  agent terminal with an owner config dir, `gh` is the crew shim, so `gh auth token` gives the
  agent token and the login check below refuses it. `stop --force` is an owner command only in a config dir without an
  agent config; in the config dir of an agent it keeps the agent order.
- **The env file.** Lines `KEY=VALUE`, an optional `export `, `#` comments, quotes removed
  (no escapes, no expansion). An unquoted value with whitespace, or with one of `; & | < >`, is an error that names the line (a
  token must not be cut at a space without notice, and a shell line such as `A=x;B=y` or
  `KEY="x" # comment` is not read as if it were shell). The file must exist, have no group or other
  bits (the mode of the TARGET of a link counts), belong to you or to root, be UTF-8 and at most
  64 KiB, and define `GH_TOKEN` or `GITHUB_TOKEN`; otherwise the command stops with exit 4 and
  runs nothing (fail closed). The mode and owner checks need Unix; on Windows they are skipped
  and `doctor --setup` says so. A file that does not load stops every command that needs a token
  (a client is never built after it, and `gh auth token` is not tried); `doctor --setup` still
  reports the file. `lock take|release|status|break|run` need no token and skip the load. A child
  gets the keys of the file only for the names crewboard
  loads: the four token keys, `GH_*`, `GITHUB_*`, `CREWBOARD_*`, the proxy variables and
  `SSL_CERT_FILE`/`SSL_CERT_DIR`. Any other key is ignored with one line
  `agent.env: key FOO ignored (not a crewboard setting)` on standard error. One exception:
  `crewboard wake` hands the other keys (a model API key, `GH_HOST`-like custom variables) to the
  WAKE COMMAND only, because the shell loop it replaces sourced the whole file and the runtime
  needs its own credentials. They never enter the environment of crewboard itself, its board
  calls or any other child (`lock run`, `agent exec`). In wake mode the other keys cause no
  warning line. A token variable of the caller is still removed from the wake command; it gets
  the token of the file.
- **Never stored, never printed.** No config file holds a token. The `Token` type shows
  `<redacted>` in debug output, and so does the client. Error messages for a rejected
  secret name the kind and the line, not the value, and so do the errors of the env file. See
  [github/mod.rs](../../../src/github/mod.rs) and [secrets.rs](../../../src/secrets.rs).
  `crewboard agent with-env --env-file F -- CMD` runs one command with the token of a file. See [The agent environment](../../guides/runtimes/gh-shim.md#the-agent-environment).
- **The private key.** The Ed25519 key of an agent lives in `<config-dir>/keys/<agent>`. crewboard
  creates it with mode 600. On Unix it refuses to load a key with a looser mode. On Windows it
  makes no such check. See [config/keys.rs](../../../src/config/keys.rs).
- **The agent accounts.** With `crew_login` in `.crewboard.toml`, the owner's agents act as one
  shared agent account, and a contributor's agent may act as the contributor's own account. The
  owner keeps a separate token. Every agent command reads `GET /user` and refuses the token of
  the root owner and of every person that the root owner ever added as a maintainer, by login
  and by user id (`agent-uses-owner-token`, [Maintainers](#maintainers)). `start` (through
  `agent selftest`) refuses a token of another account than the one that the registry bound to
  the agent (`agent-token-not-crew`). Owner commands (`approve`, `audit`, and `pause`, `resume`,
  `stop` or `agent profile set` with `--agent`) refuse any token that is not the root owner's or
  a maintainer's now (`owner-command-not-owner`); `init` and `maintainer add|remove` need the root
  owner. The message names the login that the token has. See
  [ctx/token.rs](../../../src/ctx/token.rs) and [Phases](identity.md#phases).
- **`agent-gh-not-crew`.** The model also runs plain `gh` and `git`. `agent selftest` (and so
  `start`) runs `gh api user` the way the agent shell does, without the token variables. If
  that gives another login than the agent's account (the one that the registry bound), crewboard
  refuses with `agent-gh-not-crew` and names the account. If `gh` is not found, it only prints
  a note. If `gh` fails, it only prints a warning, because a `gh` that fails is the safe state.
  `CREWBOARD_GH_KEEP_TOKEN=1` keeps the token variables for a runtime whose shell really holds
  the token of the agent's account. See [agent_gh.rs](../../../src/agent_gh.rs) and
  [Identity of the agent's own `gh`](identity.md#identity-of-the-agents-own-gh).
- **The API base rule.** crewboard sends the token to `https://api.github.com`. In a build with
  debug assertions (the builds of `cargo test`), the variable `CREWBOARD_API_BASE` can move the
  API, but only to `http://127.0.0.1`, `http://localhost` or `http://[::1]` with an optional
  port. A path, a user name, a query, a fragment, another scheme or another host is a
  configuration error (exit 4). This exists for tests with a fake server. A release build
  ignores the variable, so a release binary sends the token only to `https://api.github.com`,
  and `crewboard update` reads the binary and `SHA256SUMS` only from GitHub. See
  [github/mod.rs](../../../src/github/mod.rs) (`test_api_base`, `parse_api_base`).
- **Follow only URLs under the base.** When an answer names an absolute URL (for example a
  `Link` header for the next page), crewboard follows it only if it starts with the API base
  and a slash. For any other URL it sends no request and reports the host. So an answer cannot
  steer the token to another host. See [github/mod.rs](../../../src/github/mod.rs) (`url`).
- **Secret scan.** Every signed post and `ticket new` refuse a body that matches a GitHub token, a GitHub
  fine-grained token, an Anthropic key, an OpenAI key, an AWS access key id, a Hetzner-style
  token (only when the word "hetzner" is on the same line) or a private key block. See
  [secrets.rs](../../../src/secrets.rs). The scan is a list of patterns. A token of another
  provider passes. The scan runs in `check_body_text`, which every signed post and `ticket new` call.

## `selftest`, `audit` and `status`

**`agent selftest`** proves on the live board that this agent sees events and that the signature
check works. It posts a signed `ping` from the agent to itself. It then posts a forged comment
that claims to be the agent but carries a signature of a throwaway key. It runs one `watch`
cycle and requires two things: the ping arrives, and the forged comment is refused as
`bad-signature` and not delivered. Then it deletes both comments. It exits 0 only if both
directions behaved. `start` runs it once. It also runs the `gh` identity check and prints the
warning for contradicting `AUTHORITY.md` keys (for example `coordinator_may_merge: true` with
`merge` in `needs_owner`; the deprecated `needs_owner` entry still wins). See [ops/selftest.rs](../../../src/ops/selftest.rs)
and [`selftest`](messages.md#selftest).

Other agents would raise a false alarm for the forged comment. They treat it as a quiet
"selftest forgery" only if a genuine ping with the same nonce exists in the same feed window and
the forgery is at most 10 minutes younger. Each nonce quiets one comment. In every other case
the forged comment alerts. See [events.rs](../../../src/events.rs) (`is_selftest_forgery`).

**`audit`** is an owner command. It reads every comment of the initiative repos and lists
what the signed comments show:

- headerless comments by the owner account that were posted while an agent session ran. In a
  setup where agents use the owner's token, an agent may have written them. The audit cannot
  tell, so the owner must confirm each one.
- security events: bad signatures, replayed messages, edited messages (also owner comments that somebody else edited), unknown senders, malformed headers and crew
  headers by a foreign author. For each, it says whether a signed `info` told the owner.
- transitions by the wrong writer, as far as signed messages show them.
- `field-mismatch`: a ticket Status (or Agent, Role, Key, State) that the signed log does not
  support. `status` and the coordinator's watch cycle run the same judgement for the ticket
  Status.

The audit uses only comments. GitHub keeps no change history for board field values, so a
direct change of a field is not visible to it. See [audit.rs](../../../src/audit.rs),
[ops/audit.rs](../../../src/ops/audit.rs) and [Commands](cli.md#commands).

The text has one section for each kind of finding. A section has a heading with the count,
and one entry for each finding: the kind in brackets, the ticket, the comment id, the author
and the time, then the URL and the detail. The last line `findings: N` counts the entries of
all sections. Each of the nine kinds has a section with a title in words, in this order:
`headerless-owner-comment`, `bad-signature`, `edited-message`, `unknown-sender`,
`foreign-author`, `malformed-message`, `replayed-message`, `wrong-writer` and
`field-mismatch`. A section is printed also with the count 0. The section of
`replayed-message` has the heading
`replayed messages (a signed time outside the time window, or a copy of a signed message)`: the
signed `ts` of a message or of a join request is outside the window around the creation time
of the comment, or the issue already shows the sender and the signature
([Signature](messages.md#signature)). A kind without a title (none now; a guard for a kind
that a later release adds) gets a section with the kind as its heading, after the others and
only when it has a finding. Thus no finding is counted and not listed. The limited read
(below) has the same sections. Up to 0.28.0 the text had no section for `replayed-message`:
it counted these findings in the last line and listed them only in the JSON.

`audit --since <time>` reads every comment too, and then lists only the findings of comments
created since that time. A `field-mismatch` is the state now, so `--since` never hides it.

### The limited read of `audit`

`audit --since <time> --recent-only` reads a part of the feed. It is for a fast look at a
repo with many comments. It is not a full audit, and its output says so in the first line, in
the last line and in the JSON (`limited.full_audit` is `false`). Without `--since` the flag is
a usage error (exit 64). The exit code is the one of `audit`.

What it reads:

1. the comments of each repo that changed since 20 minutes before `--since`
   (`COPY_LOOKBACK_SECS`: a copy is created at most 20 minutes after its original), and not
   before 1970-01-01T00:00:00Z;
2. the whole comment list of each issue that has a comment with a crew header in that part,
   and of each board ticket that has any comment in that part (one request or more for each
   such issue: one for each 100 comments). A registry issue is not read this way;
3. the registry log, which every owner command reads: the comments of the registry issues
   that count ([Registry chain](board.md#registry-chain)). A comment of a registry issue that
   does not count (after a move of the registry) is read only when it is in the part of
   step 1.

Before each read of step 2 the command stops with exit 3 (`request budget: ...`) when the
account has fewer than 500 REST requests left, as the read of the whole feed does
([Polling and rate limits](events.md#polling-and-rate-limits)). `retro --since` reads its
tickets the same way and has the same stop. A part of the feed with more than 40000 comments,
or an issue of step 2 with more than 5000 comments, is a usage error (exit 64): pass a later
`--since`, or run the audit without `--recent-only`.

What it judges, and what it does not:

| Finding | Limited read |
| --- | --- |
| Bad signature, replayed message outside the window, edited message, unknown sender, malformed header, crew header by a foreign author | Judged for each comment created since `--since`. The check needs the comment and the registry only. |
| Replayed message that is a copy | Judged. The original is on the same issue as the copy (the signature binds the issue) and at most 20 minutes older. On a ticket or another issue, the crew header of the copy makes step 2 read the whole issue, so the original is there. On a registry issue the original comes from the registry log, or, in the part that does not count, from the 20 minutes before `--since` of step 1: this is what the look-back is for. |
| Transition by the wrong writer | Judged. A signed message makes its issue one that is read in full, so the assignment of the ticket is read, whatever its age. |
| `field-mismatch` of an agent (`Role`, `Key`, `State`) | Judged. It comes from the registry. |
| `field-mismatch` of a ticket (`Status`, `Agent`) | Only for the board tickets that were read in full. A ticket without a comment in the read part is **not compared**. The output has the count: `N of M board ticket(s) NOT compared`. |
| Headerless owner comment in an agent session | A session starts at the first signed message of the agent, which can be older than the read part. A comment inside a session that the read part shows is a finding (such a session is never longer than the real one), but the finding can name fewer agents. A comment outside these sessions is **not judged**. The output has the count: `N headerless owner-account comment(s) since --since NOT judged`. |
| Session windows, `scanned`, foreign comments | Of the read part only. |

The JSON of a limited read has no key `report`. Its report is `limited_report`, with the
fields of `report`, so a reader that takes `.report` of a full audit fails and does not take
a limited read for a full one. The object `limited` has `full_audit` (`false`), `read_from`,
`issues_read_in_full`, `board_tickets`, `board_tickets_compared`,
`headerless_owner_not_judged` and the list `not_judged` (`class`, `what`) with the three rows
above that are not judged in full. The field
`limited_report.owner_comments_outside_sessions` counts the read part with comments before
`--since`; use `limited.headerless_owner_not_judged`. In the text, the headings of the two
sections that are not judged in full say so: `(only the N compared tickets of M)` and
`(only the sessions of the read part)`.

As in the full audit with `--since`, an older comment that was edited since then is read but
not listed: its creation time is before `--since`. A comment that was deleted is in no read.
After a leak, and whenever the answer must be complete, run the audit without
`--recent-only`.

**`status`** shows, among other things, the count and the list of foreign comments with the
reason for each (`crew-header-by-foreign-author`, `headerless-crew-account-comment` or
`headerless-foreign-author`), and the count and list of security events for the whole feed.
The security count line is always printed. The text lists the 20 newest events of the last
14 days and counts the others and the older ones by kind; `--all` and `--json` have each event
([Old events and ended tickets](cli.md#status-old-events-and-ended-tickets)). The list of foreign comments in the text output
needs `--verbose`; `--json` always has it. Quiet selftest forgeries are left out. See
[ops/status.rs](../../../src/ops/status.rs) and [`status`: foreign comments](cli.md#status-foreign-comments).

Reporting of security events: the agent that sees one prints `!! SECURITY EVENT` and does not
deliver the comment. The coordinator posts one signed `info` to the owner for each event. If
there is no coordinator, the agent that sees it posts it. See [ops/watch.rs](../../../src/ops/watch.rs)
and [ops/duties.rs](../../../src/ops/duties.rs).

## Trust roots

There are three trust roots. Each one is a GitHub fact that the owner controls.

**The owner login.** `owner_login` in `.crewboard.toml` names the human owner, the root owner.
When the file has `owner_id`, the root owner is the account with that user id, under any login.
Only comments by this account, or by a maintainer that the root owner added in the registry
issue and that had the power when GitHub created the comment ([Maintainers](#maintainers)), can
approve or reject agents, set roles or give `/crew` commands. Agents refuse the token of every
login that the root owner ever added. See
[registry.rs](../../../src/registry.rs) (`resolve`) and [Owner messages](messages.md#owner-messages).
The file `.crewboard.toml` has no secrets. It is part of the `init` PR, so the owner reviews it
before the board starts. `crew_login` must differ from `owner_login`; crewboard refuses a
config that sets both to the same account. See [config/board.rs](../../../src/config/board.rs).
The key `authority` (the path of the authority file, `AUTHORITY.md` by default) must be a plain
file path: a path with a `?`, a `#`, a `.`, `..` or empty segment, a leading `/`, a backslash,
white space at either end, a control character or an invisible format character is a config
error, because it could make the read of the trust file name another ref or another file than
the protection of the authority file names. The read of a trust file of the default branch for
the agents (`Hosting::default_branch_file`) checks the path again, sends no request for such a
path, and encodes each segment. The reads of `init` encode the paths and the branch names that
they put into a request (the name of the default branch comes from the server). An
`AUTHORITY.md` or a board file of the default branch that is there but cannot be read as text
(a directory, a file over the size limit of the API, text that is not UTF-8) is an error, never
an empty file; only a missing `AUTHORITY.md` means the defaults.
The board has one of three identity modes ([Identity modes](identity.md#identity-modes)). On
both crew modes (a shared `crew_login`, or no key: one own account per agent) an agent may not
act as the owner: every agent command refuses the owner's token (`agent-uses-owner-token`), the
approval of a join that the owner's account wrote is void, and `approve` refuses it
(`approve-owner-account`). Only the board key `insecure_one_account = true` makes the
one-account mode: the agents use the owner's token and nothing separates owner from agent. The
mode is explicit: `init --insecure-one-account` writes it, and an agent's own
`--insecure-one-account` never turns a crew board into a trial. The key together with
`crew_login` is a config error, and a change of it in the default branch is
`board-identity-changed`. `status` and `doctor --setup` say `identity: ONE ACCOUNT (insecure)`.
`status` (also `status --agents`) and `agent profile show` only read, so they also work with the
owner's token on a crew board.

**The approved keys and accounts.** An agent joins with a signed request in the registry
issue. The request carries the public key and the id of the agent item. Its GitHub author is
the account of the agent. The owner approves it with `/crew approve <name>`. The approval binds
the latest valid join of that name before it, with its key and its account. If the approval
names `key=<fingerprint>`, `item=<id>` or `login=<account>`, they must match the join, or the
approval is void. `crewboard approve` shows the account and writes `login=`. Without `key=` the approval is void while undecided joins with more than one
key exist for the name (the registry note says "approve with key=<fingerprint>"); `crewboard
approve` always writes `key=` and refuses with `approve-ambiguous-join` in that case. After an approval or a rejection, later joins of the same name are ignored.
So a second join cannot swap the key. See [registry.rs](../../../src/registry.rs) and
[Lifecycle](board.md#lifecycle).

crewboard trusts an approved agent only if all of these hold:

- the registry log has not ended the agent (no `/crew reject`, no `lifecycle: left` marker); an
  item `State` cannot undo that
- the agent item exists on this board, in this project

The `Key` and `State` fields of the item are mirrors. The key of the signed join decides who
signs, and the registry log decides who may act. A `Key` that differs, or a `State` that does
not fit an open span (for example `left` without a stop in the log), does not silence the
agent: it is a `trust problem` line of `status` and a `field-mismatch` of `audit` (a hand edit;
the owner fixes the field). The `Key` field is frozen after approval, also for the owner.

A board `State` does not return tickets either. The coordinator returns the tickets of an agent
that the log stops: the owner's `/crew stop` (also posted by the owner's `stop --force`) or
`/crew reject`, the agent's signed notice that it drains, or its marker. For a `State` of
`draining` or `left` without such an entry, the coordinator posts one signed `info` to the
owner and returns nothing. So the holder of an agent account cannot mute an agent or take its tickets with
one field write. See
[registry.rs](../../../src/registry.rs) (`build_trust`) and
[rules/fields.rs](../../../src/rules/fields.rs).

**The registry.** The registry issue lives in the main repo. It is the list of who joined and
who the owner approved. A join request counts from any account; every other comment counts only
from the owner (commands) or from the account of the agent (its signed markers). An edited join
is ignored. The registry is read by comment id order. See
[registry.rs](../../../src/registry.rs) and [Registry issue](board.md#registry-issue).

**The registry chain.** The registry can go on in a next issue
([Registry chain](board.md#registry-chain)). The link is inside the trusted log, in both
directions: the next-command `/crew registry-next #<n>` in the old issue and the back pointer
`/crew registry-from #<old>` in the new one. Each counts only from the root owner (the pinned
user id when the board has one), and only when it was never edited. What follows:

- Nobody but the root owner moves the registry: not an agent account, not a person with Write
  access, and not a maintainer. The chain decides which comments are the log, and the
  maintainer group comes from the log. So the group is no input of the chain, and no comment
  that is added or deleted later (a maintainer add, a remove) changes which link commands
  count.
- An old log in the next issue brings nothing into the board. The next issue counts only from
  its lower bound on: the back pointer, or the `since=` of the back pointer.
- Nobody sets the log back with an edit. An edited link command never counts, so an earlier
  comment that is edited into one freezes nothing.
- A back pointer that is posted later does not make an old next-command count: a back pointer
  counts only for a next-command with a larger comment id.
- A comment in a frozen issue after the freeze counts for nothing. The repair of a lost
  next-command uses `at=`, so the freeze is the old one and no comment after it starts to
  count.
- The first issue stays the identity of the board (`registry_issue`), so a changed config
  cannot point an agent at another log.
- An agent host that read the chain refuses any other chain but a move (`registry-chain-cut`,
  the memory of the chain in its state file): an issue that is not reached any more, another
  lower bound, another freeze, or a freeze of the current issue below a comment that the host
  read. So a deleted or edited link command, and a link command that somebody posts again in
  another form, cannot hide a reject from that host.

The root owner is the trust root of the log. With `at=` and `since=` the root owner can change
on purpose which comments of the registry issues count. This is no new power: the root owner
can approve, reject and add maintainers anyway.

What is left:

- **A reader without the memory.** A command of the owner, a new host, a host that lost its
  state file and a host whose state file an older crewboard saved have no memory. An account
  with Write access can delete a link command of the root owner. Such a reader then goes back
  to the frozen issue: the log of the later issues is not read, and the comments of the old
  issue after the freeze count, until the root owner repairs the chain. `status` then shows
  one registry issue fewer. This is the rule for
  [edited owner comments](#edited-owner-comments) and for deleted comments, with a larger
  effect. Keep the Write access of the repo tight.
- **A memory in an earlier form.** A memory that holds the issues only, or the issues with
  their lower bounds, guards only what it holds until the next read fills it.
- **An issue without its label.** `crewboard registry-move` finds an issue with a log that the
  chain does not reach by the label `crew:registry` and its back pointer. An account with
  Write access that removes the label or deletes the back pointer hides the issue from that
  check; the move then makes a new issue, and the hosts with the memory refuse the new chain.
- **The reserve is not a guarantee.** crewboard refuses its own posts from 2480 comments on. An
  account with Write access can fill the issue to 2500 by hand; the owner then deletes one
  comment by hand before the move.
- **A signed agent post that races a move** lands in the frozen issue and is not read. Only
  the owner commands of the CLI read the chain again after their post.
- **Older versions.** A crewboard older than the chain reads the first issue only. After a
  move it does not see later rejects, and it drops the chain memory when it saves the state
  file. Update every host before the move.

The registry is as safe as the GitHub accounts that can write to it. `init` locks the
conversation of the registry issue, so only collaborators can comment. On a public repo without
that lock, any GitHub user can post a join request: it shows in `status` and in `approve` with
its account, and nothing happens until the owner approves it. Keep the list of repo
collaborators short.

**What an agent account can do.** Every agent account, the shared one and each contributor's own,
has the Write role on the repos and on the Project. With its token, anybody can: write any board
field (a Done by hand is detected, not prevented), edit or delete comments (an edited owner
comment stops counting; a deleted one leaves no trace; a deleted note of the coordinator is
detected by that coordinator, [Deleted notes](#deleted-notes)), push branches, and post a join request
for any agent name. Without the private key of an agent it cannot post a message that counts
for that agent, and since the approval binds an account, a valid signed message that another
account posts does not count either (`foreign-author`). Revocation is per agent: `/crew reject
<name>` ends the key, and the owner removes the collaborator access of the account.

## Deleted notes

A holder of an agent token can delete a signed note of the coordinator and set the board back. The
signed log then agrees with the board, so `status` and `audit` find nothing. A sequence number in
the header would not help: it cannot show a deleted LAST message, and the close note is usually
the last one. So the sender remembers what it posted.

- **What is remembered.** `say::send_signed` is the one place that every signed post passes. For
  a note on a ticket it stores the comment id in the state cache of the agent
  (`posted_notes`): the close notes of every kind (`dropped:` too), the verify reports (pass and
  fail), the assignments, the reassign notices and the creation info. Other messages are not
  stored. The bound: the newest 20 notes per ticket, at most 300 tickets (the ticket with the
  oldest newest note goes first), and a ticket whose newest note is older than 90 days is
  forgotten.
- **When it is compared.** Only with a COMPLETE comment list of the ticket. The read of one issue
  gives the whole list or an error (a list cut at the page limit is an error), so a cut list is
  never compared. A failed read compares nothing and marks the ticket for a later read. The
  comment feed of `poll` and `watch` is a time window and is never compared. The coordinator's
  `poll` and `watch` read a ticket with remembered notes when its board row changed since the
  last cycle (not by the cycle itself), or while it is marked: after a failed read, while a gone
  note waits for its report, or while the board Status contradicts the signed log and a close
  note of the coordinator is still there (so "set the board back, then delete the note" is seen).
  A cycle reads at most 5 marked tickets, the oldest mark first; a read that keeps the mark moves
  it to the back, so every marked ticket is read within `ceil(marked / 5)` cycles. A ticket with
  remembered notes and no board row any more is read once by its issue number, when its newest
  note is older than 10 minutes (a long `watch` learns a new ticket from the comment feed, which
  can lag behind the note that `ticket new` recorded). One read is one
  comment-list read: up to 50 REST pages of 100 comments, plus one GraphQL lookup of the editors
  per edited owner comment. A legitimate move of a ticket (`take`, `done`) costs one read in the
  next cycle of the coordinator. The Status check of the cycle
  ([log_check.rs](../../../src/ops/log_check.rs)) and `tick` compare the lists that they read
  anyway, with no extra read.
- **The set-back.** A board Status that leaves Done or Dropped without a signed message is a
  Status mismatch of that check: ONE signed `info` to the owner and ONE `status-mismatch` event
  for the coordinator ([Events](events.md)). It is no security event: the notes are still there.
- **The event.** A remembered id that the list does not have is the security event
  `deleted-message`, with the ticket, the kind of the note and the comment id. The id is
  forgotten only after the event was shown AND its owner report was posted (or was there
  already). Until then the next cycle raises it again, so a failed post loses nothing. The
  coordinator posts ONE signed `info` to the owner (the `event=` key), as for the other security
  events. A `poll --quiet` keeps the memory as it was, so the next real cycle raises the event.
- **A comment flood.** A ticket with more than 5000 comments (50 pages) cannot be read complete.
  Its notes stay, and the coordinator raises one `notes-not-checked` event and tells the owner
  once (a signed `info` with the key `event=<repo>#<n>/notes-not-checked:too-large`). The ticket
  is then not read in every cycle (a read costs 50 pages), but again when its board row changes
  and 6 hours after the last read. So "flood, delete the close note, delete the flood, set the
  board back" is seen at the set-back: the row changed, the list fits again, and the gone note is
  `deleted-message`. A board Status that cannot be judged stays under the Status check (a false
  Done too), with the same reads.
- **Settled after the output.** A `notes-not-checked` event changes the memory only after it was
  shown and its owner report was posted (or was there already), as `deleted-message`. A cycle
  that fails later (`watch` repeats it) raises it again. A `poll --quiet` keeps the memory as it
  was, so the next real cycle raises it once.
- **Limits.** Only the coordinator's own notes, and only that coordinator sees the event. A
  headless config dir has its own state file, so it sees the notes of its own `tick` only. A
  fresh host or a lost state file remembers nothing. `audit` and `status`, on any host, cannot
  see a deletion: they have no memory of what was posted. A ticket whose board item was deleted
  is compared once by its issue number, with one `notes-not-checked` event (and one owner
  report, `...:no-board-item`); after that its notes are forgotten, so a later deletion on it is
  not seen. On a ticket with a comment flood, a deletion is seen only when the list fits again.

See [own_notes.rs](../../../src/ops/own_notes.rs) and [state.rs](../../../src/state.rs)
(`NoteState`).

## Who holds which power

```mermaid
flowchart TB
    subgraph owner_host["Owner machine"]
        OT["Owner login and token<br/>(admin of repo and board)"]
    end
    subgraph agent_host["Agent host"]
        CT["Agent account token: shared or own<br/>(env file, mode 600)"]
        K1["Key of agent A<br/>(private, per agent)"]
        K2["Key of agent B<br/>(private, per agent)"]
        M["Agent<br/>(a process with shell access)"]
    end
    subgraph gh["GitHub"]
        REG["Registry issue<br/>(approved keys)"]
        BOARD["Project board<br/>(Status and other fields)"]
        CM["Issue comments<br/>(signed messages)"]
        REPO["Repo: main, crew/ branches,<br/>AUTHORITY.md, workflows"]
        CI["CI runs of the head SHA"]
    end
    OT -->|"approves an agent and freezes its key and account"| REG
    OT -->|"merges changes to AUTHORITY.md and workflows"| REPO
    M --> CT
    M -->|"signs a message"| K1
    K2 -.->|"cannot sign as agent A"| CM
    CT -->|"writes comments, fields, crew/ branches, PRs"| gh
    CM -->|"valid only from the approved account, with the approved key"| REG
    REPO -->|"push and PR start"| CI
    CI -->|"result for the head SHA, read by the CLI"| CM
    CM -->|"Done needs a record"| BOARD
```

Each party holds a different power. The crewboard CLI enforces a part of it.
[Threats](../../guides/security.md#threats-that-crewboard-handles) says what it refuses, and
[Residual risks](../../guides/security.md#residual-risks) says what it does not stop. Which
command each role may run: [Who may do what](../../guides/owner.md#who-may-do-what).
