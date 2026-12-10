//! `init` (spec/cli#commands, spec/board#fields, spec/board#views): create or adopt the board of an
//! initiative.
//!
//! Idempotent. Every step first looks at what exists and creates only what is missing:
//! a project (or `--project <n>` to adopt one), repo links, fields and single-select
//! options (complete-list merge with read-back, never a removal), the four views (REST),
//! labels (HTTP 422 means "reuse"), the registry issue, and its pin (3-pin limit: report,
//! never unpin). It opens one pull request in the main repo with `AUTHORITY.md` and
//! `.crewboard.toml`. It never merges. A board config that exists (the local file, and
//! `.crewboard.toml` on the default branch) keeps every key that init does not set and its
//! comments (`config::merge_init_keys`).

use super::init_identity::Mode;
use super::{Global, new_owner_client};
use crate::backend::hosting::Hosting;
use crate::backend::identity::Identity;
use crate::backend::optional;
use crate::backend::record::{IssueState, IssueSummary, Record};
use crate::base::BackendError;
use crate::base::ids;
use crate::board::{Board, OwnerInfo, OwnerKind, owner_info};
use crate::config::{
    BoardConfig, INITIATIVE_FILE, merge_init_keys, split_repo, valid_initiative_name,
};
use crate::error::{CbError, CbResult};
use crate::github::Client;
use crate::github::board::{default_color, graphql_root};
use crate::github::projects;
use crate::github::setup::{self, FileWrite, Made};
use crate::rules::fields::Field;
use crate::rules::options::{is_noop, plan_options};
use serde_json::{Value, json};

pub struct InitArgs<'a> {
    pub initiative: &'a str,
    pub repos: &'a [String],
    pub project: Option<u64>,
    pub title: Option<&'a str>,
    pub owner_login: Option<&'a str>,
    /// GitHub login of the account all agents act as (machine account). It is written to
    /// `.crewboard.toml` as `crew_login` and added to the board with the Write role.
    pub crew_login: Option<&'a str>,
    /// The owner's consent to a board without an agent account (a one-person trial). It is
    /// written to `.crewboard.toml` as `insecure_one_account`.
    pub insecure_one_account: bool,
    pub no_pr: bool,
    /// Do not create the branch rule on the default branch of the main repo.
    pub no_branch_rule: bool,
    /// Add a minimal CI workflow to the init PR when the main repo has none.
    pub with_ci: bool,
}

/// The options of the Status field, in board order: required, and the ones a new field gets.
const STATUS_OPTIONS: &[&str] = &[
    "Backlog",
    "Ready",
    "In Progress",
    "Review",
    "Blocked",
    "Done",
    "Dropped",
];

/// The single-select fields of spec/board#fields: name, the options that must exist, and the
/// options a NEW field is created with. GitHub refuses a single-select field with no option, so
/// `Agent` (whose options are added at approval) is created with one placeholder,
/// `unassigned`; an existing `Agent` field is left alone.
// `ensure_fields` never removes an option: an option that an adopted board holds beyond the
// wanted ones stays.
pub const SELECT_FIELDS: &[(Field, &[&str], &[&str])] = &[
    (Field::Kind, &["Work", "Agent"], &["Work", "Agent"]),
    (Field::Status, STATUS_OPTIONS, STATUS_OPTIONS),
    (Field::Agent, &[], &["unassigned"]),
    (
        Field::Role,
        &["Coordinator", "Dev"],
        &["Coordinator", "Dev"],
    ),
    (
        Field::State,
        &[
            "requested",
            "approved",
            "active",
            "paused",
            "draining",
            "left",
        ],
        &[
            "requested",
            "approved",
            "active",
            "paused",
            "draining",
            "left",
        ],
    ),
];

/// The number fields of spec/board#fields. `Order` is the queue position of a Ready ticket within
/// the queue of its agent; `init` adds it to existing boards.
pub const NUMBER_FIELDS: &[Field] = &[Field::Order];

/// The text fields of spec/board#fields.
pub const TEXT_FIELDS: &[Field] = &[
    Field::Gate,
    Field::Evidence,
    Field::Heartbeat,
    Field::Host,
    Field::Runtime,
    Field::Key,
    Field::Doing,
    Field::Cursor,
    // facts and declared tags of an agent (spec/profiles); `init` adds it to existing boards
    Field::Capabilities,
];

/// The title field that GitHub gives every project.
const TITLE: &str = "Title";

/// Built-in option names that GitHub gives a new project (renamed, so their ids stay).
const STATUS_RENAMES: &[(&str, &str)] = &[("Todo", "Backlog")];

pub const LABELS: &[(&str, &str, &str)] = &[
    ("crew:registry", "5319e7", "Crew registry issue"),
    ("crew:work", "0e8a16", "Crew work ticket"),
    (
        crate::labels::NEEDS_OWNER,
        crate::labels::NEEDS_OWNER_COLOR,
        crate::labels::NEEDS_OWNER_DESC,
    ),
];

pub fn authority_md(initiative: &str, owner: &str) -> String {
    format!(
        "---\n\
# ENFORCED: crewboard reads these keys and refuses what they forbid\n\
initiative: {initiative}\n\
owner: {owner}\n\
coordinator_may_create_tickets: true\n\
coordinator_may_split_tickets: true\n\
coordinator_may_merge: false        # true only if the owner allows it\n\
dev_may_open_prs: true\n\
dev_branch_prefix: crew/\n\
protected: [main]\n\
# protected_paths: [tests/**, scripts/ci-*.sh]  # more paths that only the owner merges; adds to the built-in seven\n\
# ci_ignore: [deploy-preview]       # CI jobs that are red for reasons outside a ticket; not counted\n\
# ci_mode: local                    # the owner switches CI off: agents deliver with --local-run\n\
# checks:                           # with ci_mode local: commands that verify --run-check runs\n\
#   - tests: make test\n\
# check_env: [APP_TEST_DATA]        # more variables of the host that a check gets (names only)\n\
# check_timeout: 1h                 # the time limit of one check\n\
# check_passes: 3                   # each check must pass 3 times in a row (1 to 10); a pass then a fail is marked flaky\n\
# check_isolation: sandbox          # a check runs in a sandbox of the OS (Linux: Landlock, macOS: sandbox-exec); a host that cannot give it refuses\n\
# check_network: true               # with sandbox: the check may use the network (default: no)\n\
# check_read: [~/.cargo, /opt/sdk]  # with sandbox: more paths that a check may read (a toolchain, a cache)\n\
# daily_digest: true                # the headless tick posts one project status update per day\n\
# max_rounds: 3                     # after 3 failed verifies a ticket goes to the owner, not back to the dev\n\
# owner_wait_days: 3                # status and the daily digest name a question to the owner open this many days (default 3)\n\
# max_writes_per_wake: 40           # at most 40 board writes of a dev agent in one scheduled wake; then only `ask` on its own ticket\n\
# unattended_coordinator: verify    # off (default), verify or verify-and-merge: a headless config dir may verify, answer, unblock, assign and ask inside a budget; verify-and-merge also merges a prose Gate after a passing verify\n\
# unattended_budget: 10             # the verdicts per UTC day (1 to 50) of the unattended coordinator\n\
# former_repos:                     # after a repo transfer or rename: the old name and an exclusive cutoff\n\
#   - {{ name: old-owner/old-repo, until: 2026-11-01T12:00:00Z }}\n\
# rules:                            # information only, no permission: a rule against a repeated fault; retro shows its tag before and after\n\
#   - tag: formatter                # the review-fail tag that the rule answers\n\
#     since: 2026-11-20             # the UTC day the rule took effect\n\
#     review: 2026-12-20            # the day to look again\n\
#     evidence: \"tickets 41, 44 and 47\"\n\
#     retire_when: \"no formatter fail in 30 days\"\n\
#     rule: \"checks: fmt in every Gate\"\n\
# ADVICE: crewboard does not read these keys; the models read them as the owner's rules\n\
needs_owner: [release, credentials, delete, new-scope, new-repo]\n\
---\n\n\
# Authority of initiative {initiative}\n\n\
This file tells the agents what they may do. The owner ({owner}) edits it. Agents read it at\n\
each `crewboard start` and obey the front matter. Describe the scope of the initiative here in\n\
plain words: what the goal is, what is not in scope, which repos belong to it.\n\n\
A PR that changes this file, `.crewboard.toml`, `.github/workflows/**`, `.github/actions/**` or\n\
`.github/CODEOWNERS`, `CODEOWNERS` or `docs/CODEOWNERS` is merged by the owner only, whatever the keys say.\n"
    )
}

