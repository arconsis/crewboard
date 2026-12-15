//! A stateful fake of the GitHub board and comment endpoints.
//!
//! It holds one project (fields, items) and the comments and issues of the initiative repo,
//! and answers with the real GitHub shapes. One handler function per endpoint (see
//! `route`). A request that no handler knows gets a 501 and is listed in
//! [`FakeBoard::unhandled`], so a test fails loudly when the CLI calls something new.
//! Every link in an answer points at the fake itself (loopback), never at github.com.

#![allow(dead_code)]

use super::{FakeGithub, Req, Resp};
use crewboard::clock::{format_ts, now_epoch};
use crewboard::config::{AgentConfig, BoardConfig, ConfigDir, load_or_create_key};
use crewboard::protocol::canonical::IssueRef;
use crewboard::protocol::names::{AgentName, Kind, Re, Timestamp, To};
use crewboard::protocol::signature::{Outgoing, sign_message};
use crewboard::registry::{fingerprint, join_body};
use crewboard::rules::Role;
use serde_json::{Value, json};
use ssh_key::PrivateKey;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

mod project;
mod tickets;

#[allow(unused_imports)]
pub use tickets::Pull;

pub const OWNER: &str = "fake-owner";
pub const REPO: &str = "fake-owner/fake-repo";
pub const PROJECT: u64 = 15;
pub const REGISTRY: u64 = 1;
/// The issue that the tests use for messages.
pub const THREAD: u64 = 2;
pub const INITIATIVE: &str = "fake";
/// The message of GitHub for a field write to an archived item (error type `VALIDATION`).
pub const ARCHIVED_WRITE_ERROR: &str = "The item is archived and cannot be updated";
/// The reset time of the budget of [`FakeBoard::feed_budget`]: 2030-01-01T00:00:00Z.
pub const FEED_BUDGET_RESET: i64 = 1_893_456_000;

const BOARD_TOML: &str = "initiative = \"fake\"\nproject_owner = \"fake-owner\"\nproject_number = 15\nrepos = [\"fake-owner/fake-repo\"]\nowner_login = \"fake-owner\"\nregistry_issue = 1\ninsecure_one_account = true\n";

#[derive(Clone)]
struct Field {
    id: String,
    name: String,
    data_type: &'static str,
    options: Vec<(String, String)>,
}

struct Item {
    id: String,
    fields: BTreeMap<String, String>,
    updated: i64,
    /// `DRAFT_ISSUE` (an agent) or `ISSUE` (a ticket).
    kind: &'static str,
    /// The body of the draft issue behind an agent item.
    draft_body: String,
}

#[derive(Clone)]
struct Comment {
    id: u64,
    repo: String,
    issue: u64,
    login: String,
    body: String,
    created: i64,
    updated: i64,
    /// Logins of the edits, oldest first (what `userContentEdits` lists).
    editors: Vec<String>,
}

struct IssueRow {
    repo: String,
    number: u64,
    labels: Vec<String>,
    title: String,
    body: String,
    state: &'static str,
    /// The conversation is locked (`PUT .../lock`).
    locked: bool,
}

/// A pull request of the fake. The head moves with `FakeBoard::push`.
struct Pr {
    repo: String,
    number: u64,
    title: String,
    body: String,
    head_ref: String,
    head_sha: String,
    state: &'static str,
    merged: bool,
    /// `merged_by.login` of a merged PR.
    merged_by: Option<String>,
    /// `merged_by.id` when a test sets it (`merge_pr_as`), else the id of the login.
    merged_by_id: Option<u64>,
    mergeable_state: String,
    /// Commits that the head is behind the base (compare endpoint).
    behind_by: u64,
    files: Vec<String>,
    /// `previous_filename` of a renamed file: new path, old path.
    renamed_from: BTreeMap<String, String>,
    /// `base.ref`: the branch that the PR merges into (`main` is the default branch).
    base_ref: String,
    /// Files that differ between the default branch and the head and are not in `files`: the
    /// base branch of the PR holds their change already.
    hidden_by_base: Vec<String>,
    /// The head that the PR gets right after the next read of its file list.
    head_after_files: Option<String>,
    /// The base branch that the PR gets right after the next read of its file list.
    base_after_files: Option<String>,
    /// The PR answer does not name the default branch of its repo.
    omit_default: bool,
    /// Heads that the PR had before a head move: their commits still exist.
    past_heads: Vec<String>,
}

struct State {
    base: String,
    viewer: String,
    fields: Vec<Field>,
    items: BTreeMap<String, Item>,
    comments: Vec<Comment>,
    issues: Vec<IssueRow>,
    next_comment: u64,
    unhandled: Vec<String>,
    /// Issue and PR numbers share one counter, as on GitHub.
    next_number: u64,
    prs: Vec<Pr>,
    /// `(repo, branch)` of the branches that exist.
    branches: Vec<(String, String)>,
    /// `(repo, path)` -> text of a file on the default branch.
    files: BTreeMap<(String, String), String>,
    /// `(path, ISO date)` of commits on the default branch (`GET commits?path=&since=`).
    base_commits: Vec<(String, String)>,
    /// `(repo, sha, ISO date, message)` of commits on the default branch of a repo that changed
    /// no file the fake knows ([`FakeBoard::commit_in`]): `GET commits?since=` lists them,
    /// newest first.
    commits: Vec<(String, String, String, String)>,
    /// The page size of the commit list ([`FakeBoard::page_commits`]).
    commits_page_size: Option<usize>,
    /// repo -> the HTTP status that `GET commits` answers instead of the list.
    commits_status: BTreeMap<String, u16>,
    /// `(repo, path)` -> HTTP status that `GET contents` answers instead of the file.
    file_errors: BTreeMap<(String, String), u16>,
    /// login (lower case) -> the user id of the account; a login without one has id 1 in
    /// comments and in `GET /user`, as before.
    user_ids: BTreeMap<String, u64>,
    /// `(repo, label)` -> color.
    labels: BTreeMap<(String, String), String>,
    /// Counter for the commit ids of the fake.
    next_sha: u64,
    /// `(method, path part, body part, status)`: the next matching request gets the status,
    /// once.
    fail_once: Vec<(String, String, String, u16)>,
    /// `(method, path part, matches to let pass)`: the matching request after that many gets a
    /// 400, once.
    fail_later: Vec<(String, String, usize)>,
    /// `(repo, issue)` of a comment flood: the comment list of the issue never ends (each page
    /// names a next page), so a read hits the page limit.
    flooded: Vec<(String, u64)>,
    /// Logins that `GET users/{login}` answers as a user account with write access to the repos
    /// (an agent account for `init --crew-login`). Every other login is an organisation.
    users: Vec<String>,
    /// Counter for the ids of options that `updateProjectV2Field` creates.
    next_option: u64,
    /// The answer of `GET repos/{r}/branches/{b}` (protection of the base branch), if set.
    branch_answer: Option<Value>,
    /// `GET repos/{r}/branches/{b}` fails with this status and message, if set.
    branch_error: Option<(u16, String)>,
    /// The answer of `GET repos/{r}/rules/branches/{b}` (rulesets): status and body.
    rules_answer: (u16, Value),
    /// The rulesets that `POST repos/{r}/rulesets` created (the request bodies).
    rulesets: Vec<Value>,
    /// `POST repos/{r}/rulesets` fails with this status and message, if set.
    ruleset_error: Option<(u16, String)>,
    /// The built-in project workflows `(name, enabled)`, or the GraphQL error that the
    /// `workflows` query gets. Default: none.
    workflows: Result<Vec<(String, String, bool)>, String>,
    /// The names of the workflows that `deleteProjectV2Workflow` removed, in order.
    workflows_deleted: Vec<String>,
    /// `deleteProjectV2Workflow` fails with this GraphQL error (a token without the permission).
    fail_workflow_delete: Option<String>,
    /// Issue number -> the events of `GET .../issues/{n}/timeline`, oldest first.
    timelines: BTreeMap<u64, Vec<Value>>,
    /// The page size of the list answers ([`FakeBoard::page_lists`]). Default: none, every
    /// list on one page.
    page_size: Option<usize>,
    /// The page size of the comment feed of a repo ([`FakeBoard::page_comment_feed`]).
    feed_page_size: Option<usize>,
    /// The page size of the item listing of the board ([`FakeBoard::page_item_list`]).
    item_page_size: Option<usize>,
    /// The comment feed answers with an ETag and with 304 to its own tag.
    feed_etags: bool,
    /// The REST requests that the answers of the comment feed say the account has left.
    feed_budget: Option<u64>,
    /// The page size of the comment list of one issue (`GET issues/{n}/comments`).
    issue_page_size: Option<usize>,
    /// Workflow runs (`GET actions/runs`). Default: none, so a commit has no CI.
    runs: Vec<Value>,
    /// Check runs (jobs) of the commits, as `GET commits/{sha}/check-runs` answers them.
    checks: Vec<Value>,
    /// Project-level state of `init` and `report-status`.
    project: project::ProjectState,
    /// The `x-oauth-scopes` header of every answer (a classic token). Default: none, as for a
    /// fine-grained token.
    scopes: Option<String>,
    /// `permissions.push` of `GET repos/{r}`. Default: true.
    push: bool,
    /// The GraphQL error of the board query (`projectV2(number)`), if set.
    board_error: Option<String>,
    item_error: Option<String>,
    /// The GraphQL error of a read of issue bodies by item id (`content{... on Issue{state
    /// body}}`), if set.
    body_read_error: Option<String>,
    unresolvable_items: bool,
    board_errors: Option<Value>,
    /// A single-select write of this value fails with a GraphQL error, if set.
    fail_select_value: Option<String>,
    /// How many writes of `fail_select_value` still pass before the failure starts.
    fail_select_pass: u32,
    /// Every clear of a field value fails with a GraphQL error.
    fail_clear: bool,
    /// Item id -> how many more item listings leave the item out (the listing lags).
    unlisted: BTreeMap<String, usize>,
    /// The ids of the archived items ([`FakeBoard::archive_item`]).
    archived: BTreeSet<String>,
    /// `(old name, new name)` of a repo that moved: REST answers for the old name too.
    moved_from: Vec<(String, String)>,
    /// `(item, field, value)`: set when the next option write happens, as a writer behind
    /// crewboard does.
    flip_on_options_write: Vec<(String, String, String)>,
    /// `(from, to)`: the next option write also renames the option `from` (a change GitHub
    /// made that crewboard did not plan).
    rename_on_options_write: Vec<(String, String)>,
    /// How many of the next option writes lose the option that they create, as if a concurrent
    /// writer replaced the list right after (the read-back must catch it).
    drop_new_option_on_write: u32,
    /// `(item, field, value, reads to let pass)`: before the read that follows that many reads of the item by id, the
    /// field is set, as a writer behind crewboard does between two reads of one command.
    flip_after_item_reads: Vec<(String, String, String, u32)>,
    /// `(item, skip)`: archive the item after `skip` reads of it by id.
    archive_after_item_reads: Vec<(String, u32)>,
    /// Seconds that GitHub adds to the time stamps of a comment that a POST creates (a wrong
    /// clock on its side). Default: 0.
    post_late: i64,
    /// An issue with this many comments refuses a new one (HTTP 403), as GitHub does at 2500.
    comment_limit: Option<usize>,
    /// `(issue, comments)`: owner comments `(issue, body)` that land just before the next
    /// comment that the CLI posts in `issue` (somebody else was faster). Each entry fires once.
    before_post: Vec<(u64, Vec<(u64, String)>)>,
    /// Every `PATCH` of a comment answers 500 and changes nothing.
    fail_comment_patch: bool,
    /// `(issue, comment)`: the comment is deleted just before the next comment that the CLI
    /// posts in `issue`.
    delete_before_post: Vec<(u64, u64)>,
    /// After the next comment that the CLI posts, every list of the comments of an issue
    /// answers 500 (`.0`: armed, `.1`: failing now).
    fail_lists_after_post: (bool, bool),
    /// Every comment that the CLI posts in this issue answers 500.
    fail_posts_in: Option<u64>,
    /// The next comment that the CLI posts is stored, and its answer is a 500 (once).
    lose_post_answer: bool,
}

/// GitHub's limit of options per single-select field, and its error text (seen on the sandbox
/// on 2026-10-17).
pub const OPTION_LIMIT: usize = 100;
pub const OPTION_LIMIT_ERROR: &str = "Settings options cannot contain more than 100 entries";

fn field(name: &str, data_type: &'static str, options: &[&str]) -> Field {
    Field {
        id: format!("PVTF_{name}"),
        name: name.to_string(),
        data_type,
        options: options
            .iter()
            .map(|o| (format!("PVTSSO_{name}_{o}"), o.to_string()))
            .collect(),
    }
}

fn new_state(base: &str) -> State {
    let text = |n: &str| field(n, "TEXT", &[]);
    State {
        base: base.to_string(),
        viewer: OWNER.to_string(),
        fields: vec![
            text("Key"),
            text("Host"),
            text("Runtime"),
            text("Heartbeat"),
            text("Cursor"),
            text("Doing"),
            text("Gate"),
            text("Evidence"),
            text("Capabilities"),
            field(
                "State",
                "SINGLE_SELECT",
                &[
                    "requested",
                    "approved",
                    "active",
                    "working",
                    "paused",
                    "draining",
                    "left",
                ],
            ),
            field(
                "Status",
                "SINGLE_SELECT",
                &[
                    "Backlog",
                    "Ready",
                    "In Progress",
                    "Blocked",
                    "Review",
                    "Needs Human",
                    "Done",
                    "Dropped",
                ],
            ),
            field("Agent", "SINGLE_SELECT", &[]),
            field("Kind", "SINGLE_SELECT", &["Work", "Agent"]),
            field("Role", "SINGLE_SELECT", &["Coordinator", "Dev"]),
            // the queue position; the number is stored as text and read as a number
            field("Order", "NUMBER", &[]),
        ],
        items: BTreeMap::new(),
        comments: Vec::new(),
        issues: Vec::new(),
        next_comment: 1000,
        unhandled: Vec::new(),
        next_number: 10,
        prs: Vec::new(),
        branches: Vec::new(),
        files: BTreeMap::new(),
        base_commits: Vec::new(),
        commits: Vec::new(),
        commits_page_size: None,
        commits_status: BTreeMap::new(),
        file_errors: BTreeMap::new(),
        user_ids: BTreeMap::new(),
        labels: BTreeMap::new(),
        next_sha: 1,
        fail_once: Vec::new(),
        fail_later: Vec::new(),
        flooded: Vec::new(),
        users: Vec::new(),
        next_option: 1,
        branch_answer: None,
        branch_error: None,
        rules_answer: (200, json!([])),
        rulesets: Vec::new(),
        ruleset_error: None,
        workflows: Ok(Vec::new()),
        workflows_deleted: Vec::new(),
        fail_workflow_delete: None,
        timelines: BTreeMap::new(),
        page_size: None,
        feed_page_size: None,
        item_page_size: None,
        feed_etags: false,
        feed_budget: None,
        issue_page_size: None,
        runs: Vec::new(),
        checks: Vec::new(),
        project: project::ProjectState::default(),
        scopes: None,
        push: true,
        board_error: None,
        item_error: None,
        body_read_error: None,
        unresolvable_items: true,
        board_errors: None,
        fail_select_value: None,
        fail_select_pass: 0,
        fail_clear: false,
        unlisted: BTreeMap::new(),
        archived: BTreeSet::new(),
        moved_from: Vec::new(),
        flip_on_options_write: Vec::new(),
        rename_on_options_write: Vec::new(),
        drop_new_option_on_write: 0,
        flip_after_item_reads: Vec::new(),
        archive_after_item_reads: Vec::new(),
        post_late: 0,
        comment_limit: None,
        before_post: Vec::new(),
        fail_comment_patch: false,
        delete_before_post: Vec::new(),
        fail_lists_after_post: (false, false),
        fail_posts_in: None,
        lose_post_answer: false,
    }
}

/// One agent of a scenario: its name, key, board item and config dir.
pub struct Agent {
    pub name: String,
    pub role: Role,
    pub key: PrivateKey,
    pub item_id: String,
    pub dir: PathBuf,
    _tmp: tempfile::TempDir,
}

/// The output of one CLI run.
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    pub fn all(&self) -> String {
        format!(
            "exit {}\nstdout:\n{}\nstderr:\n{}",
            self.code, self.stdout, self.stderr
        )
    }
}

pub struct FakeBoard {
    pub gh: FakeGithub,
    st: Arc<Mutex<State>>,
}

impl FakeBoard {
    pub fn new() -> Self {
        let st: Arc<Mutex<State>> = Arc::new(Mutex::new(new_state("")));
        let st2 = st.clone();
        let gh = FakeGithub::start_with(move |base| {
            st2.lock().unwrap().base = base.to_string();
            let st3 = st2.clone();
            move |r: &Req| {
                let mut st = st3.lock().unwrap();
                let mut resp = route(&mut st, r);
                if let Some(n) = st.page_size {
                    resp = one_page(&st.base, r, resp, n, pageable);
                }
                if let Some(n) = st.issue_page_size {
                    resp = one_page(&st.base, r, resp, n, is_issue_comments);
                }
                if let Some(n) = st.commits_page_size {
                    resp = one_page(&st.base, r, resp, n, is_commit_list);
                }
                if let Some(s) = &st.scopes {
                    resp.headers.push(("x-oauth-scopes".into(), s.clone()));
                }
                resp
            }
        });
        FakeBoard { gh, st }
    }

    pub fn base(&self) -> String {
        self.gh.base()
    }

    pub fn requests(&self) -> Vec<Req> {
        self.gh.requests()
    }

    /// Requests that no handler knows. A test asserts that this is empty.
    pub fn unhandled(&self) -> Vec<String> {
        self.st.lock().unwrap().unhandled.clone()
    }

    // ---- seeding -------------------------------------------------------------------

    /// Add a comment by `login`. `created` and `updated` are Unix seconds; a comment with
    /// `updated != created` counts as edited. Returns the comment id.
    pub fn comment_at(
        &self,
        issue: u64,
        login: &str,
        body: &str,
        created: i64,
        updated: i64,
    ) -> u64 {
        let mut st = self.st.lock().unwrap();
        let id = st.next_comment;
        st.next_comment += 1;
        st.comments.push(Comment {
            id,
            repo: REPO.into(),
            issue,
            login: login.into(),
            body: body.into(),
            created,
            updated,
            editors: Vec::new(),
        });
        id
    }

    /// A comment by the owner's account, created 30 s ago.
    pub fn owner_comment(&self, issue: u64, body: &str) -> u64 {
        let t = now_epoch() - 30;
        self.comment_at(issue, OWNER, body, t, t)
    }

    /// A comment by the owner's account, created now: newer than any cursor that an earlier
    /// `poll` wrote.
    pub fn owner_comment_now(&self, issue: u64, body: &str) -> u64 {
        let t = now_epoch();
        self.comment_at(issue, OWNER, body, t, t)
    }

    /// Change the body of a comment and bump its `updated_at`, as an edit on GitHub does.
    pub fn edit_comment(&self, id: u64, body: &str) {
        let mut st = self.st.lock().unwrap();
        let c = st
            .comments
            .iter_mut()
            .find(|c| c.id == id)
            .expect("comment");
        c.body = body.into();
        c.updated = c.created + 10;
        c.editors.push(c.login.clone());
    }

    /// Delete a comment, as any account with Write on the repo can (the agent token can). Panics
    /// when there is no such comment.
    /// A comment flood on `issue` of the main repo: from now on the comment list of the issue
    /// has more pages than crewboard reads (`MAX_PAGES`). The pages after the first are empty.
    pub fn flood_comments(&self, issue: u64) {
        self.st
            .lock()
            .unwrap()
            .flooded
            .push((REPO.to_string(), issue));
    }

    /// From now on the lists of PRs, issues, timeline events and project fields come in pages
    /// of `n` items, each page with `Link: rel="next"` while more are left, as GitHub sends a
    /// list of more than 100. A test seeds `n + 1` items to put the last one on page 2.
    pub fn page_lists(&self, n: usize) {
        self.st.lock().unwrap().page_size = Some(n.max(1));
    }

    /// From now on the item listing of the board (GraphQL `items(first:100)`) comes in pages of
    /// `n` items with `hasNextPage` and a cursor, not in pages of 100 as GitHub sends it: a
    /// small `n` makes a listing of many pages from few items.
    pub fn page_item_list(&self, n: usize) {
        self.st.lock().unwrap().item_page_size = Some(n.max(1));
    }

    /// Archive item `id`, as a person does on the board. As on GitHub, the item listing leaves
    /// an archived item out (`ProjectV2.items` without `archivedStates`), a read by id returns
    /// it with `isArchived: true` and its field values, and a field write to it is refused with
    /// [`ARCHIVED_WRITE_ERROR`].
    pub fn archive_item(&self, id: &str) {
        let mut st = self.st.lock().unwrap();
        assert!(st.items.contains_key(id), "no item {id}");
        st.archived.insert(id.to_string());
    }

    /// Restore item `id`, as the owner does on the page "Archived items" of the project.
    pub fn restore_item(&self, id: &str) {
        let mut st = self.st.lock().unwrap();
        assert!(st.archived.remove(id), "item {id} is not archived");
    }

    /// `n` more items on the board that are no ticket and no agent: issue items without a
    /// field value.
    pub fn seed_inert_items(&self, n: usize) {
        let mut st = self.st.lock().unwrap();
        for i in 0..n {
            let id = format!("PVTI_inert_{i:05}");
            st.items.insert(
                id.clone(),
                Item {
                    id,
                    fields: BTreeMap::new(),
                    updated: 0,
                    kind: "ISSUE",
                    draft_body: String::new(),
                },
            );
        }
    }

    /// From now on the comment feed of a repo (`GET issues/comments`) comes in pages of `n`
    /// comments with `Link: rel="next"`, not in pages of 100 as GitHub sends it: a small `n`
    /// makes a feed of many pages from few comments.
    pub fn page_comment_feed(&self, n: usize) {
        self.st.lock().unwrap().feed_page_size = Some(n.max(1));
    }

    /// From now on the comment feed of a repo answers with an `ETag` (a hash of the page), and
    /// with `304 Not Modified` to a request that sends the tag of the same page, as GitHub does.
    pub fn feed_etags(&self) {
        self.st.lock().unwrap().feed_etags = true;
    }

    /// From now on each answer of the comment feed names the REST budget of the account, as
    /// GitHub does in `x-ratelimit-remaining` and `x-ratelimit-reset`: `left` requests until
    /// `reset` (Unix seconds).
    pub fn feed_budget(&self, left: u64) {
        self.st.lock().unwrap().feed_budget = Some(left);
    }

    /// From now on the comment list of one issue (`GET issues/{n}/comments`) comes in pages of
    /// `n` comments with `Link: rel="next"`, as GitHub sends a list of more than 100: a long
    /// registry issue.
    pub fn page_issue_comments(&self, n: usize) {
        self.st.lock().unwrap().issue_page_size = Some(n.max(1));
    }

    /// A user account that `init --crew-login` accepts: a user with write access to the repos.
    pub fn add_user(&self, login: &str) {
        self.st.lock().unwrap().users.push(login.to_string());
    }

    /// The flood on `issue` is deleted again: its comment list fits on one page.
    pub fn end_flood(&self, issue: u64) {
        self.st.lock().unwrap().flooded.retain(|(_, n)| *n != issue);
    }

    pub fn delete_comment(&self, id: u64) {
        let mut st = self.st.lock().unwrap();
        let before = st.comments.len();
        st.comments.retain(|c| c.id != id);
        assert_eq!(st.comments.len() + 1, before, "no comment {id}");
    }