/// The first line of a board config file that `init` writes.
const INITIATIVE_HEADER: &str =
    "# crewboard initiative file (no secrets). Agents find the board through it.\n";

pub fn initiative_file(cfg: &BoardConfig) -> String {
    format!("{INITIATIVE_HEADER}{}", cfg.to_toml())
}

/// The board config text that `init` writes over `existing` (`None`: no file yet): the keys of
/// `init` from `cfg`, every other key and comment of the file kept (`merge_init_keys`). `what`
/// names the file in an error. Also returns the kept keys.
fn board_text(
    existing: Option<&str>,
    cfg: &BoardConfig,
    what: &str,
) -> CbResult<(String, Vec<String>)> {
    match existing {
        None => Ok((initiative_file(cfg), Vec::new())),
        Some(old) => merge_init_keys(old, cfg, INITIATIVE_HEADER).map_err(|e| {
            CbError::config(format!(
                "{what}: {e}. init keeps the keys of an existing board config, so it does not overwrite a file it cannot read: fix the file (or remove it), then run init again"
            ))
        }),
    }
}

/// An existing board config as a table. A file that is not valid TOML stops init before the
/// first write: init keeps the keys of a board config, so it does not overwrite what it cannot
/// read. `what` names the file.
fn existing_table(text: &str, what: &str) -> CbResult<toml::Table> {
    toml::from_str(text).map_err(|e| {
        CbError::config(format!(
            "{what}: not valid TOML: {}. init keeps the keys of an existing board config, so it does not overwrite a file it cannot read: fix the file (or remove it), then run init again. Nothing was written",
            e.to_string().trim_end()
        ))
    })
}

/// The local board config file of the initiative, if there is one. A file that cannot be read
/// is an error (init must not overwrite it).
fn local_board_file(cd: &crate::config::ConfigDir, initiative: &str) -> CbResult<Option<String>> {
    let p = cd.board_config_path(initiative);
    match std::fs::read_to_string(&p) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CbError::config(format!("{}: {e}", p.display()))),
    }
}

/// Content of a trust file on a ref, or `None` on 404. Returns `(text, sha)`. A file that is
/// there but has no text (a directory, a file over the size limit of the API, text that is not
/// UTF-8) is an error (`ctx::trust_text`). Only for a file whose text `init` trusts: the board
/// file of the default branch, read before the first write (its `owner_id` decides who may run
/// `init` again).
fn file_on(
    client: &Client,
    repo: &str,
    path: &str,
    git_ref: &str,
) -> CbResult<Option<(String, String)>> {
    let Some((text, sha)) = file_read(client, repo, path, git_ref)? else {
        return Ok(None);
    };
    Ok(Some((crate::ctx::trust_text(repo, path, text)?, sha)))
}

/// Content of a file that `init` only compares with the text it wants, or `None` on 404. A file
/// without text counts as a file with other text: `init` trusts nothing in it, leaves a file
/// that it must not overwrite as it is, and overwrites a file of its own branch.
fn file_to_compare(
    client: &Client,
    repo: &str,
    path: &str,
    git_ref: &str,
) -> CbResult<Option<(Option<String>, String)>> {
    Ok(file_read(client, repo, path, git_ref)?.map(|(text, sha)| (text.ok(), sha)))
}

/// One file on a ref, or `None` on 404: its text (or why there is none) and its blob SHA. The
/// path and the ref are encoded (a `/` stays): the default branch is a name from the server, and
/// a `#`, a `?` or a `&` in it must not change which file or which ref the request names.
fn file_read(
    client: &Client,
    repo: &str,
    path: &str,
    git_ref: &str,
) -> CbResult<Option<(Result<String, String>, String)>> {
    let (encoded, git_ref) = super::init_ci::encoded_on_ref(path, git_ref);
    let got = optional(client.repo_file(repo, &encoded, Some(&git_ref)))?;
    Ok(got.map(|f| (f.text, f.sha)))
}

#[derive(Default)]
pub struct Report(String);

impl Report {
    /// Print at once: if a later step fails, the steps that were done stay visible.
    pub fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        self.0.push_str(s.as_ref());
        self.0.push('\n');
    }
}

/// The arguments that need no GitHub read: a valid name and valid repos. `--crew-login` and
/// `--insecure-one-account` together are refused by the CLI parser (one identity mode).
fn check_args(a: &InitArgs<'_>) -> CbResult<()> {
    if !valid_initiative_name(a.initiative) {
        return Err(CbError::config(format!(
            "initiative '{}' must be 1-40 characters of a-z, 0-9, '-'",
            a.initiative
        )));
    }
    for r in a.repos {
        split_repo(r)?;
    }
    Ok(())
}

/// The token must be the owner's, and it must have the `project` scope. Returns the owner login
/// and the user id of the token, which `init` pins as `owner_id`. Nothing is written yet.
fn check_owner(
    client: &Client,
    a: &InitArgs<'_>,
    rep: &mut Report,
) -> CbResult<(String, Option<u64>)> {
    let viewer = client.me()?;
    // the owner that init writes into the board config: the token must be that account
    let owner_login = a.owner_login.map_or(viewer.clone(), str::to_string);
    super::judge_owner(
        &viewer,
        &owner_login,
        crate::agent_env::owner_source(),
        "may make this board",
    )?;
    // before any write: the board needs the `project` scope of the owner token
    check_owner_scope(client, &viewer)?;
    rep.line(format!("owner: {owner_login}"));
    Ok((owner_login, client.my_id()?))
}

/// An existing board config (`tables`: the file and where it is) that pins the user id of the
/// root owner (`owner_id`): only that account runs `init` again. A token of another user id, or
/// without one, is refused before the first write. When the pinned account has a new login, the
/// report says that `owner_login` changes to it. Returns the lines for the report.
fn check_pinned_owner(
    tables: &[(&str, &toml::Table)],
    viewer: &str,
    viewer_id: Option<u64>,
) -> CbResult<Vec<String>> {
    let mut lines = Vec::new();
    for (what, t) in tables {
        let Some(value) = t.get("owner_id") else {
            continue;
        };
        // a key that is there but no user id is refused, never skipped (fail closed)
        let pinned = value
            .as_integer()
            .and_then(|i| u64::try_from(i).ok())
            .filter(|&i| i > 0)
            .ok_or_else(|| {
                CbError::config(format!(
                    "{what}: owner_id must be a GitHub user id above 0 (it is {value}). Nothing was written"
                ))
            })?;
        match viewer_id {
            Some(id) if id == pinned => {
                if let Some(old) = t.get("owner_login").and_then(toml::Value::as_str)
                    && !crate::base::Login::of(old).is(viewer)
                {
                    lines.push(format!(
                        "owner: {what} names the root owner {old}; the pinned user id {pinned} is {viewer} now, so owner_login changes to {viewer} (the name for display; the id decides)"
                    ));
                }
            }
            None => {
                return Err(CbError::refused(
                    ids::OWNER_ID_UNREADABLE,
                    format!(
                        "{what} pins the user id {pinned} of the root owner (owner_id), and GitHub gave no user id for the token of {viewer}. Only the root owner runs init again. Nothing was written"
                    ),
                ));
            }
            Some(id) => {
                return Err(CbError::refused(
                    ids::OWNER_ID_MISMATCH,
                    format!(
                        "{what} pins the user id {pinned} of the root owner (owner_id); this token is {viewer} with the user id {id}. Only the root owner runs init again. Nothing was written"
                    ),
                ));
            }
        }
    }
    Ok(lines)
}

/// The lines of the identity mode of the run (after an init rerun kept the mode, the kept one).
fn mode_lines(a: &InitArgs<'_>, rep: &mut Report) {
    if a.insecure_one_account {
        rep.line("WARNING: one-account board: the agents use the owner's token and nothing separates owner from agent. Use it for a one-person trial only; for a crew run init without --insecure-one-account.");
    } else if a.crew_login.is_none() {
        rep.line("identity: own accounts: each agent joins with its own GitHub account, never yours. Invite each contributor account as a collaborator with the Write role on the repos and on the Project; `approve` shows the account of each join. (A shared agent account: init --crew-login <account>.)");
    }
}