    /// Like [`FakeBoard::edit_comment`], but `editor` made the edit (a user with Write can edit
    /// the comment of another user; the author stays the same).
    pub fn edit_comment_by(&self, id: u64, body: &str, editor: &str) {
        self.edit_comment(id, body);
        let mut st = self.st.lock().unwrap();
        let c = st
            .comments
            .iter_mut()
            .find(|c| c.id == id)
            .expect("comment");
        c.editors.pop();
        c.editors.push(editor.into());
    }

    /// Set the `updated_at` of a comment: the time of its last edit.
    pub fn set_comment_updated(&self, id: u64, updated: i64) {
        let mut st = self.st.lock().unwrap();
        st.comments
            .iter_mut()
            .find(|c| c.id == id)
            .expect("comment")
            .updated = updated;
    }

    pub fn comment_body(&self, id: u64) -> String {
        let st = self.st.lock().unwrap();
        st.comments
            .iter()
            .find(|c| c.id == id)
            .expect("comment")
            .body
            .clone()
    }

    /// All comments of an issue, oldest first: `(id, login, body)`.
    pub fn comments_of(&self, issue: u64) -> Vec<(u64, String, String)> {
        let st = self.st.lock().unwrap();
        st.comments
            .iter()
            .filter(|c| c.issue == issue)
            .map(|c| (c.id, c.login.clone(), c.body.clone()))
            .collect()
    }

    /// Add a board item (a draft issue) with field values. Returns its id.
    pub fn item(&self, id: &str, fields: &[(&str, &str)]) -> String {
        let mut st = self.st.lock().unwrap();
        st.items.insert(
            id.to_string(),
            Item {
                id: id.to_string(),
                fields: fields
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                updated: now_epoch() - 120,
                kind: "DRAFT_ISSUE",
                draft_body: String::new(),
            },
        );
        id.to_string()
    }

    /// Set a field value of an item directly (no mutation request).
    pub fn set_item(&self, id: &str, name: &str, value: &str) {
        let mut st = self.st.lock().unwrap();
        st.items
            .get_mut(id)
            .expect("item")
            .fields
            .insert(name.to_string(), value.to_string());
    }

    /// Mark an item as last changed `secs_ago` seconds ago.
    pub fn touch_item_ago(&self, id: &str, secs_ago: i64) {
        let mut st = self.st.lock().unwrap();
        st.items.get_mut(id).expect("item").updated = now_epoch() - secs_ago;
    }

    /// Delete an item from the board, as the web UI does (the issue stays). A read by id then
    /// gives no node for it.
    pub fn delete_item(&self, id: &str) {
        let mut st = self.st.lock().unwrap();
        assert!(st.items.remove(id).is_some(), "no item {id}");
    }

    pub fn null_missing_items(&self) {
        self.st.lock().unwrap().unresolvable_items = false;
    }

    pub fn item_read_error(&self, message: &str) {
        self.st.lock().unwrap().item_error = Some(message.to_string());
    }

    /// Every read of issue bodies by item id fails with this GraphQL error.
    pub fn body_read_error(&self, message: &str) {
        self.st.lock().unwrap().body_read_error = Some(message.to_string());
    }

    /// Make the board item `id` a pull request item: its content is no issue.
    pub fn make_pull_request_item(&self, id: &str) {
        self.st
            .lock()
            .unwrap()
            .items
            .get_mut(id)
            .expect("item")
            .kind = "PULL_REQUEST";
    }

    /// Mark an item as changed just now, as a board edit does.
    pub fn touch_item(&self, id: &str) {
        let mut st = self.st.lock().unwrap();
        st.items.get_mut(id).expect("item").updated = now_epoch();
    }

    /// A message that `from` signed `ago` seconds ago, posted as a comment created then (the
    /// signed `ts` and the comment agree, so the replay rule accepts it). Returns the id.
    #[allow(clippy::too_many_arguments)]
    pub fn signed_ago(
        &self,
        key: &PrivateKey,
        from: &str,
        to: &str,
        kind: Kind,
        issue: u64,
        body: &str,
        ago: i64,
    ) -> u64 {
        self.signed_at(key, from, to, kind, issue, body, now_epoch() - ago)
            .0
    }

    /// Make an item look as if it was last changed `secs` seconds ago.
    pub fn age_item(&self, id: &str, secs: i64) {
        let mut st = self.st.lock().unwrap();
        st.items.get_mut(id).expect("item").updated = now_epoch() - secs;
    }

    /// The `updatedAt` of an item, as the API gives it.
    pub fn item_updated_at(&self, id: &str) -> String {
        let st = self.st.lock().unwrap();
        format_ts(st.items.get(id).expect("item").updated)
    }

    pub fn item_field(&self, id: &str, name: &str) -> Option<String> {
        let st = self.st.lock().unwrap();
        st.items.get(id)?.fields.get(name).cloned()
    }

    /// The body of the draft issue behind an agent item (the profile text, spec/profiles).
    pub fn draft_body(&self, id: &str) -> String {
        let st = self.st.lock().unwrap();
        st.items.get(id).expect("item").draft_body.clone()
    }

    /// Append options to the `Agent` field directly (no mutation request), as many earlier
    /// approvals would have left them.
    pub fn seed_agent_options(&self, names: &[String]) {
        let mut st = self.st.lock().unwrap();
        let f = st.fields.iter_mut().find(|f| f.name == "Agent").unwrap();
        for n in names {
            f.options.push((format!("PVTSSO_Agent_{n}"), n.clone()));
        }
    }

    /// Replace the options of a single-select field directly (no mutation request).
    pub fn set_field_options(&self, field: &str, names: &[String]) {
        let mut st = self.st.lock().unwrap();
        let f = st.fields.iter_mut().find(|f| f.name == field).unwrap();
        f.options = names
            .iter()
            .map(|n| (format!("PVTSSO_{field}_{n}"), n.clone()))
            .collect();
    }

    /// The option names of a single-select field, in order.
    pub fn field_options(&self, field: &str) -> Vec<String> {
        let st = self.st.lock().unwrap();
        let f = st.fields.iter().find(|f| f.name == field).unwrap();
        f.options.iter().map(|(_, n)| n.clone()).collect()
    }

    /// The option names of the `Agent` field, in order.
    pub fn agent_options(&self) -> Vec<String> {
        let st = self.st.lock().unwrap();
        let f = st.fields.iter().find(|f| f.name == "Agent").unwrap();
        f.options.iter().map(|(_, n)| n.clone()).collect()
    }

    /// The option ids of the `Agent` field, in order.
    pub fn agent_option_ids(&self) -> Vec<String> {
        let st = self.st.lock().unwrap();
        let f = st.fields.iter().find(|f| f.name == "Agent").unwrap();
        f.options.iter().map(|(id, _)| id.clone()).collect()
    }

    /// Add an open issue with labels to the issue list of the repo.
    pub fn issue(&self, number: u64, labels: &[&str]) {
        self.st.lock().unwrap().issues.push(IssueRow {
            repo: REPO.into(),
            number,
            labels: labels.iter().map(|s| s.to_string()).collect(),
            title: format!("issue {number}"),
            body: String::new(),
            state: "open",
            locked: false,
        });
    }

    /// [`FakeBoard::issue`] with the title `title`.
    pub fn issue_titled(&self, number: u64, labels: &[&str], title: &str) {
        self.issue(number, labels);
        let mut st = self.st.lock().unwrap();
        st.issues.last_mut().expect("the issue").title = title.to_string();
    }

    /// [`FakeBoard::issue`] with a body (for example with a `Gate:` line).
    pub fn issue_with_body(&self, number: u64, labels: &[&str], body: &str) {
        self.issue(number, labels);
        let mut st = self.st.lock().unwrap();
        st.issues.last_mut().expect("the issue").body = body.to_string();
    }

    /// A joined and approved agent: a key, a board item, a signed join request and the
    /// owner's approval in the registry issue (both older than any cursor of the tests), and
    /// a config dir for the CLI. The item is `active`, with a fresh heartbeat and a cursor
    /// 10 minutes back.
    pub fn agent(&self, name: &str, role: Role) -> Agent {
        self.agent_with(name, role, true, OWNER, now_epoch())
    }

    /// [`FakeBoard::agent`], but the join is a comment of the GitHub account `login` (the
    /// agent's own account, or a shared agent account), and the approval names it.
    pub fn agent_as(&self, name: &str, role: Role, login: &str) -> Agent {
        self.agent_with(name, role, true, login, now_epoch())
    }

    /// [`FakeBoard::joined`], with the join posted by the GitHub account `login`.
    pub fn joined_as(&self, name: &str, login: &str) -> Agent {
        self.agent_with(name, Role::Dev, false, login, now_epoch())
    }

    /// An agent that has joined and waits for the owner: a key, a board item with
    /// `State = requested`, a signed join request an hour ago, no approval and no `Agent`
    /// option. `approve` is the next step.
    pub fn joined(&self, name: &str) -> Agent {
        self.agent_with(name, Role::Dev, false, OWNER, now_epoch())
    }

    /// [`FakeBoard::agent`] as if `now` were the time now: the join is at `now` - 1 h and the
    /// approval 1 s later.
    pub fn agent_at(&self, name: &str, role: Role, now: i64) -> Agent {
        self.agent_with(name, role, true, OWNER, now)
    }

    /// [`FakeBoard::joined_as`] as if `now` were the time now: the join is at `now` - 1 h. Two
    /// helpers that read the clock one after the other may get the same second or seconds
    /// apart; a test whose output depends on the order of the joins of two agents pins it.
    pub fn joined_as_at(&self, name: &str, login: &str, now: i64) -> Agent {
        self.agent_with(name, Role::Dev, false, login, now)
    }

    fn agent_with(&self, name: &str, role: Role, approved: bool, login: &str, now: i64) -> Agent {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let cd = ConfigDir(dir.clone());
        let an = AgentName::parse(name).unwrap();
        let (key, _) = load_or_create_key(&cd.key_path(&an)).unwrap();
        let item_id = format!("PVTI_{}", name.replace('@', "_"));
        let mut pubkey = key.public_key().clone();
        pubkey.set_comment(name);
        let key_line = pubkey.to_openssh().unwrap();
        if approved {
            self.item(
                &item_id,
                &[
                    ("Key", &key_line),
                    (
                        "Role",
                        match role {
                            Role::Coordinator => "Coordinator",
                            Role::Dev => "Dev",
                        },
                    ),
                    ("State", "active"),
                    ("Heartbeat", &format_ts(now)),
                    ("Cursor", &format!("c1 ts={} seen=", format_ts(now - 600))),
                    ("Runtime", "fake/it"),
                    ("Host", "fake-host"),
                ],
            );
        } else {
            self.item(
                &item_id,
                &[
                    ("Key", &key_line),
                    ("State", "requested"),
                    ("Runtime", "fake/it"),
                    ("Host", "fake-host"),
                ],
            );
        }
        if role == Role::Dev && approved {
            // `approve` adds the agent as an option of the `Agent` field
            let mut st = self.st.lock().unwrap();
            let f = st.fields.iter_mut().find(|f| f.name == "Agent").unwrap();
            f.options
                .push((format!("PVTSSO_Agent_{name}"), name.to_string()));
        }
        let board = BoardConfig::parse(BOARD_TOML).unwrap();
        cd.save_agent(&AgentConfig {
            name: name.into(),
            runtime: "fake/it".into(),
            host: "fake-host".into(),
            item_id: item_id.as_str().into(),
            board,
            tools: None,
            board_sha: None,
            loop_cfg: None,
            wake: None,
            insecure_one_account: false,
        })
        .unwrap();
        // the registry: a signed join, then the owner's approval, an hour ago
        let old = now - 3600;
        let join = sign_ts(
            &key,
            REGISTRY,
            name,
            "owner",
            Kind::Request,
            &join_body(&item_id, &key_line, "fake/it", "fake-host"),
            old,
        );
        self.comment_at(REGISTRY, login, &join, old, old);
        if approved {
            let approve = crewboard::owner_cmd::approve_text(
                &an,
                role,
                &fingerprint(key.public_key()),
                &item_id,
                login,
            );
            self.comment_at(REGISTRY, OWNER, &approve, old + 1, old + 1);
        }
        Agent {
            name: name.into(),
            role,
            key,
            item_id,
            dir,
            _tmp: tmp,
        }
    }

    /// The repo moves to another owner or name: GitHub reports `new` from now on, in every
    /// issue, comment, PR, branch, file and label. The signed messages stay as they are, so
    /// they still carry the old name inside their signature.
    pub fn rename_repo(&self, new: &str) {
        let mut st = self.st.lock().unwrap();
        let st = &mut *st;
        let old = st
            .issues
            .first()
            .map_or(REPO.to_string(), |i| i.repo.clone());
        st.moved_from.push((old.clone(), new.to_string()));
        st.comments.iter_mut().for_each(|c| c.repo = new.into());
        st.issues.iter_mut().for_each(|i| i.repo = new.into());
        st.prs.iter_mut().for_each(|p| p.repo = new.into());
        st.branches.iter_mut().for_each(|b| b.0 = new.into());
        st.files = std::mem::take(&mut st.files)
            .into_iter()
            .map(|((_, p), t)| ((new.to_string(), p), t))
            .collect();
        st.file_errors = std::mem::take(&mut st.file_errors)
            .into_iter()
            .map(|((_, p), c)| ((new.to_string(), p), c))
            .collect();
        for v in st.runs.iter_mut().chain(st.checks.iter_mut()) {
            *v = serde_json::from_str(&v.to_string().replace(&old, new)).unwrap();
        }
        st.labels = std::mem::take(&mut st.labels)
            .into_iter()
            .map(|((_, l), c)| ((new.to_string(), l), c))
            .collect();
    }

    /// A file on the default branch of `repo` (after [`FakeBoard::rename_repo`] the file
    /// helpers of the old name do not apply).
    pub fn file_in(&self, repo: &str, path: &str, text: &str) {
        self.st
            .lock()
            .unwrap()
            .files
            .insert((repo.to_string(), path.to_string()), text.to_string());
    }

    /// The agent's config now names `repo` as one more repo of the initiative, after the main
    /// repo.
    pub fn add_agent_repo(&self, who: &Agent, repo: &str) {
        let cd = ConfigDir(who.dir.clone());
        let mut a = cd.load_agent_auto(None).unwrap();
        a.board.repos.push(repo.to_string());
        cd.save_agent(&a).unwrap();
    }

    /// The agent's config now names `repo` as its main repo (the host config change of the
    /// runbook).
    pub fn retarget_agent(&self, who: &Agent, repo: &str) {
        let cd = ConfigDir(who.dir.clone());
        let mut a = cd.load_agent_auto(None).unwrap();
        a.board.repos = vec![repo.to_string()];
        cd.save_agent(&a).unwrap();
    }

    /// A config dir with the board file of the owner for the main repo `repo`.
    pub fn owner_dir_for(&self, repo: &str) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            ConfigDir(tmp.path().to_path_buf()).board_config_path(INITIATIVE),
            BOARD_TOML.replace(REPO, repo),
        )
        .unwrap();
        tmp
    }

    /// A config dir with the board file of the owner (for `audit` and `status`).
    pub fn owner_dir(&self) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            ConfigDir(tmp.path().to_path_buf()).board_config_path(INITIATIVE),
            BOARD_TOML,
        )
        .unwrap();
        tmp
    }

    /// A message that `from` signed with `key`, as a comment by the owner's account (agents
    /// share the owner's token in this setup), created 30 s ago. Returns `(id, text)`.
    pub fn signed(
        &self,
        key: &PrivateKey,
        from: &str,
        to: &str,
        kind: Kind,
        issue: u64,
        body: &str,
    ) -> (u64, String) {
        self.signed_at(key, from, to, kind, issue, body, now_epoch() - 30)
    }

    /// A message that was signed at `ts_epoch` and posted as a comment created 30 s ago: with an
    /// old `ts` it is a copy of an old message (the replay window refuses it).
    #[allow(clippy::too_many_arguments)]
    pub fn signed_with_ts(
        &self,
        key: &PrivateKey,
        from: &str,
        to: &str,
        kind: Kind,
        issue: u64,
        body: &str,
        ts_epoch: i64,
    ) -> u64 {
        let text = sign_ts(key, issue, from, to, kind, body, ts_epoch);
        let created = now_epoch() - 30;
        self.comment_at(issue, OWNER, &text, created, created)
    }

    /// Like [`FakeBoard::signed`], but created now: newer than any cursor that an earlier
    /// `poll` wrote.
    pub fn signed_now(
        &self,
        key: &PrivateKey,
        from: &str,
        to: &str,
        kind: Kind,
        issue: u64,
        body: &str,
    ) -> (u64, String) {
        self.signed_at(key, from, to, kind, issue, body, now_epoch())
    }

    #[allow(clippy::too_many_arguments)]
    fn signed_at(
        &self,
        key: &PrivateKey,
        from: &str,
        to: &str,
        kind: Kind,
        issue: u64,
        body: &str,
        created: i64,
    ) -> (u64, String) {
        let text = sign_ts(key, issue, from, to, kind, body, created);
        (self.comment_at(issue, OWNER, &text, created, created), text)
    }

    /// A message about the comment `re` of the same issue, signed `ago` seconds ago. Returns the id.
    #[allow(clippy::too_many_arguments)]
    pub fn signed_re_ago(
        &self,
        key: &PrivateKey,
        from: &str,
        to: &str,
        kind: Kind,
        issue: u64,
        re: u64,
        body: &str,
        ago: i64,
    ) -> u64 {
        let created = now_epoch() - ago;
        let re = Re::Comment { issue, comment: re };
        let text = sign_ts_re(key, issue, from, to, kind, re, body, created);
        self.comment_at(issue, OWNER, &text, created, created)
    }

    /// Put a file on the default branch of `repo` (`GET contents` serves it).
    pub fn set_file(&self, repo: &str, path: &str, text: &str) {
        let mut st = self.st.lock().unwrap();
        st.file_errors.remove(&(repo.into(), path.into()));
        st.files.insert((repo.into(), path.into()), text.into());
    }

    /// Make `GET contents` of a file answer with an HTTP error status.
    pub fn fail_file(&self, repo: &str, path: &str, status: u16) {
        self.st
            .lock()
            .unwrap()
            .file_errors
            .insert((repo.into(), path.into()), status);
    }

    /// The account `login` has the user id `id`: its comments, `GET /user` for it as the token,
    /// and `GET /users/{login}` (a user) name this id. A later call changes the id: the login now
    /// belongs to another account.
    pub fn set_user_id(&self, login: &str, id: u64) {
        self.st
            .lock()
            .unwrap()
            .user_ids
            .insert(login.to_ascii_lowercase(), id);
    }

    /// The login of the token (`GET /user`). Default: the owner.
    pub fn set_viewer(&self, login: &str) {
        self.st.lock().unwrap().viewer = login.to_string();
    }

    /// The scopes header of every answer, as GitHub sends it for a classic token.
    pub fn set_scopes(&self, scopes: &str) {
        self.st.lock().unwrap().scopes = Some(scopes.to_string());
    }

    /// From now on a comment that a POST creates gets `created_at` and `updated_at` `secs` late,
    /// as from a GitHub with a wrong clock.
    /// From now on an issue with `n` comments refuses a new comment with the HTTP 403 and the
    /// text of GitHub for an issue with 2500 comments. `None` lifts the limit.
    pub fn set_comment_limit(&self, n: Option<usize>) {
        self.st.lock().unwrap().comment_limit = n;
    }

    /// The next comment that the CLI posts in `issue` comes too late: the owner comments
    /// `others` (`(issue, body)`, created now) land just before it.
    pub fn before_next_post(&self, issue: u64, others: &[(u64, &str)]) {
        self.st.lock().unwrap().before_post.push((
            issue,
            others.iter().map(|(n, b)| (*n, b.to_string())).collect(),
        ));
    }

    /// The comment `comment` is deleted just before the next comment that the CLI posts in
    /// `issue` (somebody with Write access was faster).
    pub fn delete_before_next_post(&self, issue: u64, comment: u64) {
        self.st
            .lock()
            .unwrap()
            .delete_before_post
            .push((issue, comment));
    }

    /// Every comment that the CLI posts in `issue` answers 500.
    pub fn fail_posts_in(&self, issue: u64) {
        self.st.lock().unwrap().fail_posts_in = Some(issue);
    }

    /// The next comment that the CLI posts is stored, but its answer is a 500: the fault of a
    /// GitHub that applied the write and then failed.
    pub fn lose_answer_of_next_post(&self) {
        self.st.lock().unwrap().lose_post_answer = true;
    }

    /// After the next comment that the CLI posts, every list of the comments of an issue
    /// answers 500.
    pub fn fail_comment_lists_after_next_post(&self) {
        self.st.lock().unwrap().fail_lists_after_post = (true, false);
    }

    /// The body of the issue `number` of the main repo.
    pub fn issue_body(&self, number: u64) -> String {
        let st = self.st.lock().unwrap();
        st.issues
            .iter()
            .find(|i| i.repo == REPO && i.number == number)
            .expect("the issue")
            .body
            .clone()
    }

    /// Close the issue `number` and give it the title `title`, as an account with Write can.
    pub fn close_and_rename(&self, number: u64, title: &str) {
        let mut st = self.st.lock().unwrap();
        let i = st
            .issues
            .iter_mut()
            .find(|i| i.repo == REPO && i.number == number)
            .expect("the issue");
        i.state = "closed";
        i.title = title.to_string();
    }

    /// The open issues of the main repo with the label `label`: `(number, title, locked)`.
    pub fn issues_labelled(&self, label: &str) -> Vec<(u64, String, bool)> {
        let st = self.st.lock().unwrap();
        st.issues
            .iter()
            .filter(|i| i.repo == REPO && i.labels.iter().any(|l| l == label))
            .map(|i| (i.number, i.title.clone(), i.locked))
            .collect()
    }

    pub fn post_late(&self, secs: i64) {
        self.st.lock().unwrap().post_late = secs;
    }

    /// From now on every `PATCH` of a comment fails with 500 and changes nothing.
    pub fn fail_comment_patch(&self) {
        self.st.lock().unwrap().fail_comment_patch = true;
    }

    /// `permissions.push` of `GET repos/{r}`.
    pub fn set_push(&self, push: bool) {
        self.st.lock().unwrap().push = push;
    }

    /// The board query fails with this GraphQL error.
    pub fn fail_board(&self, message: &str) {
        self.st.lock().unwrap().board_error = Some(message.to_string());
    }

    /// The board query fails with this raw GraphQL `errors` array (to give an error `type`).
    pub fn fail_board_errors(&self, errors: Value) {
        self.st.lock().unwrap().board_errors = Some(errors);
    }

    /// A single-select write of `value` (for example `Done`) fails with a GraphQL error; `None`
    /// lets it pass again.
    pub fn fail_select_write(&self, value: Option<&str>) {
        self.fail_select_write_after(value, 0);
    }

    /// Every clear of a field value (for example the Agent) fails with a GraphQL error while `on`.
    pub fn fail_clear_write(&self, on: bool) {
        self.st.lock().unwrap().fail_clear = on;
    }

    /// Like [`Self::fail_select_write`], but the first `pass` writes of `value` succeed.
    pub fn fail_select_write_after(&self, value: Option<&str>, pass: u32) {
        let mut st = self.st.lock().unwrap();
        st.fail_select_value = value.map(str::to_string);
        st.fail_select_pass = pass;
    }

    /// The item listing leaves this item out for its next `listings` requests, as the lagging
    /// listing of GitHub does. Reading the item by id still works.
    pub fn unlist_item(&self, id: &str, listings: usize) {
        self.st
            .lock()
            .unwrap()
            .unlisted
            .insert(id.to_string(), listings);
    }

    /// The next option write (`updateProjectV2Field`) also sets `field` of `item` to `value`:
    /// a change behind crewboard in the middle of a run.
    pub fn flip_on_options_write(&self, item: &str, field: &str, value: &str) {
        self.st.lock().unwrap().flip_on_options_write.push((
            item.to_string(),
            field.to_string(),
            value.to_string(),
        ));
    }

    /// The next option write (`updateProjectV2Field`) also renames the option `from` to `to`
    /// behind the request, which the read-back must catch.
    pub fn rename_on_options_write(&self, from: &str, to: &str) {
        self.st
            .lock()
            .unwrap()
            .rename_on_options_write
            .push((from.to_string(), to.to_string()));
    }

    /// After `skip` reads of `item` by id, set `field` of it to `value`: a change behind the
    /// command between its first read and a later one.
    pub fn flip_after_item_reads(&self, item: &str, field: &str, value: &str, skip: u32) {
        self.st.lock().unwrap().flip_after_item_reads.push((
            item.to_string(),
            field.to_string(),
            value.to_string(),
            skip,
        ));
    }

    /// After `skip` reads of `item` by id, archive it ([`FakeBoard::archive_item`]): the owner
    /// archives the item between the first read of a command and a later one.
    pub fn archive_after_item_reads(&self, item: &str, skip: u32) {
        self.st
            .lock()
            .unwrap()
            .archive_after_item_reads
            .push((item.to_string(), skip));
    }

    /// The next `times` option writes (`updateProjectV2Field`) lose the option that they create:
    /// a concurrent writer replaced the whole list right after the write.
    pub fn drop_new_option_on_write(&self, times: u32) {
        self.st.lock().unwrap().drop_new_option_on_write = times;
    }

    /// The built-in workflows of the project: `(name, enabled)`.
    pub fn set_workflows(&self, list: &[(&str, bool)]) {
        self.st.lock().unwrap().workflows = Ok(list
            .iter()
            .enumerate()
            .map(|(i, (n, e))| (format!("PVTW_{}", i + 1), n.to_string(), *e))
            .collect());
    }

    /// The six built-in workflows of a new project, all on, as GitHub makes them.
    pub fn set_default_workflows(&self) {
        self.set_workflows(&[
            ("Auto-add sub-issues to project", true),
            ("Auto-close issue", true),
            ("Item added to project", true),
            ("Item closed", true),
            ("Pull request linked to issue", true),
            ("Pull request merged", true),
        ]);
    }

    /// The names of the workflows that are on the project now, in order.
    pub fn workflow_names(&self) -> Vec<String> {
        match &self.st.lock().unwrap().workflows {
            Ok(l) => l.iter().map(|(_, n, _)| n.clone()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The names of the workflows that were deleted by the mutation, in order.
    pub fn workflows_deleted(&self) -> Vec<String> {
        self.st.lock().unwrap().workflows_deleted.clone()
    }

    /// `deleteProjectV2Workflow` fails with this GraphQL error.
    pub fn fail_workflow_delete(&self, message: &str) {
        self.st.lock().unwrap().fail_workflow_delete = Some(message.to_string());
    }

    /// The `workflows` query fails with this GraphQL error, as for a token without the scope.
    pub fn fail_workflows(&self, message: &str) {
        self.st.lock().unwrap().workflows = Err(message.to_string());
    }

    /// Append a `project_v2_item_status_changed` event by `actor` to the timeline of an issue.
    pub fn status_changed_by(&self, issue: u64, actor: &str) {
        self.st
            .lock()
            .unwrap()
            .timelines
            .entry(issue)
            .or_default()
            .push(json!({
                "event": "project_v2_item_status_changed",
                "actor": {"login": actor, "type": "Bot"},
                "created_at": format_ts(now_epoch()),
            }));
    }

    /// The number of timeline reads so far.
    pub fn timeline_reads(&self) -> usize {
        self.requests()
            .iter()
            .filter(|r| r.method == "GET" && r.path.contains("/timeline"))
            .count()
    }

    /// The board file the agents of this fake were made with (`FakeBoard::agent`).
    pub fn board_toml() -> &'static str {
        BOARD_TOML
    }

    // ---- the CLI -------------------------------------------------------------------

    /// Run the CLI against this fake. `dir` is the config dir.
    pub fn run(&self, dir: &Path, args: &[&str]) -> Out {
        let o = Command::new(env!("CARGO_BIN_EXE_crewboard"))
            .env_remove("CREWBOARD_WAKE")
            .arg("--config-dir")
            .arg(dir)
            .args(args)
            .env("CREWBOARD_API_BASE", self.base())
            // the confirm commands take standard input as a terminal (a test seam of debug builds)
            .env("CREWBOARD_TEST_TERMINAL", "1")
            .env("GH_TOKEN", "ghp_faketoken")
            // what the own `gh auth token` of the owner prints (owner commands)
            .env(crewboard::github::TEST_GH_AUTH_TOKEN_ENV, "ghp_faketoken")
            .env_remove("GITHUB_TOKEN")
            .output()
            .expect("run crewboard");
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).to_string(),
            stderr: String::from_utf8_lossy(&o.stderr).to_string(),
        }
    }

    /// [`FakeBoard::run`] with extra environment variables and a working directory.
    pub fn run_env(&self, dir: &Path, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Out {
        let o = Command::new(env!("CARGO_BIN_EXE_crewboard"))
            .env_remove("CREWBOARD_WAKE")
            .arg("--config-dir")
            .arg(dir)
            .args(args)
            .current_dir(cwd)
            .env("CREWBOARD_API_BASE", self.base())
            // the confirm commands take standard input as a terminal (a test seam of debug builds)
            .env("CREWBOARD_TEST_TERMINAL", "1")
            .env("GH_TOKEN", "ghp_faketoken")
            // what the own `gh auth token` of the owner prints (owner commands)
            .env(crewboard::github::TEST_GH_AUTH_TOKEN_ENV, "ghp_faketoken")
            .env_remove("GITHUB_TOKEN")
            .envs(env.iter().copied())
            .output()
            .expect("run crewboard");
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).to_string(),
            stderr: String::from_utf8_lossy(&o.stderr).to_string(),
        }
    }

    /// `poll --json` of an agent. Returns the parsed last line and the exit code.
    pub fn poll_json(&self, who: &Agent) -> (Value, i32) {
        let o = self.run(&who.dir, &["poll", "--json"]);
        let last = o.stdout.lines().last().unwrap_or("").to_string();
        let v: Value = serde_json::from_str(&last)
            .unwrap_or_else(|e| panic!("poll --json is not JSON ({e}): {}", o.all()));
        (v, o.code)
    }
}