/// The node ids of the repos, and the default branch of the first (main) repo.
fn read_repos(
    client: &Client,
    repos: &[String],
    rep: &mut Report,
) -> CbResult<(Vec<String>, String)> {
    let mut repo_ids = Vec::new();
    let mut default_branch = String::from("main");
    for (i, r) in repos.iter().enumerate() {
        split_repo(r)?;
        let info = setup::repo(client, r)?;
        let id = info
            .node_id
            .as_deref()
            .ok_or_else(|| BackendError::Shape(format!("repo {r} has no node_id")))?;
        repo_ids.push(id.to_string());
        if let Some(w) = spelling_warning(r, info.full_name.as_deref()) {
            rep.line(w);
        }
        if i == 0 {
            default_branch = info.default_branch.as_deref().unwrap_or("main").to_string();
        }
        if info.private == Some(false) {
            rep.line(format!(
                "WARNING: {r} is PUBLIC. Messages, tickets and agent items would be world-readable (docs/design/spec/messages.md#untrusted-input)."
            ));
        }
    }
    Ok((repo_ids, default_branch))
}

/// A warning when GitHub spells a repo of the config in another case (`full_name` of the repo
/// read that `init` makes anyway). Both spellings name one repo; a reader checks a signature in
/// its own spelling, in lower case and in the spelling of GitHub (spec/messages#repo-names), so a
/// third spelling on another host would fail there.
fn spelling_warning(config: &str, github: Option<&str>) -> Option<String> {
    let g = github?;
    (g != config && crate::base::same_repo(g, config)).then(|| {
        format!(
            "WARNING: GitHub spells the repo {g}, the config says {config}. Write {g} in the config of every host (docs/design/spec/messages.md#repo-names)."
        )
    })
}

/// Adopts the project `--project <n>` or finds or creates one.
fn adopt_or_create_project(
    client: &Client,
    a: &InitArgs<'_>,
    project_owner: &str,
    owner: &OwnerInfo,
    rep: &mut Report,
) -> CbResult<Board> {
    let board = match a.project {
        Some(n) => {
            let b = Board::load(client, project_owner, n)?;
            rep.line(format!("project {n} adopted: {} ({})", b.title, b.url));
            b
        }
        None => ensure_project(
            client,
            project_owner,
            owner,
            a.title.unwrap_or(a.initiative),
            rep,
        )?,
    };
    if board.public {
        rep.line("WARNING: the project is PUBLIC. init never changes visibility; set it private in the project settings.");
    }
    Ok(board)
}

fn link_repos(
    client: &Client,
    board: &Board,
    repos: &[String],
    repo_ids: &[String],
    rep: &mut Report,
) -> CbResult<()> {
    let linked_names = projects::linked_repo_names(client, &board.project_id)?;
    for (r, id) in repos.iter().zip(repo_ids) {
        if linked_names.contains(&crate::base::repo_key(r)) {
            rep.line(format!("repo {r}: linked already"));
        } else {
            projects::link_repo(client, &board.project_id, id)?;
            rep.line(format!("repo {r}: linked"));
        }
    }
    Ok(())
}

fn ensure_labels(client: &Client, repos: &[String], rep: &mut Report) -> CbResult<()> {
    for r in repos {
        for (name, color, desc) in LABELS {
            split_repo(r)?;
            match setup::make_label(client, r, name, color, desc)? {
                Made::Created => rep.line(format!("label {name} in {r}: created")),
                Made::Existed => rep.line(format!("label {name} in {r}: exists (reused)")),
            }
        }
    }
    Ok(())
}

/// The label of a registry issue.
pub(super) const REGISTRY_LABEL: &str = "crew:registry";

/// The body of a registry issue that crewboard makes (`init`, `registry-move`).
const REGISTRY_BODY: &str = "Join requests, approvals, role changes and departures of this initiative are comments here (crewboard docs/design/spec/board.md#registry-issue). Agents post signed join requests; only the owner approves, with `/crew approve <name> [role=dev|coordinator]`.";

/// The title of every registry issue of `initiative`.
pub(super) fn registry_title(initiative: &str) -> String {
    format!("Crew registry - {initiative}")
}

/// Make a registry issue with the title `title` in the main repo: for `init` the first one, for
/// `registry-move` the next one of the chain. Returns its number and its node id.
pub(super) fn new_registry_issue(
    client: &Client,
    main: &str,
    title: &str,
) -> Result<(u64, String), BackendError> {
    setup::new_issue(client, main, title, REGISTRY_BODY, &[REGISTRY_LABEL])
}

/// The first line of the body of a registry issue that moved to the issue `next`.
fn moved_line(next: u64) -> String {
    format!("Moved: the registry goes on in #{next}. Comments here no longer count.")
}

/// After a move of the registry (`registry-move`): the old issue `old` says in the first line
/// of its body that it moved (the title stays: `init` finds the first issue by it), and the pin
/// moves from `old` to `new`. Best effort: each step that fails is a report line, never an
/// error, because the move is done.
pub(super) fn mark_moved(
    client: &Client,
    main: &str,
    old: u64,
    new: u64,
    new_node: &str,
    rep: &mut Report,
) {
    let old_issue = setup::issue(client, main, old);
    let line = moved_line(new);
    match &old_issue {
        Ok(i) if i.body.starts_with(&line) => rep.line(format!("old registry body: ok (#{old})")),
        Ok(i) => match client.set_issue_body(main, old, &format!("{line}\n\n{}", i.body)) {
            Ok(()) => rep.line(format!("old registry body: says that #{old} moved to #{new}")),
            Err(e) => rep.line(format!(
                "old registry body: NOT changed ({e}). Write this line at the top of the body of #{old} yourself: {line}"
            )),
        },
        Err(e) => rep.line(format!(
            "old registry body: NOT changed ({e}). Write this line at the top of the body of #{old} yourself: {line}"
        )),
    }
    let unpinned = split_repo(main)
        .map_err(|e| e.to_string())
        .and_then(|(o, n)| setup::pinned_issues(client, o, n).map_err(|e| e.to_string()))
        .and_then(|pins| match (&old_issue, pins.contains(&old)) {
            (_, false) => Ok(false),
            (Ok(i), true) => setup::unpin_issue(client, &i.node_id)
                .map(|()| true)
                .map_err(|e| e.to_string()),
            (Err(e), true) => Err(e.to_string()),
        });
    match unpinned {
        Ok(true) => rep.line(format!("registry pin: #{old} unpinned")),
        Ok(false) => {}
        Err(e) => rep.line(format!(
            "registry pin: #{old} NOT unpinned ({e}). Unpin it yourself"
        )),
    }
    if let Err(e) = ensure_pin(client, main, new, new_node, rep) {
        rep.line(format!("registry pin: NOT pinned ({e})"));
    }
}

/// After a move from `old` to `new`: the body line of the old issue and the pin, for a run of
/// `registry-move` that finds the move done ([`mark_moved`] is idempotent).
pub(super) fn finish_move(client: &Client, main: &str, old: u64, new: u64, rep: &mut Report) {
    match setup::issue(client, main, new) {
        Ok(i) => mark_moved(client, main, old, new, &i.node_id, rep),
        Err(e) => rep.line(format!(
            "old registry body and pin: NOT checked (#{new} could not be read: {e})"
        )),
    }
}

/// The first registry issue of this initiative, open or closed, if there is one.
///
/// First the number from an earlier run, read directly: a label listing can lag behind a
/// just-created issue, and a lagging listing must not make a second registry issue. Else the
/// labelled open issues with exactly this title.
fn find_registry_issue(
    client: &Client,
    cd: &crate::config::ConfigDir,
    a: &InitArgs<'_>,
    main: &str,
    title: &str,
) -> CbResult<Option<IssueSummary>> {
    let remembered = std::fs::read_to_string(cd.board_config_path(a.initiative))
        .ok()
        .and_then(|t| BoardConfig::parse(&t).ok())
        .filter(|c| c.initiative == a.initiative && c.is_main_repo(main))
        .map(|c| c.registry_issue);
    if let Some(n) = remembered
        && let Ok(i) = setup::issue(client, main, n)
        && i.title == title
    {
        return Ok(Some(i));
    }
    // the first registry issue has the lowest number: a later issue of the chain
    // (spec/board#registry-chain) has the same label and title. A closed first issue is still
    // the first one: an open later issue as `registry_issue` would be read from its first
    // comment on, without its back pointer
    Ok(client
        .issues_labelled(main, REGISTRY_LABEL, IssueState::All)?
        .into_iter()
        .filter(|i| i.title == title)
        .min_by_key(|i| i.number))
}