/// Sign a message of `issue` in the fake repo.
pub fn sign(key: &PrivateKey, issue: u64, from: &str, to: &str, kind: Kind, body: &str) -> String {
    sign_ts(key, issue, from, to, kind, body, now_epoch())
}

/// Like [`sign`], with the signed `ts` of `ts_epoch` (Unix seconds). A message is fresh when its
/// `ts` is inside the replay window of the creation time of its comment.
pub fn sign_ts(
    key: &PrivateKey,
    issue: u64,
    from: &str,
    to: &str,
    kind: Kind,
    body: &str,
    ts_epoch: i64,
) -> String {
    sign_ts_re(key, issue, from, to, kind, Re::None, body, ts_epoch)
}

/// [`sign_ts`] with a `re` that names the comment answered.
#[allow(clippy::too_many_arguments)]
pub fn sign_ts_re(
    key: &PrivateKey,
    issue: u64,
    from: &str,
    to: &str,
    kind: Kind,
    re: Re,
    body: &str,
    ts_epoch: i64,
) -> String {
    let issue_ref = IssueRef::parse(&format!("{REPO}#{issue}")).unwrap();
    sign_message(
        key,
        &issue_ref,
        Outgoing {
            from: AgentName::parse(from).unwrap(),
            to: To::parse(to).unwrap(),
            kind,
            re,
            ts: Timestamp::parse(&format_ts(ts_epoch)).unwrap(),
        },
        body,
    )
    .unwrap()
    .to_comment()
}

// ---- endpoints ---------------------------------------------------------------------

/// The answer of a failure that a test injected ([`FakeBoard::fail_once`], `fail_later`). It is
/// a 400: an error that the CLI does not repair by itself, so the command sees the failed call.
/// A 500 is a transient failure, which the CLI tries again: one 500 fails nothing
/// ([`FakeBoard::fail_once_500`] injects that one).
fn injected_failure(st: &mut State, r: &Req) -> Option<Resp> {
    let fail_with = |status: u16| {
        Some(Resp::json(
            status,
            r#"{"message":"fake: injected failure"}"#,
        ))
    };
    let fail = || fail_with(400);
    if let Some(k) = st
        .fail_later
        .iter()
        .position(|(m, p, _)| *m == r.method && r.path.contains(p.as_str()))
    {
        if st.fail_later[k].2 == 0 {
            st.fail_later.remove(k);
            return fail();
        }
        st.fail_later[k].2 -= 1;
    }
    let k = st.fail_once.iter().position(|(m, p, b, _)| {
        *m == r.method && r.path.contains(p.as_str()) && r.body.contains(b.as_str())
    })?;
    let (_, _, _, status) = st.fail_once.remove(k);
    fail_with(status)
}

fn route(st: &mut State, r: &Req) -> Resp {
    // REST follows the redirect of a repo that moved; GraphQL by owner and name does not
    let moved = st.moved_from.iter().find_map(|(old, new)| {
        r.path
            .strip_prefix(&format!("/repos/{old}"))
            .filter(|rest| rest.is_empty() || rest.starts_with(['/', '?']))
            .map(|rest| format!("/repos/{new}{rest}"))
    });
    let redirected;
    let r = match moved {
        Some(path) => {
            redirected = Req { path, ..r.clone() };
            &redirected
        }
        None => r,
    };
    if let Some(fail) = injected_failure(st, r) {
        return fail;
    }
    let (path, query) = r.path.split_once('?').unwrap_or((&r.path, ""));
    let seg: Vec<&str> = path.split('/').collect();
    match (r.method.as_str(), seg.as_slice()) {
        ("GET", ["", "user"]) => get_user(st),
        ("GET", ["", "users", login]) => get_login(st, login),
        ("GET", ["", "repos", _, _, "collaborators", login, "permission"]) => {
            get_permission(st, r, login)
        }
        ("GET", ["", "rate_limit"]) => get_rate_limit(),
        ("POST", ["", "graphql"]) => graphql(st, r),
        ("GET", ["", "repos", o, n, "issues", "comments"]) => {
            get_comment_feed(st, &format!("{o}/{n}"), query, r.if_none_match.as_deref())
        }
        ("GET", ["", "repos", o, n, "issues", num, "comments"]) => {
            get_issue_comments(st, &format!("{o}/{n}"), num, query)
        }
        ("GET", ["", "repos", _, _, "issues", num, "timeline"]) => {
            let n: u64 = num.parse().unwrap_or(0);
            ok(Value::Array(
                st.timelines.get(&n).cloned().unwrap_or_default(),
            ))
        }
        ("POST", ["", "repos", o, n, "issues", num, "comments"]) => {
            post_issue_comment(st, &format!("{o}/{n}"), num, &r.body)
        }
        ("GET", ["", "repos", o, n, "issues"]) => get_issue_list(st, &format!("{o}/{n}"), query),
        ("GET", ["", "repos", o, n]) => tickets::get_repo(st, &format!("{o}/{n}")),
        ("POST", ["", "repos", o, n, "issues"]) => {
            tickets::post_issue(st, &format!("{o}/{n}"), &r.body)
        }
        ("GET", ["", "repos", o, n, "issues", num]) => {
            tickets::get_issue(st, &format!("{o}/{n}"), num)
        }
        ("PATCH", ["", "repos", o, n, "issues", num]) => {
            tickets::patch_issue(st, &format!("{o}/{n}"), num, &r.body)
        }
        ("PUT", ["", "repos", _, _, "issues", n, "lock"]) => tickets::lock_issue(st, n),
        ("DELETE", ["", "repos", o, n, "issues", "comments", id]) => {
            tickets::delete_comment(st, &format!("{o}/{n}"), id)
        }
        ("PATCH", ["", "repos", o, n, "issues", "comments", id]) => {
            patch_comment(st, &format!("{o}/{n}"), id, &r.body)
        }
        (m @ ("POST" | "GET"), ["", "repos", o, n, "labels", rest @ ..]) => {
            tickets::repo_labels(st, m, &format!("{o}/{n}"), rest, &r.body)
        }
        ("POST", ["", "repos", o, n, "issues", num, "labels"]) => {
            tickets::add_issue_label(st, &format!("{o}/{n}"), num, &r.body)
        }
        ("DELETE", ["", "repos", o, n, "issues", num, "labels", name]) => {
            tickets::remove_issue_label(st, &format!("{o}/{n}"), num, name)
        }
        ("GET", ["", "repos", o, n, "pulls"]) => {
            tickets::get_pull_list(st, &format!("{o}/{n}"), query)
        }
        ("POST", ["", "repos", o, n, "pulls"]) => {
            project::post_pull(st, &format!("{o}/{n}"), &r.body)
        }
        ("GET", ["", "orgs", _, "projectsV2", _, "fields"]) => project::get_rest_fields(st),
        ("POST", ["", "orgs", _, "projectsV2", _, "views"]) => project::post_view(st, &r.body),
        (
            "GET",
            [
                "",
                "repos",
                o,
                n,
                "git",
                "matching-refs",
                "heads",
                prefix @ ..,
            ],
        ) => tickets::get_matching_refs(st, &format!("{o}/{n}"), &prefix.join("/")),
        ("GET", ["", "repos", o, n, "git", "ref", "heads", branch @ ..]) => {
            project::get_ref(st, &format!("{o}/{n}"), &branch.join("/"))
        }
        ("POST", ["", "repos", o, n, "git", "refs"]) => {
            project::post_ref(st, &format!("{o}/{n}"), &r.body)
        }
        ("PUT", ["", "repos", o, n, "contents", file @ ..]) => {
            project::put_contents(st, &format!("{o}/{n}"), &file.join("/"), &r.body)
        }
        ("GET", ["", "repos", o, n, "pulls", num]) => {
            tickets::get_pull(st, &format!("{o}/{n}"), num)
        }
        ("GET", ["", "repos", o, n, "compare", spec @ ..]) => {
            tickets::get_compare(st, &format!("{o}/{n}"), &spec.join("/"))
        }
        ("GET", ["", "repos", o, n, "pulls", num, "files"]) => {
            let resp = tickets::get_pull_files(st, &format!("{o}/{n}"), num, query);
            tickets::move_head_after_files(st, num);
            resp
        }
        ("PUT", ["", "repos", o, n, "pulls", num, "merge"]) => {
            tickets::put_merge(st, &format!("{o}/{n}"), num, &r.body)
        }
        ("DELETE", ["", "repos", o, n, "git", "refs", "heads", branch @ ..]) => {
            tickets::delete_branch(st, &format!("{o}/{n}"), &branch.join("/"))
        }
        ("GET", ["", "repos", o, n, "contents", file @ ..]) => {
            tickets::get_contents(st, &format!("{o}/{n}"), &file.join("/"), query)
        }
        ("GET", ["", "repos", o, n, "commits"]) => {
            tickets::get_commits(st, &format!("{o}/{n}"), query)
        }
        ("GET", ["", "repos", _, _, "actions", "runs"]) => tickets::get_workflow_runs(st, query),
        ("GET", ["", "repos", o, n, "actions", "runs", id]) => {
            tickets::get_workflow_run(st, &format!("{o}/{n}"), id)
        }
        ("GET", ["", "repos", _, _, "commits", sha, "check-runs"]) => {
            tickets::get_check_runs(st, sha)
        }
        ("GET", ["", "repos", _, _, "commits", sha, "status"]) => tickets::get_combined_status(sha),
        ("GET", ["", "repos", _, _, "commits", _, "statuses"]) => tickets::get_statuses(),
        (
            "GET",
            [
                "",
                "repos",
                _,
                _,
                "branches",
                _,
                "protection",
                "required_status_checks",
            ],
        ) => tickets::get_required_checks(),
        ("GET", ["", "repos", _, _, "branches", b]) => tickets::get_branch(st, b),
        ("GET", ["", "repos", _, _, "rules", "branches", _]) => tickets::get_branch_rules(st),
        ("GET", ["", "repos", _, _, "rulesets"]) => tickets::list_rulesets(st),
        ("POST", ["", "repos", _, _, "rulesets"]) => tickets::post_ruleset(st, &r.body),
        _ => no_handler(st, r),
    }
}

/// The list endpoints that [`FakeBoard::page_lists`] cuts into pages.
fn pageable(path: &str) -> bool {
    let seg: Vec<&str> = path.split('/').collect();
    matches!(
        seg.as_slice(),
        ["", "repos", _, _, "pulls"]
            | ["", "repos", _, _, "issues"]
            | ["", "repos", _, _, "issues", _, "timeline"]
            | ["", "orgs", _, "projectsV2", _, "fields"]
    )
}

/// The comment list of one issue, which [`FakeBoard::page_issue_comments`] cuts into pages.
fn is_issue_comments(path: &str) -> bool {
    let seg: Vec<&str> = path.split('/').collect();
    matches!(seg.as_slice(), ["", "repos", _, _, "issues", n, "comments"] if n.parse::<u64>().is_ok())
}

/// The commit list of a repo, which [`FakeBoard::page_commits`] cuts into pages.
fn is_commit_list(path: &str) -> bool {
    let seg: Vec<&str> = path.split('/').collect();
    matches!(seg.as_slice(), ["", "repos", _, _, "commits"])
}

/// Page `page=` (default 1) of a list answer of a path that `wanted` names, `size` items, with
/// the link to the next page while more are left. Any other answer stays as it is.
fn one_page(base: &str, r: &Req, resp: Resp, size: usize, wanted: fn(&str) -> bool) -> Resp {
    let (path, query) = r.path.split_once('?').unwrap_or((&r.path, ""));
    if r.method != "GET" || resp.status != 200 || !wanted(path) {
        return resp;
    }
    let Ok(Value::Array(all)) = serde_json::from_str::<Value>(&resp.body) else {
        return resp;
    };
    let page: usize = query
        .split('&')
        .find_map(|p| p.strip_prefix("page="))
        .and_then(|p| p.parse().ok())
        .unwrap_or(1)
        .max(1);
    let items: Vec<Value> = all
        .iter()
        .skip((page - 1) * size)
        .take(size)
        .cloned()
        .collect();
    let mut out = Resp {
        status: 200,
        body: Value::Array(items).to_string(),
        headers: resp.headers,
    };
    if all.len() > page * size {
        let mut q: Vec<String> = query
            .split('&')
            .filter(|p| !p.is_empty() && !p.starts_with("page="))
            .map(str::to_string)
            .collect();
        q.push(format!("page={}", page + 1));
        out.headers.push((
            "link".into(),
            format!("<{base}{path}?{}>; rel=\"next\"", q.join("&")),
        ));
    }
    out
}

/// A request that no handler knows: recorded, and answered with 501.
fn no_handler(st: &mut State, r: &Req) -> Resp {
    st.unhandled.push(format!("{} {}", r.method, r.path));
    Resp::json(
        501,
        &json!({"message": format!("fake: no handler for {} {}", r.method, r.path)}).to_string(),
    )
}

/// `GET repos/{r}/collaborators/{login}/permission`: write for a user of
/// [`FakeBoard::add_user`]; no handler for any other login.
fn get_permission(st: &mut State, r: &Req, login: &str) -> Resp {
    if st.users.iter().any(|u| u == login) {
        return ok(json!({"permission": "write"}));
    }
    no_handler(st, r)
}

fn ok(v: Value) -> Resp {
    Resp::json(200, &v.to_string())
}

/// `GET /user`
fn get_user(st: &State) -> Resp {
    ok(
        json!({"login": st.viewer, "id": user_id(st, &st.viewer), "type": "User", "node_id": "U_fake"}),
    )
}

/// The user id of `login`: the one of [`FakeBoard::set_user_id`], else `default`.
fn user_id_or(st: &State, login: &str, default: u64) -> u64 {
    st.user_ids
        .get(&login.to_ascii_lowercase())
        .copied()
        .unwrap_or(default)
}

/// The user id of `login`: the one of [`FakeBoard::set_user_id`], else 1 for the owner and 2
/// for any other login (so that `init` pins the owner, and an agent's token is not the owner's).
fn user_id(st: &State, login: &str) -> u64 {
    let default = if login.eq_ignore_ascii_case(OWNER) {
        1
    } else {
        2
    };
    user_id_or(st, login, default)
}

/// The user id of the account `login` that merged a PR: the one of [`FakeBoard::set_user_id`],
/// else the id of the owner for the owner, else 3.
fn merger_id(st: &State, login: &str) -> u64 {
    let default = if login.eq_ignore_ascii_case(OWNER) {
        1
    } else {
        3
    };
    user_id_or(st, login, default)
}

/// `GET /users/{login}`: a user of [`FakeBoard::add_user`], else the owner of the project.
fn get_login(st: &State, login: &str) -> Resp {
    if login.eq_ignore_ascii_case(OWNER) {
        return get_owner(login, user_id(st, login));
    }
    if let Some(id) = st.user_ids.get(&login.to_ascii_lowercase()) {
        return ok(
            json!({"login": login, "id": id, "type": "User", "node_id": format!("U_{login}")}),
        );
    }
    if st.users.iter().any(|u| u == login) {
        return ok(
            json!({"login": login, "id": 3, "type": "User", "node_id": format!("U_{login}")}),
        );
    }
    get_owner(login, 2)
}

/// `GET /users/{login}`: the owner of the project (an organisation in the fake; its `id` is the
/// user id of the token of the owner, so that a pinned `owner_id` matches it).
fn get_owner(login: &str, id: u64) -> Resp {
    ok(json!({"login": login, "id": id, "type": "Organization", "node_id": "O_fake"}))
}

/// `GET /rate_limit`
fn get_rate_limit() -> Resp {
    let res = json!({"limit": 5000, "remaining": 4999, "used": 1, "reset": now_epoch() + 3600});
    ok(json!({"resources": {"core": res, "graphql": res}, "rate": res}))
}

fn comment_json(st: &State, c: &Comment) -> Value {
    json!({
        "id": c.id,
        "node_id": format!("IC_{}", c.id),
        "url": format!("{}/repos/{}/issues/comments/{}", st.base, c.repo, c.id),
        "html_url": format!("{}/{}/issues/{}#issuecomment-{}", st.base, c.repo, c.issue, c.id),
        "issue_url": format!("{}/repos/{}/issues/{}", st.base, c.repo, c.issue),
        "user": {"login": c.login, "id": user_id(st, &c.login), "type": "User"},
        "created_at": format_ts(c.created),
        "updated_at": format_ts(c.updated),
        "author_association": "OWNER",
        "body": c.body,
    })
}