/// Finds or creates the registry issue. Returns its number, its node id and whether it is locked.
fn ensure_registry_issue(
    client: &Client,
    cd: &crate::config::ConfigDir,
    a: &InitArgs<'_>,
    main: &str,
    rep: &mut Report,
) -> CbResult<(u64, String, bool, bool)> {
    let title = registry_title(a.initiative);
    let (number, node, locked, existed) = match find_registry_issue(client, cd, a, main, &title)? {
        Some(i) => {
            rep.line(if i.open {
                format!("registry issue #{}: exists", i.number)
            } else {
                format!(
                    "registry issue #{}: exists, and it is CLOSED. It stays the registry issue (the first issue with the label and the title, in any state): reopen it",
                    i.number
                )
            });
            (i.number, i.node_id, i.locked, true)
        }
        None => {
            split_repo(main)?;
            let (n, node) = new_registry_issue(client, main, &title)?;
            rep.line(format!("registry issue #{n}: created"));
            (n, node, false, false)
        }
    };
    if number == 0 || node.is_empty() {
        return Err(BackendError::Shape("registry issue has no number or node id".into()).into());
    }
    Ok((number, node, locked, existed))
}

/// Locks the conversation of the registry issue: only collaborators of the repo can comment
/// then. Any GitHub account could post a join otherwise, and the owner would see requests of
/// strangers (spec/security-details#trust-roots). The agents' accounts need the Write role
/// anyway. A failure is reported, never fatal: the owner can lock it by hand.
pub(super) fn ensure_lock(
    client: &Client,
    main: &str,
    reg_number: u64,
    locked: bool,
    rep: &mut Report,
) {
    if locked {
        rep.line("registry lock: ok");
        return;
    }
    if let Err(e) = split_repo(main) {
        rep.line(format!("registry lock: NOT locked ({e})"));
        return;
    }
    match setup::lock_issue(client, main, reg_number) {
        Ok(_) => rep.line("registry lock: locked (only collaborators can comment)"),
        Err(e) => rep.line(format!(
            "registry lock: NOT locked ({e}). Lock the conversation of #{reg_number} yourself (Lock conversation, on the issue page), so that only collaborators can post joins."
        )),
    }
}

/// Pins the registry issue. GitHub allows 3 pins: with 3 already, report and never unpin.
pub(super) fn ensure_pin(
    client: &Client,
    main: &str,
    reg_number: u64,
    reg_node: &str,
    rep: &mut Report,
) -> CbResult<()> {
    let (o, n) = split_repo(main)?;
    let pins = setup::pinned_issues(client, o, n)?;
    if pins.contains(&reg_number) {
        rep.line("registry pin: ok");
    } else if pins.len() >= 3 {
        rep.line(format!(
            "registry pin: NOT pinned. {main} already has 3 pinned issues ({}), the GitHub limit. Nothing was unpinned. Unpin one yourself, then pin #{reg_number}.",
            pins.iter().map(|p| format!("#{p}")).collect::<Vec<_>>().join(", ")
        ));
    } else {
        setup::pin_issue(client, reg_node)?;
        rep.line("registry pin: pinned");
    }
    Ok(())
}

/// Writes the board config file of the initiative into the config directory. An existing file
/// keeps every key that init does not set (`heartbeat_interval`, `required_tools`, ...) and its
/// comments.
fn write_board_config(
    cd: &crate::config::ConfigDir,
    cfg: &BoardConfig,
    rep: &mut Report,
) -> CbResult<()> {
    cfg.validate()?;
    let path = cd.board_config_path(&cfg.initiative);
    let old = local_board_file(cd, &cfg.initiative)?;
    let (text, kept) = board_text(old.as_deref(), cfg, &path.display().to_string())?;
    std::fs::create_dir_all(&cd.0)
        .map_err(|e| CbError::config(format!("{}: {e}", cd.0.display())))?;
    std::fs::write(&path, text).map_err(|e| CbError::config(format!("write board config: {e}")))?;
    rep.line(format!("board config written: {}", path.display()));
    if !kept.is_empty() {
        rep.line(format!(
            "board config: kept the keys that init does not set: {}",
            kept.join(", ")
        ));
    }
    Ok(())
}

pub fn run(g: &Global, a: InitArgs<'_>) -> CbResult<String> {
    check_args(&a)?;
    // An existing local board config that cannot be read stops init before the first write.
    let cd = g.dir()?;
    let local_path = cd.board_config_path(a.initiative).display().to_string();
    let local = local_board_file(&cd, a.initiative)?
        .map(|t| existing_table(&t, &local_path))
        .transpose()?;
    let client = new_owner_client()?;
    let mut rep = Report::default();
    let (owner_login, owner_id) = check_owner(&client, &a, &mut rep)?;
    let (repo_ids, default_branch) = read_repos(&client, a.repos, &mut rep)?;
    let main = a.repos[0].clone();
    // The initiative file on the default branch: read once, and judged before the first write
    // (`open_pr` uses the same read).
    let repo_file = file_on(&client, &main, INITIATIVE_FILE, &default_branch)?;
    let repo_what = format!("{INITIATIVE_FILE} on {default_branch} of {main}");
    let repo_table = repo_file
        .as_ref()
        .map(|(t, _)| existing_table(t, &repo_what))
        .transpose()?;
    // A board config that pins the root owner: only that account runs init again.
    let pinned: Vec<(&str, &toml::Table)> = [
        (local_path.as_str(), local.as_ref()),
        (repo_what.as_str(), repo_table.as_ref()),
    ]
    .into_iter()
    .filter_map(|(w, t)| t.map(|t| (w, t)))
    .collect();
    for l in check_pinned_owner(&pinned, &owner_login, owner_id)? {
        rep.line(l);
    }
    if owner_id.is_none() {
        rep.line("owner id: GitHub names no user id for this token; the board knows the root owner by its login");
    }
    // An init rerun keeps the identity mode of the board config; a flag of another mode is
    // refused here, before any write.
    let existing: Vec<(String, Mode)> = [(local_path, local), (repo_what, repo_table)]
        .into_iter()
        .filter_map(|(f, t)| t.map(|t| (f, Mode::of(&t))))
        .collect();
    let ident = super::init_identity::resolve(a.crew_login, a.insecure_one_account, &existing)?;
    if let Some(l) = &ident.kept {
        rep.line(l);
    }
    let a = InitArgs {
        crew_login: ident.crew_login.as_deref(),
        insecure_one_account: ident.one_account,
        ..a
    };
    mode_lines(&a, &mut rep);
    // `--with-ci` reads the repo and checks the token now, still before the first write
    let ci = if a.with_ci {
        let plan = super::init_ci::plan(&client, &main, &default_branch)?;
        for l in &plan.lines {
            rep.line(l);
        }
        plan.text
    } else {
        None
    };
    let project_owner = split_repo(&main)?.0.to_string();
    let owner = owner_info(&client, &project_owner)?;
    let crew = match a.crew_login {
        Some(c) => Some(check_crew_login(
            &client,
            c,
            &owner_login,
            a.repos,
            &mut rep,
        )?),
        None => None,
    };

    let mut board = adopt_or_create_project(&client, &a, &project_owner, &owner, &mut rep)?;
    link_repos(&client, &board, a.repos, &repo_ids, &mut rep)?;
    ensure_fields(&client, &mut board, &mut rep)?;
    if let Some((_, node)) = &crew {
        add_collaborator(&client, &board, node, a.crew_login.unwrap_or(""), &mut rep)?;
    }
    create_views(&client, &board, &mut rep)?;
    // Delete the four built-in project workflows that write Status behind crewboard
    // (spec/board#built-in-project-workflows). A failure stops init here, as every step does:
    // what came before stays, and a second run continues.
    let workflows = delete_status_writers(&client, &board, &mut rep)?;
    ensure_labels(&client, a.repos, &mut rep)?;
    // An existing registry issue: a rerun on a board that may have approved agents already.
    let (reg_number, reg_node, locked, rerun) =
        ensure_registry_issue(&client, &cd, &a, &main, &mut rep)?;
    ensure_pin(&client, &main, reg_number, &reg_node, &mut rep)?;
    ensure_lock(&client, &main, reg_number, locked, &mut rep);

    let cfg = BoardConfig {
        initiative: a.initiative.to_string(),
        project_owner,
        project_number: board.number,
        repos: a.repos.to_vec(),
        owner_login,
        owner_id,
        registry_issue: reg_number,
        authority: "AUTHORITY.md".into(),
        crew_login: a.crew_login.map(str::to_string),
        insecure_one_account: a.insecure_one_account,
        heartbeat_interval: None,
        required_tools: Vec::new(),
        smoke_cmd: None,
        detect_tools: Vec::new(),
        min_version: None,
        stale: None,
        late: None,
        former_repos: Vec::new(),
        maintainer_list: Default::default(),
        registry_chain: Default::default(),
    };
    write_board_config(&cd, &cfg, &mut rep)?;

    // CI must run for crew branches (spec/ci#ci-must-run-for-crew-branches): a warning, never
    // a failure
    let ci_warn = crate::services::ci_triggers::check_repos(
        &client,
        &cfg.repos,
        &crate::authority::Authority::default().branch_prefix(),
    );
    for l in ci_warn.lines() {
        rep.line(l);
    }

    // the one PR
    let pr = if a.no_pr {
        rep.line("PR: skipped (--no-pr)");
        None
    } else {
        open_pr(
            &client,
            &cfg,
            &default_branch,
            ci.as_deref(),
            repo_file,
            &mut rep,
        )?
    };
    if a.no_branch_rule {
        rep.line("branch rule: skipped (--no-branch-rule)");
    } else {
        rep.line(super::init_rule::ensure(&client, &main, &default_branch));
    }
    rep.line(format!("board: {}", board.url));
    let list = owner_checklist(&Checklist {
        board_url: &board.url,
        org: board.owner_kind == OwnerKind::Org,
        workflows,
        crew_login: a.crew_login,
        pr: pr.as_deref(),
        main_repo: &main,
        rerun,
    });
    for l in list.lines() {
        rep.line(l);
    }
    rep.line(next_step(
        a.initiative,
        &main,
        pr.is_some(),
        a.insecure_one_account,
        rerun,
    ));
    Ok(String::new())
}