/// `GET /repos/{repo}/issues/{n}/comments`: oldest first. A flooded issue
/// ([`FakeBoard::flood_comments`]) names a next page on every page: the comments on the first,
/// none after it.
fn get_issue_comments(st: &State, repo: &str, num: &str, query: &str) -> Resp {
    if st.fail_lists_after_post.1 {
        return Resp::json(500, r#"{"message":"Server Error"}"#);
    }
    let n: u64 = num.parse().unwrap_or(0);
    let page: u64 = query
        .split('&')
        .find_map(|p| p.strip_prefix("page="))
        .and_then(|p| p.parse().ok())
        .unwrap_or(1);
    let list: Vec<Value> = st
        .comments
        .iter()
        // with `page_issue_comments` the pager cuts the whole list
        .filter(|c| c.repo == repo && c.issue == n && (page == 1 || st.issue_page_size.is_some()))
        .map(|c| comment_json(st, c))
        .collect();
    let mut resp = ok(Value::Array(list));
    if st.flooded.iter().any(|(r, i)| r == repo && *i == n) {
        resp.headers.push((
            "link".into(),
            format!(
                "<{}/repos/{repo}/issues/{n}/comments?per_page=100&page={}>; rel=\"next\"",
                st.base,
                page + 1
            ),
        ));
    }
    resp
}

/// `POST /repos/{repo}/issues/{n}/comments`: the comment is by the token user.
fn post_issue_comment(st: &mut State, repo: &str, num: &str, body: &str) -> Resp {
    let n: u64 = num.parse().unwrap_or(0);
    let text = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("body").and_then(Value::as_str).map(str::to_string));
    let Some(text) = text else {
        return Resp::json(422, r#"{"message":"Validation Failed"}"#);
    };
    if st.fail_posts_in == Some(n) {
        return Resp::json(500, r#"{"message":"Server Error"}"#);
    }
    if let Some(i) = st
        .delete_before_post
        .iter()
        .position(|(issue, _)| *issue == n)
    {
        let (_, gone) = st.delete_before_post.remove(i);
        st.comments.retain(|c| c.id != gone);
    }
    if let Some(i) = st.before_post.iter().position(|(issue, _)| *issue == n) {
        let (_, others) = st.before_post.remove(i);
        let now = now_epoch();
        for (issue, body) in others {
            let id = st.next_comment;
            st.next_comment += 1;
            st.comments.push(Comment {
                id,
                repo: repo.into(),
                issue,
                login: OWNER.into(),
                body,
                created: now,
                updated: now,
                editors: Vec::new(),
            });
        }
    }
    if let Some(limit) = st.comment_limit
        && st
            .comments
            .iter()
            .filter(|c| c.repo == repo && c.issue == n)
            .count()
            >= limit
    {
        return Resp::json(
            403,
            r#"{"message":"Commenting is disabled on issues with more than 2500 comments"}"#,
        );
    }
    let now = now_epoch() + st.post_late;
    let c = Comment {
        id: st.next_comment,
        repo: repo.into(),
        issue: n,
        login: st.viewer.clone(),
        body: text,
        created: now,
        updated: now,
        editors: Vec::new(),
    };
    st.next_comment += 1;
    let v = comment_json(st, &c);
    st.comments.push(c);
    if st.fail_lists_after_post.0 {
        st.fail_lists_after_post = (false, true);
    }
    if st.lose_post_answer {
        st.lose_post_answer = false;
        return Resp::json(500, r#"{"message":"Server Error"}"#);
    }
    Resp::json(201, &v.to_string())
}

/// `PATCH /repos/{repo}/issues/comments/{id}`: a new body by the viewer, `updated_at` now (at
/// least one second after the creation, as an edit on GitHub shows).
fn patch_comment(st: &mut State, repo: &str, id: &str, body: &str) -> Resp {
    if st.fail_comment_patch {
        return Resp::json(500, r#"{"message":"Server Error"}"#);
    }
    let id: u64 = id.parse().unwrap_or(0);
    let text = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("body").and_then(Value::as_str).map(str::to_string));
    let Some(text) = text else {
        return Resp::json(422, r#"{"message":"Validation Failed"}"#);
    };
    let viewer = st.viewer.clone();
    let Some(c) = st
        .comments
        .iter_mut()
        .find(|c| c.repo == repo && c.id == id)
    else {
        return Resp::json(404, r#"{"message":"Not Found"}"#);
    };
    c.body = text;
    c.updated = now_epoch().max(c.created + 1);
    c.editors.push(viewer);
    let c = c.clone();
    Resp::json(200, &comment_json(st, &c).to_string())
}

/// `GET /repos/{repo}/issues/comments?since=...&sort=updated&direction=...`: the feed of the
/// comments that changed at or after `since`, by the time of the last change: newest first
/// with `direction=desc` (the default of GitHub), oldest first with `direction=asc`. It comes
/// in pages with `Link: rel="next"`, as GitHub sends it: 100 comments (the `per_page` of every
/// request of crewboard), or the size of [`FakeBoard::page_comment_feed`]. The handler cuts the
/// page before it builds the JSON, so a feed of thousands of comments stays fast.
fn get_comment_feed(st: &State, repo: &str, query: &str, if_none_match: Option<&str>) -> Resp {
    let asc = query.split('&').any(|p| p == "direction=asc");
    let size = st.feed_page_size.unwrap_or(100);
    let page: usize = query
        .split('&')
        .find_map(|p| p.strip_prefix("page="))
        .and_then(|p| p.parse().ok())
        .unwrap_or(1)
        .max(1);
    let since = query
        .split('&')
        .find_map(|p| p.strip_prefix("since="))
        .and_then(crewboard::clock::parse_ts)
        .unwrap_or(0);
    let mut list: Vec<&Comment> = st
        .comments
        .iter()
        .filter(|c| c.repo == repo && c.updated >= since)
        .collect();
    list.sort_by_key(|c| (c.updated, c.id));
    if !asc {
        list.reverse();
    }
    let more = list.len() > page * size;
    let items = list.into_iter().skip((page - 1) * size).take(size);
    let mut resp = ok(Value::Array(items.map(|c| comment_json(st, c)).collect()));
    if let Some(left) = st.feed_budget {
        resp.headers
            .push(("x-ratelimit-resource".into(), "core".into()));
        resp.headers
            .push(("x-ratelimit-remaining".into(), left.to_string()));
        resp.headers
            .push(("x-ratelimit-reset".into(), FEED_BUDGET_RESET.to_string()));
    }
    if st.feed_etags {
        // FNV-1a over the page
        let hash = resp.body.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        let tag = format!("\"f{hash:016x}\"");
        if if_none_match == Some(tag.as_str()) {
            return Resp::json(304, "");
        }
        resp.headers.push(("etag".into(), tag));
    }
    if more {
        let mut q: Vec<&str> = query
            .split('&')
            .filter(|p| !p.is_empty() && !p.starts_with("page="))
            .collect();
        let next = format!("page={}", page + 1);
        q.push(&next);
        resp.headers.push((
            "link".into(),
            format!(
                "<{}/repos/{repo}/issues/comments?{}>; rel=\"next\"",
                st.base,
                q.join("&")
            ),
        ));
    }
    resp
}

/// `GET /repos/{repo}/issues?labels=...&state=open`
fn get_issue_list(st: &State, repo: &str, query: &str) -> Resp {
    let label = query
        .split('&')
        .find_map(|p| p.strip_prefix("labels="))
        .map(|l| l.replace("%3A", ":"));
    // GitHub lists open issues unless the query says `state=closed` or `state=all`.
    let state = query
        .split('&')
        .find_map(|p| p.strip_prefix("state="))
        .map(str::to_string);
    let list: Vec<Value> = st
        .issues
        .iter()
        .filter(|i| i.repo == repo)
        .filter(|i| label.as_ref().is_none_or(|l| i.labels.contains(l)))
        .filter(|i| match state.as_deref() {
            Some("open") | None => i.state == "open",
            Some("closed") => i.state == "closed",
            _ => true,
        })
        .map(|i| {
            // As on GitHub, a new comment and a change of the state change `updated_at`. The
            // fake has no clock for an issue: the value is a time made from the comments of
            // the issue and its state.
            let comments = st
                .comments
                .iter()
                .filter(|c| c.repo == i.repo && c.issue == i.number);
            let changes = comments.clone().count() as i64 * 2 + i64::from(i.state == "closed");
            let last = comments.map(|c| c.updated).max().unwrap_or(0);
            json!({
                "number": i.number,
                "node_id": tickets::issue_node(&i.repo, i.number),
                "title": i.title,
                "body": i.body,
                "state": i.state,
                "updated_at": format_ts(last.max(1_700_000_000) + changes),
                "html_url": format!("{}/{}/issues/{}", st.base, i.repo, i.number),
                "labels": i.labels.iter().map(|l| json!({"name": l})).collect::<Vec<_>>(),
            })
        })
        .collect();
    ok(Value::Array(list))
}

fn graphql(st: &mut State, r: &Req) -> Resp {
    let Ok(v) = serde_json::from_str::<Value>(&r.body) else {
        return Resp::json(400, r#"{"message":"Problems parsing JSON"}"#);
    };
    let q = v["query"].as_str().unwrap_or("");
    let vars = &v["variables"];
    let data = if q.contains("updateProjectV2Collaborators") {
        json!({"updateProjectV2Collaborators": {"collaborators": {"totalCount": 1}}})
    } else if q.contains("deleteProjectV2Workflow") {
        if let Some(m) = &st.fail_workflow_delete {
            return graphql_error(m);
        }
        let id = vars["w"].as_str().unwrap_or("");
        let Ok(list) = &mut st.workflows else {
            return graphql_error("workflows are not readable");
        };
        let Some(i) = list.iter().position(|(wid, _, _)| wid == id) else {
            return graphql_error(&format!(
                "Could not resolve to a node with the id of '{id}'"
            ));
        };
        let (_, name, _) = list.remove(i);
        st.workflows_deleted.push(name);
        json!({"deleteProjectV2Workflow": {"deletedWorkflowId": id}})
    } else if q.contains("workflows(") {
        // the built-in project workflows
        match &st.workflows {
            Ok(list) => json!({"organization": {"projectV2": {"workflows": {"nodes":
                list.iter().enumerate().map(|(i, (id, name, on))| json!({
                    "id": id, "number": i + 1, "name": name, "enabled": on
                })).collect::<Vec<_>>()
            }}}}),
            Err(m) => return graphql_error(m),
        }
    } else if let Some(d) = project::graphql(st, q, vars) {
        match d {
            Ok(d) => d,
            Err(m) => return graphql_error(&m),
        }
    } else if q.contains("projectV2(number") {
        if let Some(m) = &st.board_error {
            return graphql_error(m);
        }
        if let Some(e) = &st.board_errors {
            return ok(json!({"data": null, "errors": e}));
        }
        gql_board_load(st)
    } else if q.contains("addProjectV2DraftIssue") {
        // `join` makes the agent item of a new agent
        let id = format!("PVTI_new_{}", st.items.len() + 1);
        st.items.insert(
            id.clone(),
            Item {
                id: id.clone(),
                fields: BTreeMap::new(),
                updated: now_epoch(),
                kind: "DRAFT_ISSUE",
                draft_body: vars["b"].as_str().unwrap_or("").to_string(),
            },
        );
        json!({"addProjectV2DraftIssue": {"projectItem": {"id": id}}})
    } else if q.contains("DraftIssue{id body}") {
        tickets::gql_read_draft(st, vars)
    } else if q.contains("updateProjectV2DraftIssue") {
        match tickets::gql_set_draft_body(st, vars) {
            Ok(d) => d,
            Err(m) => return graphql_error(&m),
        }
    } else if q.contains("addProjectV2ItemById") {
        match tickets::gql_add_issue_item(st, vars) {
            Ok(d) => d,
            Err(m) => return graphql_error(&m),
        }
    } else if (q.contains("clearProjectV2ItemFieldValue")
        || q.contains("updateProjectV2ItemFieldValue"))
        && vars["i"].as_str().is_some_and(|i| st.archived.contains(i))
    {
        // seen on GitHub, 2026-12: a field write to an archived item is refused
        return ok(json!({"data": null, "errors": [{
            "type": "VALIDATION", "message": ARCHIVED_WRITE_ERROR,
        }]}));
    } else if q.contains("clearProjectV2ItemFieldValue") {
        if st.fail_clear {
            return graphql_error("the clear of the field failed");
        }
        match tickets::gql_clear_field(st, vars) {
            Ok(d) => d,
            Err(m) => return graphql_error(&m),
        }
    } else if q.contains("on IssueComment") {
        gql_comment_editors(st, vars)
    } else if q.contains("nodes(ids:") {
        if let Some(message) = &st.item_error {
            return graphql_error(message);
        }
        if st.unresolvable_items
            && let Some(id) = vars["ids"].as_array().and_then(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .find(|id| !st.items.contains_key(*id))
            })
        {
            return graphql_error(&format!(
                "Could not resolve to a node with the global id of '{id}'."
            ));
        }
        if q.contains("body}")
            && let Some(message) = &st.body_read_error
        {
            return graphql_error(message);
        }
        gql_items_by_id(st, vars, q.contains("body"))
    } else if q.contains("updateProjectV2ItemFieldValue") {
        match gql_set_field(st, vars, q.contains("singleSelectOptionId")) {
            Ok(d) => d,
            Err(m) => return graphql_error(&m),
        }
    } else if q.contains("updateProjectV2Field(") {
        match gql_update_field_options(st, vars) {
            Ok(d) => d,
            Err(m) => return graphql_error(&m),
        }
    } else if q.contains("items(first:") {
        gql_item_list(st, q, vars)
    } else {
        st.unhandled.push(format!("graphql {q}"));
        return Resp::json(
            501,
            &json!({"message": "fake: no handler for this GraphQL query"}).to_string(),
        );
    };
    ok(json!({"data": data}))
}

/// The editors query of `feed::resolve_owner_edits`: the author, `editor` (the last editor) and
/// `userContentEdits` (every edit), each with the user id of its login (`databaseId`).
fn gql_comment_editors(st: &State, vars: &Value) -> Value {
    let nodes: Vec<Value> = vars["ids"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|id| {
            let id = id.as_str().unwrap_or("");
            match st
                .comments
                .iter()
                .find(|c| format!("IC_{}", c.id) == id)
            {
                None => Value::Null,
                Some(c) => {
                    let user = |l: &String| json!({"login": l, "databaseId": user_id(st, l)});
                    json!({
                        "id": id,
                        "author": user(&c.login),
                        "editor": c.editors.last().map(user),
                        "userContentEdits": {
                            "totalCount": c.editors.len(),
                            "nodes": c.editors.iter().map(|l| json!({"editor": user(l)})).collect::<Vec<_>>(),
                        },
                    })
                }
            }
        })
        .collect();
    json!({ "nodes": nodes })
}

fn graphql_error(message: &str) -> Resp {
    ok(json!({"data": null, "errors": [{"message": message}]}))
}

/// `organization(login){projectV2(number)}`
fn gql_board_load(st: &State) -> Value {
    let nodes: Vec<Value> = st
        .fields
        .iter()
        .map(|f| {
            if f.data_type == "SINGLE_SELECT" {
                json!({
                    "__typename": "ProjectV2SingleSelectField",
                    "id": f.id, "name": f.name, "dataType": f.data_type,
                    "options": f.options.iter().map(|(id, name)| json!({
                        "id": id, "name": name, "color": "GRAY", "description": ""
                    })).collect::<Vec<_>>(),
                })
            } else {
                json!({"__typename": "ProjectV2Field", "id": f.id, "name": f.name,
                       "dataType": f.data_type})
            }
        })
        .collect();
    json!({"organization": {"projectV2": {
        "id": "PVT_fake", "number": PROJECT, "title": "fake board",
        "url": format!("{}/orgs/{OWNER}/projects/{PROJECT}", st.base), "public": false,
        "fields": {"nodes": nodes},
    }}})
}

fn item_json(st: &State, it: &Item, with_body: bool) -> Value {
    let values: Vec<Value> = it
        .fields
        .iter()
        .filter_map(|(name, val)| {
            let f = st.fields.iter().find(|f| &f.name == name)?;
            Some(if f.data_type == "SINGLE_SELECT" {
                json!({"__typename": "ProjectV2ItemFieldSingleSelectValue", "name": val,
                       "field": {"name": name}})
            } else if f.data_type == "NUMBER" {
                json!({"__typename": "ProjectV2ItemFieldNumberValue",
                       "number": val.parse::<f64>().unwrap_or(0.0), "field": {"name": name}})
            } else {
                json!({"__typename": "ProjectV2ItemFieldTextValue", "text": val,
                       "field": {"name": name}})
            })
        })
        .collect();
    // The issue behind a ticket item (`PVTI_issue_<n>`) gives its state as `content.state`,
    // and its body as `content.body` when the query asks for it. A pull request item answers
    // `... on Issue` with an empty content.
    let content = it
        .id
        .strip_prefix("PVTI_issue_")
        .filter(|_| it.kind != "PULL_REQUEST")
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|n| st.issues.iter().find(|i| i.number == n))
        .map_or(json!({}), |i| {
            let mut c = json!({"state": i.state.to_uppercase()});
            if with_body {
                c["body"] = json!(i.body);
            }
            c
        });
    json!({
        "id": it.id, "updatedAt": format_ts(it.updated), "type": it.kind,
        "isArchived": st.archived.contains(&it.id), "project": {"number": PROJECT}, "content": content,
        "fieldValues": {"nodes": values},
    })
}

/// The successful `nodes(ids:)` data. Deleted ids normally cause an error in `graphql`.
fn gql_items_by_id(st: &mut State, vars: &Value, with_body: bool) -> Value {
    let ids: Vec<String> = vars["ids"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut hooks = std::mem::take(&mut st.flip_after_item_reads);
    hooks.retain_mut(|(item, field, value, skip)| {
        if !ids.contains(item) {
            return true;
        }
        if *skip > 0 {
            *skip -= 1;
            return true;
        }
        if let Some(it) = st.items.get_mut(item.as_str()) {
            it.fields.insert(field.clone(), value.clone());
        }
        false
    });
    st.flip_after_item_reads = hooks;
    let mut hooks = std::mem::take(&mut st.archive_after_item_reads);
    hooks.retain_mut(|(item, skip)| {
        if !ids.contains(item) {
            return true;
        }
        if *skip > 0 {
            *skip -= 1;
            return true;
        }
        st.archived.insert(item.clone());
        false
    });
    st.archive_after_item_reads = hooks;
    let nodes: Vec<Value> = vars["ids"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|id| {
            id.as_str()
                .and_then(|id| st.items.get(id))
                .map_or(Value::Null, |it| item_json(st, it, with_body))
        })
        .collect();
    json!({"nodes": nodes})
}

/// `updateProjectV2ItemFieldValue` with a text or a single-select value.
fn gql_set_field(st: &mut State, vars: &Value, select: bool) -> Result<Value, String> {
    let (item, fid) = (
        vars["i"].as_str().unwrap_or(""),
        vars["f"].as_str().unwrap_or(""),
    );
    let f = st
        .fields
        .iter()
        .find(|f| f.id == fid)
        .ok_or_else(|| format!("Could not resolve to a node with the global id of '{fid}'"))?
        .clone();
    let value = if let Some(n) = vars["n"].as_f64() {
        format!("{}", n as i64)
    } else if select {
        let oid = vars["o"].as_str().unwrap_or("");
        f.options
            .iter()
            .find(|(id, _)| id == oid)
            .map(|(_, n)| n.clone())
            .ok_or_else(|| format!("option {oid} is not an option of {}", f.name))?
    } else {
        vars["t"].as_str().unwrap_or("").to_string()
    };
    if select && st.fail_select_value.as_deref() == Some(value.as_str()) {
        if st.fail_select_pass == 0 {
            return Err(format!("the write of {value} failed"));
        }
        st.fail_select_pass -= 1;
    }
    let it = st
        .items
        .get_mut(item)
        .ok_or_else(|| format!("Could not resolve to a node with the global id of '{item}'"))?;
    it.fields.insert(f.name, value);
    it.updated = now_epoch();
    Ok(json!({"updateProjectV2ItemFieldValue": {"projectV2Item": {"id": item}}}))
}

/// `updateProjectV2Field` with `singleSelectOptions`: GitHub replaces the whole list. An option
/// sent with a known id keeps it; one sent without an id gets a new id. Item values of an
/// option that is gone are cleared; a renamed option renames its values. More
/// than [`OPTION_LIMIT`] options fail with GitHub's error and change nothing.
fn gql_update_field_options(st: &mut State, vars: &Value) -> Result<Value, String> {
    let fid = vars["f"].as_str().unwrap_or("").to_string();
    let sent = vars["o"].as_array().cloned().unwrap_or_default();
    if sent.len() > OPTION_LIMIT {
        return Err(OPTION_LIMIT_ERROR.to_string());
    }
    let k = st
        .fields
        .iter()
        .position(|f| f.id == fid)
        .ok_or_else(|| format!("Could not resolve to a node with the global id of '{fid}'"))?;
    let old = st.fields[k].options.clone();
    let mut new = Vec::new();
    for o in &sent {
        let name = o["name"].as_str().unwrap_or("").to_string();
        let id = match o["id"].as_str() {
            Some(id) => id.to_string(),
            None => {
                st.next_option += 1;
                format!("PVTSSO_new_{}", st.next_option)
            }
        };
        new.push((id, name));
    }
    let fname = st.fields[k].name.clone();
    for it in st.items.values_mut() {
        let Some(v) = it.fields.get(&fname).cloned() else {
            continue;
        };
        let Some((oid, _)) = old.iter().find(|(_, n)| *n == v) else {
            continue;
        };
        match new.iter().find(|(id, _)| id == oid) {
            Some((_, n)) => {
                it.fields.insert(fname.clone(), n.clone());
            }
            None => {
                it.fields.remove(&fname);
            }
        }
    }
    st.fields[k].options = new;
    if st.drop_new_option_on_write > 0 {
        st.drop_new_option_on_write -= 1;
        st.fields[k]
            .options
            .retain(|(id, _)| !id.starts_with("PVTSSO_new_"));
    }
    for (from, to) in std::mem::take(&mut st.rename_on_options_write) {
        for (_, n) in st.fields[k].options.iter_mut().filter(|(_, n)| *n == from) {
            *n = to.clone();
        }
    }
    for (item, field, value) in std::mem::take(&mut st.flip_on_options_write) {
        if let Some(it) = st.items.get_mut(&item) {
            it.fields.insert(field, value);
        }
    }
    Ok(json!({"updateProjectV2Field": {"projectV2Field": {"id": fid}}}))
}

/// `node(id){... on ProjectV2{items(first:100)}}`: the item listing. With
/// `v:fieldValueByName(name:$f)` each node carries the single-select value of field `$f`.
fn gql_item_list(st: &mut State, q: &str, vars: &Value) -> Value {
    let by_name = q.contains("fieldValueByName");
    let fname = vars["f"].as_str().unwrap_or("");
    let hidden: Vec<String> = st.unlisted.keys().cloned().collect();
    for n in st.unlisted.values_mut() {
        *n -= 1;
    }
    st.unlisted.retain(|_, n| *n > 0);
    let nodes: Vec<Value> = st
        .items
        .values()
        .filter(|it| !hidden.contains(&it.id) && !st.archived.contains(&it.id))
        .map(|it| {
            if !by_name {
                return json!({"id": it.id});
            }
            let f = st.fields.iter().find(|f| f.name == fname);
            let v = it.fields.get(fname).map(|name| {
                let oid = f.and_then(|f| f.options.iter().find(|(_, n)| n == name));
                json!({"name": name, "optionId": oid.map(|(id, _)| id.clone())})
            });
            json!({"id": it.id, "v": v})
        })
        .collect();
    let Some(size) = st.item_page_size else {
        return json!({"node": {"items": {
            "pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": nodes,
        }}});
    };
    // the cursor is the index of the first item of the next page
    let from = vars["after"]
        .as_str()
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0);
    let to = (from + size).min(nodes.len());
    json!({"node": {"items": {
        "pageInfo": {"hasNextPage": to < nodes.len(), "endCursor": to.to_string()},
        "nodes": nodes[from.min(to)..to],
    }}})
}