/// The owner token must have the `project` scope: without it every board call fails half way
/// through. A classic or `gh` token shows its scopes (the header `x-oauth-scopes` of the first
/// answer); a fine-grained token shows none, and the first board call judges it. The error
/// names the exact `gh` line, and nothing was written.
fn check_owner_scope(client: &Client, owner: &str) -> CbResult<()> {
    let Some(scopes) = client.token_scopes() else {
        return Ok(());
    };
    if scopes.split(',').any(|s| s.trim() == "project") {
        return Ok(());
    }
    let has = if scopes.trim().is_empty() {
        "none"
    } else {
        scopes.as_str()
    };
    Err(CbError::config(format!(
        "the token of {owner} has no `project` scope (it has: {has}); nothing was written. Run: gh auth refresh -h github.com -s project, then run init again. For a token in GH_TOKEN or GITHUB_TOKEN: make a token with the scopes repo and project"
    )))
}

/// The step of `init` that deletes the built-in workflows that write
/// `Status`: one line `deleted project workflow: <name>` per workflow, and one summary line. A
/// workflow that is not there is already gone. A failure (a token without the permission, a
/// network error) is an error that names the manual fallback; the earlier lines are in `rep`.
/// Returns how many other writers of `Status` the board still has on (ones that the owner
/// added by hand): one warning line each.
pub fn delete_status_writers(client: &Client, board: &Board, rep: &mut Report) -> CbResult<usize> {
    let mut deleted = 0;
    let result = crate::builtin_workflows::delete_status_writers(client, board, |name| {
        deleted += 1;
        rep.line(format!("deleted project workflow: {name}"));
    });
    let remaining = match result {
        Ok(r) => r,
        Err(e) => {
            return Err(CbError::config(crate::builtin_workflows::manual_fallback(
                &board.url,
                &e.to_string(),
            )));
        }
    };
    rep.line(workflows_summary(deleted));
    let warn = crate::builtin_workflows::warnings(&remaining, &board.url);
    for l in warn.lines() {
        rep.line(l);
    }
    Ok(warn.lines().count())
}

/// The summary line of the delete step.
pub fn workflows_summary(deleted: usize) -> String {
    if deleted == 0 {
        "built-in project workflows: none of the four that write Status is there (already gone)"
            .into()
    } else {
        format!(
            "built-in project workflows: {deleted} deleted (the four that write Status; one way, the API cannot create them again)"
        )
    }
}

/// The facts of `init` for the owner checklist. No read: all of them are known already.
pub struct Checklist<'a> {
    pub board_url: &'a str,
    /// An organisation board (fine-grained token) or a user board (classic token).
    pub org: bool,
    /// Other workflows that write Status or add items and are on: the owner switches them off.
    pub workflows: usize,
    pub crew_login: Option<&'a str>,
    /// The URL of the init PR; `None`: no PR (not needed, or `--no-pr`).
    pub pr: Option<&'a str>,
    pub main_repo: &'a str,
    /// A rerun on an existing registry: approved agents have their token already.
    pub rerun: bool,
}

/// The last lines of `init`: the steps that only the owner can do in the web UI, each with
/// its direct URL. Pure.
pub fn owner_checklist(c: &Checklist<'_>) -> String {
    let mut s = String::from("owner checklist (web UI, the API cannot do these):\n");
    let mut n = 0;
    let mut step = |s: &mut String, text: String| {
        n += 1;
        s.push_str(&format!("  {n}. {text}\n"));
    };
    if c.workflows > 0 {
        step(
            &mut s,
            format!(
                "Workflows: open {}/workflows and switch off the {} built-in workflow(s) of the WARNING lines above.",
                c.board_url, c.workflows
            ),
        );
    }
    if let Some(crew) = c.crew_login {
        // a rerun: the approved agents have their token; only a new agent host needs one
        let only_new = if c.rerun {
            " (only for a new agent host)"
        } else {
            ""
        };
        step(
            &mut s,
            if c.org {
                format!(
                    "Agent token{only_new}: as {crew}, open https://github.com/settings/personal-access-tokens/new (fine-grained; resource owner {}; only the initiative repos; permissions as in README.md, action 15).",
                    c.main_repo.split('/').next().unwrap_or("")
                )
            } else {
                format!(
                    "Agent token{only_new}: as {crew}, open https://github.com/settings/tokens/new (classic; scopes repo and project, nothing else)."
                )
            },
        );
    }
    if let Some(pr) = c.pr {
        step(
            &mut s,
            format!(
                "Review {pr} (AUTHORITY.md and .crewboard.toml) and merge it. {}",
                if c.rerun {
                    "The approved agents take the change at their next `start`."
                } else {
                    "Agents can join only after the merge."
                }
            ),
        );
    }
    if n == 0 { String::new() } else { s }
}

/// The last line of `init`: the next owner command. Pure.
/// In trial mode (`trial`: one account) there is no agent token to store: the agents use the
/// owner's token, so the join starts from the env file that holds it.
pub fn next_step(initiative: &str, repo: &str, pr: bool, trial: bool, rerun: bool) -> String {
    // A rerun on an existing registry: the approved agents do not join again. Each takes a
    // changed board file at its next `start`; only a new agent joins.
    let merge = if rerun {
        if pr {
            "After the merge of the init PR, the approved agents keep working and take the change at their next `start` (no new join). A new agent "
        } else {
            "The approved agents keep working (no new join). A new agent "
        }
    } else if pr {
        "After the merge of the init PR, the agents "
    } else {
        "The agents "
    };
    let join = if trial {
        format!(
            "Trial mode, one account: there is no agent token, so skip `agent token`. On the agent host run `crewboard agent add {repo} --initiative {initiative} --env-file <the env file with your token> --wait-approval`"
        )
    } else {
        format!(
            "On each agent host run `crewboard agent token --initiative {initiative}` once, then `crewboard agent add {repo} --initiative {initiative} --wait-approval`"
        )
    };
    format!(
        "next step: {merge}{}. {join}; it prints the approve command for you. As the owner run: crewboard approve <agent> [<agent>...] --initiative {initiative} (add --role coordinator for the coordinator)",
        if rerun { "joins" } else { "join" }
    )
}

/// Find the project of that title under the owner (organisation or user) or create it.
pub fn ensure_project(
    client: &Client,
    project_owner: &str,
    owner: &OwnerInfo,
    title: &str,
    rep: &mut Report,
) -> CbResult<Board> {
    let root = graphql_root(&owner.kind);
    let existing = projects::find_project_number(client, root, project_owner, title)?;
    match existing {
        Some(n) => {
            let b = Board::load(client, project_owner, n)?;
            rep.line(format!(
                "project {n} reused by title: {} ({})",
                b.title, b.url
            ));
            Ok(b)
        }
        None => {
            let n = projects::create_project(client, &owner.node_id, title)?;
            let b = Board::load(client, project_owner, n)?;
            rep.line(format!("project {n} created: {} ({})", b.title, b.url));
            Ok(b)
        }
    }
}

/// The agent account must exist, be a user and differ from the owner. Returns its
/// `(numeric id, node id)`. A missing write access to a repo is a warning, not a failure
/// (the owner may add it after `init`).
fn check_crew_login(
    client: &Client,
    crew: &str,
    owner_login: &str,
    repos: &[String],
    rep: &mut Report,
) -> CbResult<(u64, String)> {
    if crate::base::Login::of(crew).is(owner_login) {
        return Err(CbError::refused(
            ids::CREW_LOGIN_IS_OWNER,
            format!("--crew-login {crew} is the owner: agents may not act as the owner"),
        ));
    }
    let u = setup::account(client, crew)?
        .ok_or_else(|| CbError::config(format!("--crew-login {crew}: no such GitHub user")))?;
    if u.kind.as_deref() != Some("User") {
        return Err(CbError::config(format!(
            "--crew-login {crew} is not a user account"
        )));
    }
    let id =
        u.id.ok_or_else(|| BackendError::Shape("crew user has no numeric id".into()))?;
    let node = u
        .node_id
        .ok_or_else(|| BackendError::Shape("crew user has no node_id".into()))?;
    rep.line(format!("agent account: {crew}"));
    for repo in repos {
        split_repo(repo)?;
        match setup::permission(client, repo, crew) {
            Ok(perm) => {
                if matches!(perm.as_str(), "write" | "admin" | "maintain") {
                    rep.line(format!("agent account on {repo}: {perm}"));
                } else {
                    rep.line(format!(
                        "WARNING: {crew} has permission '{perm}' on {repo}; agents need write access there."
                    ));
                }
            }
            Err(BackendError::Http { status: 403 | 404, .. }) => rep.line(format!(
                "WARNING: could not read the permission of {crew} on {repo}; make sure it is a write collaborator."
            )),
            Err(e) => return Err(e.into()),
        }
    }
    Ok((id, node))
}

/// Give the agent account the Write role on the project (user-owned boards have no team
/// access, so this is the way in). `updateProjectV2Collaborators` sets the role; calling it
/// again is harmless.
pub fn add_collaborator(
    client: &Client,
    board: &Board,
    user_node_id: &str,
    login: &str,
    rep: &mut Report,
) -> CbResult<()> {
    projects::grant_writer(client, &board.project_id, user_node_id)?;
    rep.line(format!(
        "board access: {login} has role WRITER on project {}",
        board.number
    ));
    Ok(())
}

/// Create the single-select and text fields of spec/board#fields that are missing and merge the
/// options of the present ones. Idempotent.
pub fn ensure_fields(client: &Client, board: &mut Board, rep: &mut Report) -> CbResult<()> {
    let items_total = projects::items_total(client, &board.project_id)?;
    for &(name, wanted, seed) in SELECT_FIELDS {
        match board.has_field(name) {
            None => {
                let opts: Vec<Value> = seed
                    .iter()
                    .map(|o| json!({"name": o, "color": default_color(o), "description": ""}))
                    .collect();
                projects::create_select_field(client, &board.project_id, name.name(), &opts)?;
                rep.line(format!("field {name}: created ({} options)", seed.len()));
            }
            Some(f) => {
                if f.data_type != "SINGLE_SELECT" {
                    return Err(CbError::refused(
                        ids::FIELD_TYPE_MISMATCH,
                        format!(
                            "field {name} exists as {}, it must be a single select",
                            f.data_type
                        ),
                    ));
                }
                // Rename built-in names only on a project without items.
                let renames: &[(&str, &str)] = if name == Field::Status && items_total == 0 {
                    STATUS_RENAMES
                } else {
                    &[]
                };
                let cur = f.entries();
                let desired = plan_options(&cur, wanted, renames)?;
                if is_noop(&cur, &desired) {
                    rep.line(format!("field {name}: ok"));
                } else {
                    board.write_options_renaming(client, name, &desired, renames)?;
                    rep.line(format!(
                        "field {name}: options merged (every earlier option id kept and read back)"
                    ));
                }
            }
        }
    }
    for &name in TEXT_FIELDS {
        match board.has_field(name) {
            None => {
                projects::create_text_field(client, &board.project_id, name.name())?;
                rep.line(format!("field {name}: created"));
            }
            Some(f) if f.data_type != "TEXT" => {
                return Err(CbError::refused(
                    ids::FIELD_TYPE_MISMATCH,
                    format!("field {name} exists as {}, it must be text", f.data_type),
                ));
            }
            Some(_) => rep.line(format!("field {name}: ok")),
        }
    }
    for &name in NUMBER_FIELDS {
        match board.has_field(name) {
            None => {
                projects::create_number_field(client, &board.project_id, name.name())?;
                rep.line(format!("field {name}: created"));
            }
            Some(f) if f.data_type != "NUMBER" => {
                return Err(CbError::refused(
                    ids::FIELD_TYPE_MISMATCH,
                    format!(
                        "field {name} exists as {}, it must be a number",
                        f.data_type
                    ),
                ));
            }
            Some(_) => rep.line(format!("field {name}: ok")),
        }
    }
    board.reload(client)?;
    Ok(())
}

/// The four views of a board (spec/board#views); one that exists is left alone.
pub fn create_views(client: &Client, board: &Board, rep: &mut Report) -> CbResult<()> {
    ensure_views(client, board, rep, None)
}

/// The names of the views of the board.
pub fn view_names(client: &Client, board: &Board) -> CbResult<Vec<String>> {
    Ok(projects::view_names(client, &board.project_id)?)
}

/// Create the missing views; with `only`, just the view of that name.
pub fn ensure_views(
    client: &Client,
    board: &Board,
    rep: &mut Report,
    only: Option<&str>,
) -> CbResult<()> {
    let names = view_names(client, board)?;
    let fields = setup::project_fields(client, &board.owner_kind, &board.owner, board.number)?;
    let id_of = |n: &str| -> Option<u64> {
        fields
            .iter()
            .find(|f| f.get("name").and_then(Value::as_str) == Some(n))
            .and_then(|f| f.get("id").and_then(Value::as_u64))
    };
    let missing_field = |f: Field| BackendError::Shape(format!("REST fields list has no '{f}'"));
    let status = id_of(Field::Status.name()).ok_or_else(|| missing_field(Field::Status))?;
    let agent = id_of(Field::Agent.name()).ok_or_else(|| missing_field(Field::Agent))?;
    // `Title` is a field of GitHub itself, not a crew field
    let columns = |fields: &[Field]| -> Vec<u64> {
        std::iter::once(id_of(TITLE))
            .chain(fields.iter().map(|f| id_of(f.name())))
            .flatten()
            .collect()
    };
    // the columns of the ticket views: the title, the status, the agent and the queue order
    let ticket_cols = columns(&[Field::Status, Field::Agent, Field::Order]);
    let crew_cols = columns(&[
        Field::Role,
        Field::State,
        Field::Heartbeat,
        Field::Host,
        Field::Runtime,
        Field::Capabilities,
        Field::Doing,
    ]);
    // the ticket views sort by `Order`, ascending: the queue position (spec/board#views)
    let by_order = match id_of(Field::Order.name()) {
        Some(order) => json!([[order, "asc"]]),
        None => json!([]),
    };
    let views = [
        (
            "Board",
            json!({"layout":"board","filter":"Kind:Work","vertical_group_by":[status],"visible_fields":ticket_cols,"sort_by":by_order}),
        ),
        (
            "By Agent",
            json!({"layout":"board","filter":"Kind:Work -Status:Done,Dropped","vertical_group_by":[agent],"visible_fields":ticket_cols,"sort_by":by_order}),
        ),
        (
            "Crew",
            json!({"layout":"table","filter":"Kind:Agent","visible_fields":crew_cols}),
        ),
        (
            "Needs Owner",
            json!({"layout":"table","filter":"label:needs-owner -Status:Done,Dropped","visible_fields":ticket_cols,"sort_by":by_order}),
        ),
    ];
    for (name, spec) in views {
        if only.is_some_and(|o| o != name) {
            continue;
        }
        if names.iter().any(|n| n == name) {
            rep.line(format!("view {name}: exists"));
            if name == "Crew" {
                rep.line("view Crew: an existing view keeps its columns (the REST API cannot change them). To show Capabilities, add the column once in the web UI, or delete the view and run init again.");
            } else if name == "By Agent" || name == "Needs Owner" {
                rep.line(format!("view {name}: an existing view keeps its filter. A view made before the status Dropped hides only Done: to hide Dropped tickets too, set its filter once in the web UI to `-Status:Done,Dropped`."));
            } else if name == "Board" {
                rep.line("views: an existing view keeps its columns (the REST API cannot change them). The label of a ticket shows its agent, so a missing Agent or Order column is optional; to show them, or to sort by Order, delete the view and run init again.");
            }
            continue;
        }
        let mut body = spec.clone();
        body["name"] = json!(name);
        let create = |body: &Value| {
            setup::create_project_view(client, &board.owner_kind, &board.owner, board.number, body)
        };
        match create(&body) {
            Ok(_) => rep.line(format!("view {name}: created")),
            Err(BackendError::Http { status: 422, .. }) if body.get("visible_fields").is_some() => {
                // Some projects refuse a column list or a sort; the view is still useful without.
                body.as_object_mut().map(|o| {
                    o.remove("visible_fields");
                    o.remove("sort_by")
                });
                create(&body)?;
                rep.line(format!(
                    "view {name}: created (without a column list and sort; the label of a ticket shows its agent, so the Agent and Order columns are optional)"
                ));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Open (or update) the init PR. Returns its URL; `None` when no PR is needed.
fn open_pr(
    client: &Client,
    cfg: &BoardConfig,
    default_branch: &str,
    ci: Option<&str>,
    repo_file: Option<(String, String)>,
    rep: &mut Report,
) -> CbResult<Option<String>> {
    let repo = cfg.main_repo();
    split_repo(repo)?;
    let owner = &cfg.owner_login;
    let mut want = vec![
        (INITIATIVE_FILE, initiative_file(cfg), true),
        ("AUTHORITY.md", authority_md(&cfg.initiative, owner), false),
    ];
    // `--with-ci`: the workflow of a repo that has none (never overwritten)
    if let Some(text) = ci {
        want.push((super::init_ci::CI_PATH, text.to_string(), false));
    }

    // Which files differ from the default branch? AUTHORITY.md is never overwritten. The
    // initiative file on the default branch keeps every key that init does not set.
    let mut todo = Vec::new();
    for (path, text, overwrite) in &mut want {
        // the initiative file was read before the first write (`run`); the other files are
        // only compared, and a file without text is left as the owner wrote it
        let cur = if *path == INITIATIVE_FILE {
            repo_file.clone().map(|(t, sha)| (Some(t), sha))
        } else {
            file_to_compare(client, repo, path, default_branch)?
        };
        if *path == INITIATIVE_FILE
            && let Some((Some(old), _)) = &cur
        {
            let what = format!("{INITIATIVE_FILE} on {default_branch} of {repo}");
            *text = board_text(Some(old), cfg, &what)?.0;
        }
        match cur {
            Some((Some(cur), _)) if cur == *text => {
                rep.line(format!("{path}: identical on {default_branch}"))
            }
            Some(_) if !*overwrite => rep.line(format!(
                "{path}: exists on {default_branch}, left as the owner wrote it"
            )),
            _ => todo.push((*path, text.clone())),
        }
    }
    if todo.is_empty() {
        rep.line("PR: not needed");
        return Ok(None);
    }
    let branch = format!("crewboard/init-{}", cfg.initiative);
    let base_sha = match setup::branch_head(client, repo, default_branch) {
        Ok(sha) => sha,
        // GitHub answers 409 "Git Repository is empty" (or 404) when there is no commit.
        Err(BackendError::Http {
            status: 409 | 404, ..
        }) => {
            return Err(CbError::refused(
                ids::REPO_EMPTY_NO_PR,
                format!(
                    "{repo} has no commit, so no pull request can be opened. Add a first commit (for example a README), then run init again; it will only open the PR."
                ),
            ));
        }
        Err(e) => return Err(e.into()),
    };
    if !setup::branch_exists(client, repo, &branch)? {
        setup::create_branch(client, repo, &branch, &base_sha)?;
    }
    for (path, text) in &todo {
        let on_branch = file_to_compare(client, repo, path, &branch)?;
        if on_branch
            .as_ref()
            .is_some_and(|(t, _)| t.as_deref() == Some(text.as_str()))
        {
            continue;
        }
        let message = format!("crewboard init: {path} for initiative {}", cfg.initiative);
        let write = FileWrite {
            path,
            text,
            branch: &branch,
            message: &message,
            replaces: on_branch.as_ref().map(|(_, sha)| sha.as_str()),
        };
        match setup::put_file(client, repo, &write) {
            Ok(()) => {}
            Err(BackendError::Http {
                status: 403 | 404, ..
            }) if *path == super::init_ci::CI_PATH => {
                return Err(super::init_ci::workflow_scope_error("not shown"));
            }
            Err(e) => return Err(e.into()),
        }
    }
    let url = match setup::open_pull_url(client, repo, split_repo(repo)?.0, &branch)? {
        Some(url) => {
            rep.line(format!("PR: open already, branch updated: {url}"));
            url
        }
        None => {
            let url = setup::create_pull(
                client,
                repo,
                &format!(
                    "crewboard init: AUTHORITY.md and {INITIATIVE_FILE} for {}",
                    cfg.initiative
                ),
                &branch,
                default_branch,
                if ci.is_some() {
                    "Adds the initiative file (no secrets), the authority file that crewboard agents read at start, and a minimal CI workflow (.github/workflows/ci.yml). Review AUTHORITY.md and check the test step of the workflow, then merge. crewboard does not merge it."
                } else {
                    "Adds the initiative file (no secrets) and the authority file that crewboard agents read at start. Review AUTHORITY.md, then merge. crewboard does not merge it."
                },
            )?;
            rep.line(format!("PR: opened {url} (not merged)"));
            url
        }
    };
    Ok(Some(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_root_owner_runs_init_again() {
        let pinned: toml::Table =
            toml::from_str("owner_login = \"owner-login\"\nowner_id = 7\n").unwrap();
        let open: toml::Table = toml::from_str("owner_login = \"owner-login\"\n").unwrap();
        let tables = [("the board file", &pinned)];
        let rule = |r: CbResult<Vec<String>>| match r {
            Err(CbError::Refused(r)) => r.rule.as_str().to_string(),
            other => panic!("{other:?}"),
        };
        // the pinned account, also under a new login (the report says that the login changes)
        assert!(
            check_pinned_owner(&tables, "owner-login", Some(7))
                .unwrap()
                .is_empty()
        );
        let l = check_pinned_owner(&tables, "renamed-login", Some(7)).unwrap();
        assert!(
            l[0].contains("owner_login changes to renamed-login"),
            "{l:?}"
        );
        // must be refused: another account with the old login, an agent account, no user id
        assert_eq!(
            rule(check_pinned_owner(&tables, "owner-login", Some(8))),
            "owner-id-mismatch"
        );
        assert_eq!(
            rule(check_pinned_owner(&tables, "crew-bot", Some(9))),
            "owner-id-mismatch"
        );
        assert_eq!(
            rule(check_pinned_owner(&tables, "owner-login", None)),
            "owner-id-unreadable"
        );
        // a key that is no user id is refused, never skipped
        for bad in ["owner_id = \"7\"\n", "owner_id = 0\n", "owner_id = -7\n"] {
            let t: toml::Table = toml::from_str(bad).unwrap();
            let e = check_pinned_owner(&[("the board file", &t)], "owner-login", Some(7));
            assert!(
                e.as_ref()
                    .is_err_and(|e| e.to_string().contains("owner_id must be")),
                "{bad}: {e:?}"
            );
        }
        // a board without the pin: no rule of its own
        assert!(
            check_pinned_owner(&[("the board file", &open)], "anyone", None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_config_spelling_that_differs_from_github_in_case_only_is_warned() {
        let w = spelling_warning("acme/widgets", Some("Acme/Widgets")).unwrap();
        assert!(w.contains("GitHub spells the repo Acme/Widgets"), "{w}");
        assert!(w.contains("the config says acme/widgets"), "{w}");
        // the same spelling, another repo (a redirect) or no name: no warning
        assert_eq!(spelling_warning("Acme/Widgets", Some("Acme/Widgets")), None);
        assert_eq!(spelling_warning("acme/widgets", Some("acme/gadgets")), None);
        assert_eq!(spelling_warning("acme/widgets", None), None);
    }
    use crate::rules::fields::FieldType;

    fn cfg() -> BoardConfig {
        BoardConfig::parse(
            "initiative=\"sandbox\"\nproject_owner=\"example-org\"\nproject_number=15\nrepos=[\"example-org/app\"]\nowner_login=\"owner-login\"\nregistry_issue=2\n",
        )
        .unwrap()
    }

    #[test]
    fn authority_md_has_machine_readable_front_matter_that_start_can_read() {
        let t = authority_md("sandbox", "owner-login");
        let owner = crate::authority::parse(&t).unwrap().and_then(|a| a.owner);
        assert_eq!(owner.as_deref(), Some("owner-login"));
        assert!(t.contains("coordinator_may_merge: false"));
        assert!(t.contains("protected: [main]"));
        assert!(t.contains("# ENFORCED: crewboard reads these keys and refuses what they forbid"));
        assert!(t.contains(
            "# ADVICE: crewboard does not read these keys; the models read them as the owner's rules"
        ));
        // the enforced block comes first, the advice block holds needs_owner and nothing of the
        // enforced keys
        let (enforced, advice) = t.split_once("# ADVICE:").unwrap();
        for k in crate::authority::ENFORCED_KEYS {
            assert!(
                enforced.contains(&format!("{k}:")),
                "{k} is in the ENFORCED block"
            );
            assert!(
                !advice.contains(&format!("\n{k}:")),
                "{k} is not in the ADVICE block"
            );
        }
        for k in crate::authority::ADVICE_KEYS {
            assert!(advice.contains(&format!("{k}: [release,")));
            assert!(!enforced.contains(&format!("\n{k}:")));
        }
        // the file parses to the defaults of the code
        let a = crate::authority::parse(&t).unwrap().unwrap();
        assert!(a.unknown_keys.is_empty());
        assert_eq!(
            a.needs_owner,
            crate::authority::Authority::default().needs_owner
        );
    }

    #[test]
    fn the_rules_example_of_the_template_parses_when_the_owner_uncomments_it() {
        let t = authority_md("sandbox", "owner-login");
        let example: String = t
            .lines()
            .skip_while(|l| !l.starts_with("# rules:"))
            .take_while(|l| !l.starts_with("# ADVICE:"))
            .map(|l| format!("{}\n", l.strip_prefix("# ").unwrap()))
            .collect();
        assert_eq!(example.lines().count(), 7, "{example}");
        let a = crate::authority::parse(&format!("---\n{example}---\n"))
            .unwrap()
            .unwrap();
        assert_eq!(a.rules.len(), 1);
        assert_eq!(a.rules[0].tag, "formatter");
        assert_eq!(a.rules[0].evidence, "tickets 41, 44 and 47");
        assert!(a.unknown_keys.is_empty());
    }

    #[test]
    fn the_initiative_file_parses_back_and_holds_no_secret_shaped_text() {
        let c = cfg();
        let f = initiative_file(&c);
        assert_eq!(BoardConfig::parse(&f).unwrap(), c);
        assert!(crate::secrets::scan(&f).is_empty());
        assert!(!f.to_lowercase().contains("token"));
    }

    #[test]
    fn the_field_tables_match_spec_5_1() {
        let sel: Vec<&str> = SELECT_FIELDS.iter().map(|f| f.0.name()).collect();
        // GitHub refuses a single select without options: every field has a seed.
        assert!(SELECT_FIELDS.iter().all(|f| !f.2.is_empty()));
        assert_eq!(sel, ["Kind", "Status", "Agent", "Role", "State"]);
        assert!(!sel.contains(&"Type"), "Type is reserved by GitHub");
        assert_eq!(NUMBER_FIELDS, [Field::Order]);
        assert_eq!(TEXT_FIELDS.len(), 9);
        // every field of the rule table is created by init, with its own type
        for f in Field::ALL {
            let made = match f.kind() {
                FieldType::SingleSelect => SELECT_FIELDS.iter().any(|s| s.0 == f),
                FieldType::Text => TEXT_FIELDS.contains(&f),
                FieldType::Number => NUMBER_FIELDS.contains(&f),
            };
            assert!(made, "{f}");
        }
        let status = SELECT_FIELDS
            .iter()
            .find(|f| f.0 == Field::Status)
            .unwrap()
            .1;
        assert_eq!(status.len(), 7);
        assert_eq!(status.last(), Some(&"Dropped"));
        // the options are the statuses of the rules, in their order
        let names: Vec<&str> = crate::rules::status::Status::ALL
            .iter()
            .map(|s| s.name())
            .collect();
        assert_eq!(status, names.as_slice());
        let state = SELECT_FIELDS
            .iter()
            .find(|f| f.0 == Field::State)
            .unwrap()
            .1;
        assert_eq!(state.len(), 6);
    }

    fn list(org: bool, workflows: usize, crew: Option<&str>, pr: Option<&str>) -> String {
        owner_checklist(&Checklist {
            board_url: "https://github.com/orgs/acme/projects/15",
            org,
            workflows,
            crew_login: crew,
            pr,
            main_repo: "acme/app",
            rerun: false,
        })
    }

    #[test]
    fn the_owner_checklist_has_a_direct_url_for_each_open_step() {
        let pr = "https://github.com/acme/app/pull/3";
        let t = list(true, 5, Some("acme-crew"), Some(pr));
        for want in [
            "https://github.com/orgs/acme/projects/15/workflows",
            "switch off the 5 built-in workflow(s)",
            "as acme-crew, open https://github.com/settings/personal-access-tokens/new",
            "resource owner acme",
            "Review https://github.com/acme/app/pull/3 (AUTHORITY.md and .crewboard.toml) and merge it",
        ] {
            assert!(t.contains(want), "{want}: {t}");
        }
        assert!(t.contains("  3. Review"), "numbered: {t}");
        // a user board gets the classic token page
        let u = list(false, 5, Some("acme-crew"), Some(pr));
        assert!(u.contains("https://github.com/settings/tokens/new"), "{u}");
        assert!(!u.contains("personal-access-tokens"), "{u}");
    }

    #[test]
    fn init_ends_with_the_next_owner_command() {
        let t = next_step("demo", "o/app", true, false, false);
        assert!(
            t.starts_with("next step: After the merge of the init PR"),
            "{t}"
        );
        assert!(
            t.contains("crewboard approve <agent> [<agent>...] --initiative demo"),
            "{t}"
        );
        assert!(t.contains("--role coordinator"), "{t}");
        assert!(
            t.contains("crewboard agent add o/app --initiative demo --wait-approval"),
            "{t}"
        );
        assert!(!t.contains('\n'), "one line: {t}");
        assert!(t.contains("crewboard agent token --initiative demo"), "{t}");
        // trial mode: no agent token to store, the owner's env file is used
        let tr = next_step("demo", "o/app", true, true, false);
        assert!(!tr.contains("crewboard agent token"), "{tr}");
        assert!(tr.contains("Trial mode, one account"), "{tr}");
        assert!(
            tr.contains("crewboard agent add o/app --initiative demo --env-file"),
            "{tr}"
        );
        assert!(tr.contains("crewboard approve <agent>"), "{tr}");
        assert!(!tr.contains('\n'), "one line: {tr}");
        // no PR: nothing to merge first
        assert!(
            next_step("demo", "o/app", false, false, false)
                .starts_with("next step: The agents join")
        );
    }

    #[test]
    fn a_rerun_on_an_existing_registry_does_not_send_the_approved_agents_to_join_again() {
        let t = next_step("demo", "o/app", true, false, true);
        assert!(
            t.starts_with(
                "next step: After the merge of the init PR, the approved agents keep working"
            ),
            "{t}"
        );
        assert!(t.contains("next `start` (no new join)"), "{t}");
        assert!(t.contains("A new agent joins. On each agent host"), "{t}");
        assert!(!t.contains('\n'), "one line: {t}");
        assert!(
            next_step("demo", "o/app", false, false, true)
                .starts_with("next step: The approved agents keep working (no new join)")
        );
        let pr = "https://github.com/acme/app/pull/3";
        let c = owner_checklist(&Checklist {
            board_url: "https://github.com/orgs/acme/projects/15",
            org: true,
            workflows: 0,
            crew_login: Some("acme-crew"),
            pr: Some(pr),
            main_repo: "acme/app",
            rerun: true,
        });
        assert!(
            c.contains("Agent token (only for a new agent host): as acme-crew"),
            "{c}"
        );
        assert!(c.contains("take the change at their next `start`"), "{c}");
        assert!(!c.contains("Agents can join only after the merge"), "{c}");
    }

    #[test]
    fn the_owner_checklist_leaves_out_what_is_done_or_unknown_to_init() {
        // no workflow on, no agent account (a trial), no PR (not needed or --no-pr)
        let t = list(true, 0, None, None);
        assert!(t.is_empty(), "no step, no header: {t}");
        let t = list(true, 0, None, Some("https://github.com/acme/app/pull/3"));
        assert!(!t.contains("/workflows"), "{t}");
        assert!(!t.contains("token"), "{t}");
        assert!(
            t.contains("  1. Review https://github.com/acme/app/pull/3"),
            "{t}"
        );
        assert!(!t.contains("  2."), "only one step: {t}");
    }
}
