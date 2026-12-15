//! The memory backend: a second implementation of all five seam traits ([`Record`], [`Identity`],
//! [`Hosting`], [`Checks`], [`BoardStore`]), for the unit tests of the crate only (`#[cfg(test)]`
//! in `backend/mod.rs`; a release build never has it).
//!
//! One struct holds the issues, the labels, the comments, one board, the pull requests, the files,
//! the check results and the accounts in maps, and the login, user id and scopes of the token. A
//! test seeds them with the knobs (`issue_seed`, `comment_by`, `board_seed`, `item_seed`,
//! `set_identity`, `account_seed`, `pull_seed`, `set_file`, `set_checks` and others), changes facts
//! behind the back of the crew (`edit_by`, `delete`, `move_head`, `fail_next`, `fail_on`) and reads
//! the log of every call (`calls`, `writes`). A call that it does not model returns the error
//! "memory backend: <call> is not modelled"; four methods (`branch_protected`, `branch_has_rules`,
//! `rule_state`, `Checks::counted`) panic with that text. None of them gives a default. It sits
//! beside the HTTP fake of `tests/support`, which stays the proof of the GitHub adapter and of the
//! binary.
//!
//! The rules of the host that the crew relies on are kept here as GitHub keeps them, and
//! `backend/contract_tests.rs` runs the same comment and host cases on this backend and on the
//! GitHub adapter, so the two cannot drift:
//! - a comment list read with the tag of an earlier read is `Unchanged` while the list is the
//!   same; the tag is a function of the list;
//! - the comments of an issue come oldest first, the feed of a repo newest change first;
//! - an edit keeps `created` and moves `updated`; the editor is named in the edit history.

use crate::backend::board::{
    BoardSchema, BoardStore, CellValue, Draft, FieldInfo, IssueBody, ItemId, ItemSnapshot,
    ListedValue, Missing, OptionInfo, OptionInput, OwnerInfo, OwnerKind, StatusUpdate, Workflow,
};
use crate::backend::checks::{
    CheckRun, Checks, CombinedStatus, RulesRead, Run, Shaped, SourceRead, StatusItem,
};
use crate::backend::hosting::{
    BranchDelete, BranchMatch, CommitInfo, Hosting, Listed, OpenPullPages, Order, Pull, PullFile,
    PullSummary, RepoFile,
};
use crate::backend::identity::{Account, Identity, RateLimit};
use crate::backend::record::{
    CloseReason, CommentData, CommentsRead, EditHistory, EditorData, IssueInfo, IssueState,
    IssueSummary, PostedComment, Record, ReferringPulls,
};
use crate::base::BackendError;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// The first time of the clock of the backend (2026-10-15T14:00:00Z). Each write moves the clock
/// one second, so two writes never share a time.
const START: i64 = 1_792_072_800;

/// The time `epoch` as the text of the host (`2026-10-15T14:00:00Z`). Here and not from
/// `crate::clock`: the backend seam imports only `base`.
fn ts(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    // civil date from the day count (H. Hinnant, "chrono-compatible low-level date algorithms")
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The tag of a comment list: a function of the ids, the times of change and the bodies, so
/// the same list has the same tag and any change gives another one.
pub(crate) fn tag_of(comments: &[CommentData]) -> String {
    // FNV-1a over the facts of each comment
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for c in comments {
        for b in format!("{}|{}|{}\n", c.id, c.updated_epoch, c.body).bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("\"m{h:016x}\"")
}

fn not_found(what: impl std::fmt::Display) -> BackendError {
    BackendError::Http {
        status: 404,
        message: format!("Not Found: {what}"),
        accepted_permissions: None,
    }
}

#[derive(Debug, Clone)]
struct MemIssue {
    node_id: String,
    title: String,
    body: String,
    open: bool,
    labels: BTreeSet<String>,
    /// The order of the last close, for the newest-closed list.
    closed_at: i64,
    pulls: Vec<(String, u64)>,
}

#[derive(Debug, Clone)]
struct MemComment {
    repo: String,
    data: CommentData,
    /// The editor of each edit, the newest first.
    edits: Vec<EditorData>,
}

#[derive(Debug, Clone)]
struct MemItem {
    item_type: String,
    issue: Option<(String, u64)>,
    draft: Option<Draft>,
    /// The text and number values, by field name.
    fields: BTreeMap<String, String>,
    /// The single-select values, by field name: the option id, as GitHub keeps it. A removed
    /// option clears the value; a renamed one shows its new name.
    select: BTreeMap<String, String>,
    updated: i64,
}

/// The values of `i` by field name, as a read of the item gives them: the texts, and the name of
/// each option that the field still has.
fn values_of(schema: &BoardSchema, i: &MemItem) -> BTreeMap<String, String> {
    let mut out = i.fields.clone();
    for (name, oid) in &i.select {
        let option = schema
            .fields
            .get(name)
            .and_then(|f| f.options.iter().find(|o| &o.id == oid));
        if let Some(o) = option {
            out.insert(name.clone(), o.name.clone());
        }
    }
    out
}

#[derive(Debug, Clone)]
struct MemBoard {
    owner: String,
    schema: BoardSchema,
    items: BTreeMap<ItemId, MemItem>,
    /// The items that the listing shows; a new item is listed at once unless a test holds it back.
    unlisted: BTreeSet<ItemId>,
    workflows: Vec<Workflow>,
    status_actors: BTreeMap<(String, u64), String>,
    updates: Vec<StatusUpdate>,
}

#[derive(Debug)]
struct State {
    me: String,
    me_id: Option<u64>,
    clock: i64,
    next: u64,
    fail_next: Option<BackendError>,
    /// The next call whose log line starts with this text fails.
    fail_on: Option<(String, BackendError)>,
    calls: Vec<String>,
    issues: BTreeMap<(String, u64), MemIssue>,
    labels: BTreeMap<String, BTreeSet<String>>,
    comments: BTreeMap<u64, MemComment>,
    board: Option<MemBoard>,
    host: Host,
}

/// The facts of the repos, their pull requests, their checks and of the token (`Hosting`,
/// `Checks`, `Identity`).
#[derive(Debug, Default)]
struct Host {
    scopes: Option<String>,
    /// login -> user id (`None`: the account has no id, a bot)
    accounts: BTreeMap<String, Option<u64>>,
    push: BTreeMap<String, Option<bool>>,
    default_branch: BTreeMap<String, String>,
    branches: BTreeSet<(String, String)>,
    pulls: BTreeMap<(String, u64), Pull>,
    behind: BTreeMap<(String, String, String), u64>,
    /// (repo, ref, path) -> text, or why there is none; the ref of the default branch is its name
    files: BTreeMap<(String, String, String), Result<String, String>>,
    branch_info: BTreeMap<(String, String), Value>,
    branch_rules: BTreeMap<(String, String), Value>,
    checks: BTreeMap<(String, String), CiSeed>,
    required: BTreeMap<(String, String), Vec<String>>,
}

/// The check results of one commit ([`MemoryBackend::set_checks`]).
#[derive(Debug, Clone, Default)]
pub struct CiSeed {
    pub runs: Vec<Run>,
    pub check_runs: Vec<CheckRun>,
    pub statuses: Vec<StatusItem>,
    /// The state of the combined status; `None`: `pending` with no status, as GitHub says.
    pub combined: Option<String>,
    /// The token may not read the sources: each read is unreadable (HTTP 403 on GitHub).
    pub unreadable: bool,
}

/// The memory backend. The account of the calls is `me` (`new`); a test can post as another
/// account with [`MemoryBackend::comment_by`].
#[derive(Debug)]
pub struct MemoryBackend {
    s: RefCell<State>,
}

impl MemoryBackend {
    /// An empty backend whose calls act as `me` with the user id `me_id`.
    pub fn new(me: &str, me_id: u64) -> Self {
        MemoryBackend {
            s: RefCell::new(State {
                me: me.to_string(),
                me_id: Some(me_id),
                clock: START,
                next: 100,
                fail_next: None,
                fail_on: None,
                calls: Vec::new(),
                issues: BTreeMap::new(),
                labels: BTreeMap::new(),
                comments: BTreeMap::new(),
                board: None,
                host: Host::default(),
            }),
        }
    }

    /// Every call of the traits so far, as `name args`, in order.
    pub fn calls(&self) -> Vec<String> {
        self.s.borrow().calls.clone()
    }

    /// The writes among [`MemoryBackend::calls`]: every call that is not on the list of reads, so
    /// a write that is added later counts as a write without a change here.
    pub fn writes(&self) -> Vec<String> {
        const READS: &[&str] = &[
            "issue",
            "pulls_referring",
            "issues_labelled",
            "newest_closed_issues",
            "label_exists",
            "issue_comments",
            "comments_since",
            "comment_edits",
            "board_owner",
            "board_schema",
            "board_items",
            "board_issue_bodies",
            "board_item_ids",
            "board_select_values",
            "board_draft",
            "board_workflows",
            "board_last_status_actor",
            "board_newest_status_update",
            "me",
            "my_id",
            "account",
            "push_access",
            "budget",
            "pull",
            "commits_behind",
            "default_branch_of",
            "repo_file",
            "branch_info",
            "branch_rule_list",
            "runs",
            "check_runs",
            "combined_status",
            "statuses",
            "run",
            "required",
            "default_branch",
        ];
        self.calls()
            .into_iter()
            .filter(|c| !READS.contains(&c.split(' ').next().unwrap_or("")))
            .collect()
    }

    /// The next call of a trait fails with `e` and changes nothing.
    pub fn fail_next(&self, e: BackendError) {
        self.s.borrow_mut().fail_next = Some(e);
    }

    /// The next call whose log line starts with `call` (for example `"comment_edits"`) fails
    /// with `e` and changes nothing; the calls before it run.
    pub fn fail_on(&self, call: &str, e: BackendError) {
        self.s.borrow_mut().fail_on = Some((call.to_string(), e));
    }

    /// Log the call, then fail it if a test asked for that.
    fn enter(&self, call: String) -> Result<(), BackendError> {
        let mut s = self.s.borrow_mut();
        let hit = s
            .fail_on
            .as_ref()
            .is_some_and(|(prefix, _)| call.starts_with(prefix.as_str()));
        s.calls.push(call);
        if hit {
            return Err(s.fail_on.take().expect("checked").1);
        }
        match s.fail_next.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The next id and the next time.
    fn tick(s: &mut State) -> (u64, i64) {
        s.next += 1;
        s.clock += 1;
        (s.next, s.clock)
    }

    /// Seed issue `number` of `repo`. Returns its node id.
    pub fn issue_seed(&self, repo: &str, number: u64, title: &str, body: &str) -> String {
        let mut s = self.s.borrow_mut();
        let node_id = format!("I_{number}");
        s.issues.insert(
            (repo.to_string(), number),
            MemIssue {
                node_id: node_id.clone(),
                title: title.to_string(),
                body: body.to_string(),
                open: true,
                labels: BTreeSet::new(),
                closed_at: 0,
                pulls: Vec::new(),
            },
        );
        node_id
    }

    /// A comment by `author` (user id `author_id`; `None` for a deleted account) on issue
    /// `issue` of `repo`. Returns its id. Not a call of the crew: it is not logged.
    pub fn comment_by(
        &self,
        repo: &str,
        issue: u64,
        author: Option<&str>,
        author_id: Option<u64>,
        body: &str,
    ) -> u64 {
        let mut s = self.s.borrow_mut();
        let (id, now) = Self::tick(&mut s);
        s.comments.insert(
            id,
            MemComment {
                repo: repo.to_string(),
                data: CommentData {
                    id,
                    issue,
                    author: author.map(str::to_string),
                    author_id,
                    created: ts(now),
                    updated: ts(now),
                    created_epoch: now,
                    updated_epoch: now,
                    body: body.to_string(),
                    url: format!("https://memory/{repo}/issues/{issue}#issuecomment-{id}"),
                    node_id: format!("IC_{id}"),
                },
                edits: Vec::new(),
            },
        );
        id
    }

    /// Account `login` (user id `id`; `None` for a bot) edits comment `comment` to `body`
    /// behind the back of the crew. Not logged.
    pub fn edit_by(&self, comment: u64, login: &str, id: Option<u64>, body: &str) {
        let mut s = self.s.borrow_mut();
        let (_, now) = Self::tick(&mut s);
        if let Some(c) = s.comments.get_mut(&comment) {
            c.data.body = body.to_string();
            c.data.updated = ts(now);
            c.data.updated_epoch = now;
            c.edits.insert(
                0,
                EditorData {
                    login: Some(login.to_string()),
                    id,
                },
            );
        }
    }

    /// Comment `comment` is deleted behind the back of the crew. Not logged.
    pub fn delete(&self, comment: u64) {
        self.s.borrow_mut().comments.remove(&comment);
    }

    /// The comment `id` as the host holds it now.
    pub fn comment(&self, id: u64) -> Option<CommentData> {
        self.s.borrow().comments.get(&id).map(|c| c.data.clone())
    }

    /// Seed the board `number` of `owner` with the fields `fields` (name, data type, options).
    pub fn board_seed(&self, owner: &str, number: u64, fields: &[(&str, &str, &[&str])]) {
        let mut s = self.s.borrow_mut();
        let mut map = BTreeMap::new();
        for (i, (name, data_type, options)) in fields.iter().enumerate() {
            map.insert(
                name.to_string(),
                FieldInfo {
                    id: format!("F{i}"),
                    name: name.to_string(),
                    data_type: data_type.to_string(),
                    options: options
                        .iter()
                        .enumerate()
                        .map(|(j, o)| OptionInfo {
                            id: format!("F{i}o{j}"),
                            name: o.to_string(),
                            color: "GRAY".into(),
                            description: String::new(),
                        })
                        .collect(),
                },
            );
        }
        s.board = Some(MemBoard {
            owner: owner.to_string(),
            schema: BoardSchema {
                project_id: format!("PVT_{number}"),
                number,
                title: "memory board".into(),
                url: format!("https://memory/{owner}/projects/{number}"),
                public: false,
                owner_kind: OwnerKind::Org,
                fields: map,
            },
            items: BTreeMap::new(),
            unlisted: BTreeSet::new(),
            workflows: Vec::new(),
            status_actors: BTreeMap::new(),
            updates: Vec::new(),
        });
    }

    /// Seed a draft item with the values `fields` (field name, text or option name; an option
    /// must exist). Returns its id.
    pub fn item_seed(&self, fields: &[(&str, &str)]) -> ItemId {
        let mut s = self.s.borrow_mut();
        let (n, now) = Self::tick(&mut s);
        let id = ItemId::from(format!("PVTI_{n}"));
        let b = s.board.as_mut().expect("board_seed first");
        let mut texts = BTreeMap::new();
        let mut select = BTreeMap::new();
        for (k, v) in fields {
            match b.schema.fields.get(*k) {
                Some(f) if f.data_type == "SINGLE_SELECT" => {
                    let oid = f.option_id(v).expect("item_seed: an option of the field");
                    select.insert(k.to_string(), oid.to_string());
                }
                _ => {
                    texts.insert(k.to_string(), v.to_string());
                }
            }
        }
        b.items.insert(
            id.clone(),
            MemItem {
                item_type: "DRAFT_ISSUE".into(),
                issue: None,
                draft: Some(Draft {
                    id: format!("DI_{n}"),
                    body: String::new(),
                }),
                fields: texts,
                select,
                updated: now,
            },
        );
        id
    }

    /// The values of item `id` as the host holds them now (field name, text or option name).
    pub fn item_fields(&self, id: &ItemId) -> BTreeMap<String, String> {
        let s = self.s.borrow();
        let b = s.board.as_ref().expect("board_seed first");
        b.items
            .get(id)
            .map(|i| values_of(&b.schema, i))
            .unwrap_or_default()
    }

    /// The options of field `name` as the host holds them now.
    pub fn options_of(&self, name: &str) -> Vec<OptionInfo> {
        let s = self.s.borrow();
        let b = s.board.as_ref().expect("board_seed first");
        b.schema
            .fields
            .get(name)
            .map(|f| f.options.clone())
            .unwrap_or_default()
    }

    fn list_of(s: &State, repo: &str, keep: impl Fn(&CommentData) -> bool) -> Vec<CommentData> {
        s.comments
            .values()
            .filter(|c| c.repo == repo && keep(&c.data))
            .map(|c| c.data.clone())
            .collect()
    }

    fn read(list: Vec<CommentData>, tag: Option<&str>) -> CommentsRead {
        let now = tag_of(&list);
        if tag == Some(now.as_str()) {
            CommentsRead::Unchanged
        } else {
            CommentsRead::Changed {
                comments: list,
                tag: Some(now),
            }
        }
    }

    fn summary(number: u64, i: &MemIssue) -> IssueSummary {
        IssueSummary {
            number,
            node_id: i.node_id.clone(),
            title: i.title.clone(),
            body: i.body.clone(),
            open: i.open,
            locked: false,
            updated_at: None,
        }
    }

    fn info(number: u64, i: &MemIssue) -> IssueInfo {
        IssueInfo {
            node_id: i.node_id.clone(),
            number,
            title: i.title.clone(),
            body: i.body.clone(),
            open: i.open,
            labels: i.labels.iter().cloned().collect(),
            is_pr: false,
        }
    }

    /// The board, or "not found" for a project id that is not the one of the seeded board.
    fn board_of<'a>(s: &'a mut State, project_id: &str) -> Result<&'a mut MemBoard, BackendError> {
        match s.board.as_mut() {
            Some(b) if b.schema.project_id == project_id => Ok(b),
            _ => Err(not_found(format!("project {project_id}"))),
        }
    }
}

impl Record for MemoryBackend {
    fn issue(&self, repo: &str, number: u64) -> Result<IssueInfo, BackendError> {
        self.enter(format!("issue {repo}#{number}"))?;
        let s = self.s.borrow();
        let i = s
            .issues
            .get(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        Ok(Self::info(number, i))
    }

    fn create_issue(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        labels: &[&str],
    ) -> Result<IssueInfo, BackendError> {
        self.enter(format!("create_issue {repo} {title}"))?;
        let number = {
            let s = self.s.borrow();
            s.issues
                .keys()
                .filter(|(r, _)| r == repo)
                .map(|(_, n)| *n)
                .max()
                .unwrap_or(0)
                + 1
        };
        self.issue_seed(repo, number, title, body);
        let mut s = self.s.borrow_mut();
        let i = s.issues.get_mut(&(repo.to_string(), number)).unwrap();
        i.labels = labels.iter().map(|l| l.to_string()).collect();
        Ok(Self::info(number, i))
    }

    fn set_issue_body(&self, repo: &str, number: u64, body: &str) -> Result<(), BackendError> {
        self.enter(format!("set_issue_body {repo}#{number}"))?;
        let mut s = self.s.borrow_mut();
        let i = s
            .issues
            .get_mut(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        i.body = body.to_string();
        Ok(())
    }

    fn reopen_issue(&self, repo: &str, number: u64) -> Result<(), BackendError> {
        self.enter(format!("reopen_issue {repo}#{number}"))?;
        let mut s = self.s.borrow_mut();
        let i = s
            .issues
            .get_mut(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        i.open = true;
        Ok(())
    }

    fn close_issue(
        &self,
        repo: &str,
        number: u64,
        reason: CloseReason,
    ) -> Result<(), BackendError> {
        self.enter(format!("close_issue {repo}#{number} {reason:?}"))?;
        let mut s = self.s.borrow_mut();
        let (_, now) = Self::tick(&mut s);
        let i = s
            .issues
            .get_mut(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        i.open = false;
        i.closed_at = now;
        Ok(())
    }

    fn pulls_referring(&self, repo: &str, number: u64) -> Result<ReferringPulls, BackendError> {
        self.enter(format!("pulls_referring {repo}#{number}"))?;
        let s = self.s.borrow();
        let i = s
            .issues
            .get(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        let mut pulls: Vec<(String, u64)> = Vec::new();
        for p in &i.pulls {
            if !pulls.contains(p) {
                pulls.push(p.clone());
            }
        }
        Ok(ReferringPulls {
            pulls,
            truncated: false,
        })
    }

    fn issues_labelled(
        &self,
        repo: &str,
        label: &str,
        state: IssueState,
    ) -> Result<Vec<IssueSummary>, BackendError> {
        self.enter(format!("issues_labelled {repo} {label} {state:?}"))?;
        let s = self.s.borrow();
        Ok(s.issues
            .iter()
            .filter(|((r, _), i)| {
                r == repo && i.labels.contains(label) && (state == IssueState::All || i.open)
            })
            .map(|((_, n), i)| Self::summary(*n, i))
            .collect())
    }

    fn newest_closed_issues(
        &self,
        repo: &str,
        label: &str,
        n: usize,
    ) -> Result<Vec<IssueSummary>, BackendError> {
        self.enter(format!("newest_closed_issues {repo} {label} {n}"))?;
        let s = self.s.borrow();
        let mut closed: Vec<(&(String, u64), &MemIssue)> = s
            .issues
            .iter()
            .filter(|((r, _), i)| r == repo && !i.open && i.labels.contains(label))
            .collect();
        closed.sort_by_key(|(_, i)| std::cmp::Reverse(i.closed_at));
        Ok(closed
            .into_iter()
            .take(n)
            .map(|((_, n), i)| Self::summary(*n, i))
            .collect())
    }

    fn label_exists(&self, repo: &str, name: &str) -> bool {
        if self.enter(format!("label_exists {repo} {name}")).is_err() {
            return false;
        }
        self.s
            .borrow()
            .labels
            .get(repo)
            .is_some_and(|l| l.contains(name))
    }

    fn create_label(
        &self,
        repo: &str,
        name: &str,
        _color: &str,
        _description: &str,
    ) -> Result<(), BackendError> {
        self.enter(format!("create_label {repo} {name}"))?;
        self.s
            .borrow_mut()
            .labels
            .entry(repo.to_string())
            .or_default()
            .insert(name.to_string());
        Ok(())
    }

    fn add_label(&self, repo: &str, number: u64, name: &str) -> Result<(), BackendError> {
        self.enter(format!("add_label {repo}#{number} {name}"))?;
        let mut s = self.s.borrow_mut();
        if !s.labels.get(repo).is_some_and(|l| l.contains(name)) {
            return Err(BackendError::Http {
                status: 422,
                message: format!("label {name} does not exist in {repo}"),
                accepted_permissions: None,
            });
        }
        let i = s
            .issues
            .get_mut(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        i.labels.insert(name.to_string());
        Ok(())
    }

    fn remove_label(&self, repo: &str, number: u64, name: &str) -> Result<(), BackendError> {
        self.enter(format!("remove_label {repo}#{number} {name}"))?;
        let mut s = self.s.borrow_mut();
        let i = s
            .issues
            .get_mut(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("issue {repo}#{number}")))?;
        i.labels.remove(name);
        Ok(())
    }

    fn issue_comments(
        &self,
        repo: &str,
        number: u64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError> {
        self.enter(format!(
            "issue_comments {repo}#{number} tag={}",
            tag.unwrap_or("-")
        ))?;
        let s = self.s.borrow();
        if !s.issues.contains_key(&(repo.to_string(), number)) {
            return Err(not_found(format!("issue {repo}#{number}")));
        }
        // oldest first: the ids grow with the time of creation
        Ok(Self::read(
            Self::list_of(&s, repo, |c| c.issue == number),
            tag,
        ))
    }

    fn comments_since(
        &self,
        repo: &str,
        since_epoch: i64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError> {
        self.enter(format!(
            "comments_since {repo} {since_epoch} tag={}",
            tag.unwrap_or("-")
        ))?;
        let s = self.s.borrow();
        let mut list = Self::list_of(&s, repo, |c| c.updated_epoch >= since_epoch);
        // newest change first
        list.sort_by_key(|c| std::cmp::Reverse((c.updated_epoch, c.id)));
        Ok(Self::read(list, tag))
    }

    fn comment_edits(&self, node_ids: &[String]) -> Result<Vec<EditHistory>, BackendError> {
        self.enter(format!("comment_edits {}", node_ids.join(",")))?;
        let s = self.s.borrow();
        Ok(node_ids
            .iter()
            .filter_map(|n| s.comments.values().find(|c| &c.data.node_id == n))
            .map(|c| EditHistory {
                node_id: c.data.node_id.clone(),
                author_id: c.data.author_id,
                // the last editor, then the editor of each edit (as GitHub names them)
                editors: c
                    .edits
                    .first()
                    .into_iter()
                    .chain(c.edits.iter())
                    .cloned()
                    .collect(),
                complete: true,
            })
            .collect())
    }

    fn post_comment(
        &self,
        repo: &str,
        number: u64,
        body: &str,
    ) -> Result<PostedComment, BackendError> {
        self.enter(format!("post_comment {repo}#{number}"))?;
        let (me, me_id) = {
            let s = self.s.borrow();
            if !s.issues.contains_key(&(repo.to_string(), number)) {
                return Err(not_found(format!("issue {repo}#{number}")));
            }
            (s.me.clone(), s.me_id)
        };
        let id = self.comment_by(repo, number, Some(&me), me_id, body);
        let c = self.comment(id).unwrap();
        Ok(PostedComment {
            id,
            url: c.url,
            created: Some(c.created),
        })
    }

    fn edit_comment(&self, repo: &str, id: u64, body: &str) -> Result<(), BackendError> {
        self.enter(format!("edit_comment {repo} {id}"))?;
        let (me, me_id, known) = {
            let s = self.s.borrow();
            let known = s.comments.get(&id).is_some_and(|c| c.repo == repo);
            (s.me.clone(), s.me_id, known)
        };
        if !known {
            return Err(not_found(format!("comment {id} of {repo}")));
        }
        self.edit_by(id, &me, me_id, body);
        Ok(())
    }

    fn delete_comment(&self, repo: &str, id: u64) -> Result<(), BackendError> {
        self.enter(format!("delete_comment {repo} {id}"))?;
        let mut s = self.s.borrow_mut();
        match s.comments.get(&id) {
            Some(c) if c.repo == repo => {
                s.comments.remove(&id);
                Ok(())
            }
            _ => Err(not_found(format!("comment {id} of {repo}"))),
        }
    }
}

impl BoardStore for MemoryBackend {
    fn board_owner(&self, login: &str) -> Result<OwnerInfo, BackendError> {
        self.enter(format!("board_owner {login}"))?;
        Ok(OwnerInfo {
            kind: OwnerKind::Org,
            node_id: format!("O_{login}"),
        })
    }

    fn board_schema(&self, owner: &str, number: u64) -> Result<Option<BoardSchema>, BackendError> {
        self.enter(format!("board_schema {owner} {number}"))?;
        let s = self.s.borrow();
        Ok(s.board
            .as_ref()
            .filter(|b| b.owner == owner && b.schema.number == number)
            .map(|b| b.schema.clone()))
    }

    fn board_items(
        &self,
        ids: &[ItemId],
        missing: Missing,
    ) -> Result<Vec<Option<ItemSnapshot>>, BackendError> {
        self.enter(format!("board_items {}", ids.len()))?;
        let s = self.s.borrow();
        let Some(b) = s.board.as_ref() else {
            return Ok(ids.iter().map(|_| None).collect());
        };
        // GitHub answers an id that it cannot resolve with an error of the whole read; only the
        // tolerant read turns it into `None`
        if missing == Missing::AsAnswered
            && let Some(id) = ids.iter().find(|id| !b.items.contains_key(*id))
        {
            return Err(BackendError::GraphQl(format!(
                "Could not resolve to a node with the global id of '{id}'"
            )));
        }
        Ok(ids
            .iter()
            .map(|id| {
                b.items.get(id).map(|i| ItemSnapshot {
                    archived: false,
                    id: id.clone(),
                    updated_at: ts(i.updated),
                    item_type: i.item_type.clone(),
                    project_number: Some(b.schema.number),
                    issue_state: i.issue.as_ref().map(|k| {
                        let open = s.issues.get(k).is_none_or(|x| x.open);
                        if open { "OPEN" } else { "CLOSED" }.to_string()
                    }),
                    fields: values_of(&b.schema, i),
                })
            })
            .collect())
    }

    fn board_issue_bodies(&self, ids: &[ItemId]) -> Result<Vec<Option<IssueBody>>, BackendError> {
        self.enter(format!("board_issue_bodies {}", ids.len()))?;
        let s = self.s.borrow();
        Ok(ids
            .iter()
            .map(|id| {
                let b = s.board.as_ref()?;
                let k = b.items.get(id)?.issue.as_ref()?;
                let i = s.issues.get(k)?;
                Some(IssueBody {
                    open: i.open,
                    body: i.body.clone(),
                })
            })
            .collect())
    }

    fn board_item_ids(&self, project_id: &str) -> Result<Vec<ItemId>, BackendError> {
        self.enter(format!("board_item_ids {project_id}"))?;
        let mut s = self.s.borrow_mut();
        let b = Self::board_of(&mut s, project_id)?;
        Ok(b.items
            .keys()
            .filter(|id| !b.unlisted.contains(*id))
            .cloned()
            .collect())
    }

    fn board_items_total(&self, project_id: &str) -> Result<u64, BackendError> {
        self.enter(format!("board_items_total {project_id}"))?;
        let mut s = self.s.borrow_mut();
        let b = Self::board_of(&mut s, project_id)?;
        Ok(u64::try_from(b.items.len()).unwrap_or(u64::MAX))
    }

    fn board_select_values(
        &self,
        project_id: &str,
        field: &str,
    ) -> Result<Vec<ListedValue>, BackendError> {
        self.enter(format!("board_select_values {project_id} {field}"))?;
        let mut s = self.s.borrow_mut();
        let b = Self::board_of(&mut s, project_id)?;
        let options = b
            .schema
            .fields
            .get(field)
            .map(|f| f.options.clone())
            .unwrap_or_default();
        Ok(b.items
            .iter()
            .filter(|(id, _)| !b.unlisted.contains(*id))
            .map(|(id, i)| {
                let option = i
                    .select
                    .get(field)
                    .and_then(|oid| options.iter().find(|o| &o.id == oid));
                ListedValue {
                    item_id: id.clone(),
                    option_id: option.map(|o| o.id.clone()),
                    name: option.map(|o| o.name.clone()),
                }
            })
            .collect())
    }

    fn board_draft(&self, item_id: &ItemId) -> Result<Option<Draft>, BackendError> {
        self.enter(format!("board_draft {item_id}"))?;
        let s = self.s.borrow();
        Ok(s.board
            .as_ref()
            .and_then(|b| b.items.get(item_id))
            .and_then(|i| i.draft.clone()))
    }

    fn board_write(
        &self,
        project_id: &str,
        item_id: &ItemId,
        field_id: &str,
        value: CellValue<'_>,
    ) -> Result<(), BackendError> {
        self.enter(format!("board_write {item_id} {field_id} {value:?}"))?;
        let mut s = self.s.borrow_mut();
        let now = s.clock + 1;
        let b = Self::board_of(&mut s, project_id)?;
        let f = b
            .schema
            .fields
            .values()
            .find(|f| f.id == field_id)
            .cloned()
            .ok_or_else(|| not_found(format!("field {field_id}")))?;
        if let CellValue::OptionId(o) = value
            && !f.options.iter().any(|x| x.id == o)
        {
            return Err(BackendError::GraphQl(format!(
                "option {o} is not an option of {}",
                f.name
            )));
        }
        let item = b
            .items
            .get_mut(item_id)
            .ok_or_else(|| not_found(format!("item {item_id}")))?;
        item.fields.remove(&f.name);
        item.select.remove(&f.name);
        match value {
            CellValue::Text(t) => {
                item.fields.insert(f.name.clone(), t.to_string());
            }
            CellValue::Number(n) => {
                item.fields.insert(f.name.clone(), n.to_string());
            }
            CellValue::OptionId(o) => {
                item.select.insert(f.name.clone(), o.to_string());
            }
            CellValue::Clear => {}
        }
        item.updated = now;
        s.clock = now;
        Ok(())
    }

    fn board_add_issue(&self, project_id: &str, content_id: &str) -> Result<ItemId, BackendError> {
        self.enter(format!("board_add_issue {project_id} {content_id}"))?;
        let mut s = self.s.borrow_mut();
        let key = s
            .issues
            .iter()
            .find(|(_, i)| i.node_id == content_id)
            .map(|(k, _)| k.clone())
            .ok_or_else(|| not_found(format!("issue {content_id}")))?;
        let b = Self::board_of(&mut s, project_id)?;
        if let Some((id, _)) = b.items.iter().find(|(_, i)| i.issue.as_ref() == Some(&key)) {
            return Ok(id.clone());
        }
        let (n, now) = Self::tick(&mut s);
        let b = Self::board_of(&mut s, project_id)?;
        let id = ItemId::from(format!("PVTI_{n}"));
        b.items.insert(
            id.clone(),
            MemItem {
                item_type: "ISSUE".into(),
                issue: Some(key),
                draft: None,
                fields: BTreeMap::new(),
                select: BTreeMap::new(),
                updated: now,
            },
        );
        Ok(id)
    }

    fn board_add_draft(
        &self,
        project_id: &str,
        title: &str,
        body: &str,
    ) -> Result<ItemId, BackendError> {
        self.enter(format!("board_add_draft {project_id} {title}"))?;
        let mut s = self.s.borrow_mut();
        Self::board_of(&mut s, project_id)?;
        let (n, now) = Self::tick(&mut s);
        let b = Self::board_of(&mut s, project_id)?;
        let id = ItemId::from(format!("PVTI_{n}"));
        b.items.insert(
            id.clone(),
            MemItem {
                item_type: "DRAFT_ISSUE".into(),
                issue: None,
                draft: Some(Draft {
                    id: format!("DI_{n}"),
                    body: body.to_string(),
                }),
                fields: BTreeMap::new(),
                select: BTreeMap::new(),
                updated: now,
            },
        );
        Ok(id)
    }

    fn board_set_draft_body(&self, draft_id: &str, body: &str) -> Result<(), BackendError> {
        self.enter(format!("board_set_draft_body {draft_id}"))?;
        let mut s = self.s.borrow_mut();
        let d = s
            .board
            .as_mut()
            .and_then(|b| {
                b.items
                    .values_mut()
                    .filter_map(|i| i.draft.as_mut())
                    .find(|d| d.id == draft_id)
            })
            .ok_or_else(|| not_found(format!("draft {draft_id}")))?;
        d.body = body.to_string();
        Ok(())
    }

    fn board_add_number_field(&self, project_id: &str, name: &str) -> Result<(), BackendError> {
        self.enter(format!("board_add_number_field {project_id} {name}"))?;
        let mut s = self.s.borrow_mut();
        let (n, _) = Self::tick(&mut s);
        let b = Self::board_of(&mut s, project_id)?;
        b.schema.fields.insert(
            name.to_string(),
            FieldInfo {
                id: format!("FN{n}"),
                name: name.to_string(),
                data_type: "NUMBER".into(),
                options: Vec::new(),
            },
        );
        Ok(())
    }

    fn board_set_options(
        &self,
        field: &FieldInfo,
        desired: &[OptionInput],
    ) -> Result<(), BackendError> {
        self.enter(format!(
            "board_set_options {} {}",
            field.name,
            desired.len()
        ))?;
        let mut s = self.s.borrow_mut();
        let mut fresh = Vec::new();
        for d in desired {
            let (n, _) = Self::tick(&mut s);
            fresh.push(match &d.id {
                // a kept id keeps its color and description, as GitHub does
                Some(id) => {
                    let old = field.options.iter().find(|o| &o.id == id);
                    OptionInfo {
                        id: id.clone(),
                        name: d.name.clone(),
                        color: old.map_or_else(|| "GRAY".into(), |o| o.color.clone()),
                        description: old.map(|o| o.description.clone()).unwrap_or_default(),
                    }
                }
                None => OptionInfo {
                    id: format!("{}n{n}", field.id),
                    name: d.name.clone(),
                    color: "GRAY".into(),
                    description: String::new(),
                },
            });
        }
        let b = s.board.as_mut().ok_or_else(|| not_found("board"))?;
        let f = b
            .schema
            .fields
            .values_mut()
            .find(|f| f.id == field.id)
            .ok_or_else(|| not_found(format!("field {}", field.id)))?;
        f.options = fresh;
        Ok(())
    }

    fn board_workflows(
        &self,
        owner: &str,
        _kind: &OwnerKind,
        number: u64,
    ) -> Result<Vec<Workflow>, BackendError> {
        self.enter(format!("board_workflows {owner} {number}"))?;
        let s = self.s.borrow();
        Ok(s.board
            .as_ref()
            .map(|b| b.workflows.clone())
            .unwrap_or_default())
    }

    fn board_delete_workflow(&self, workflow_id: &str) -> Result<(), BackendError> {
        self.enter(format!("board_delete_workflow {workflow_id}"))?;
        let mut s = self.s.borrow_mut();
        if let Some(b) = s.board.as_mut() {
            b.workflows.retain(|w| w.id != workflow_id);
        }
        Ok(())
    }

    fn board_last_status_actor(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Option<String>, BackendError> {
        self.enter(format!("board_last_status_actor {repo}#{issue}"))?;
        let s = self.s.borrow();
        Ok(s.board
            .as_ref()
            .and_then(|b| b.status_actors.get(&(repo.to_string(), issue)).cloned()))
    }

    fn board_add_status_update(
        &self,
        project_id: &str,
        status: &str,
        body: &str,
    ) -> Result<String, BackendError> {
        self.enter(format!("board_add_status_update {project_id} {status}"))?;
        let mut s = self.s.borrow_mut();
        Self::board_of(&mut s, project_id)?;
        let (n, now) = Self::tick(&mut s);
        let b = Self::board_of(&mut s, project_id)?;
        let id = format!("PVTSU_{n}");
        b.updates.push(StatusUpdate {
            id: id.clone(),
            body: body.to_string(),
            created_at: ts(now),
        });
        Ok(id)
    }

    fn board_newest_status_update(
        &self,
        project_id: &str,
    ) -> Result<Option<StatusUpdate>, BackendError> {
        self.enter(format!("board_newest_status_update {project_id}"))?;
        let mut s = self.s.borrow_mut();
        let b = Self::board_of(&mut s, project_id)?;
        Ok(b.updates.last().cloned())
    }
}

/// The error of a method that the memory backend does not model. It is loud on purpose: a test
/// that needs the method fails until someone models it, and never gets a quiet default.
fn not_modelled(call: &str) -> BackendError {
    BackendError::Shape(format!("memory backend: {call} is not modelled"))
}

/// The answer of a read that the token may not make (HTTP 403 on GitHub).
/// The same words as the GitHub adapter for a 403 without the header that names the permission.
const NOT_ACCESSIBLE: &str =
    "HTTP 403, token lacks a permission (Resource not accessible by integration)";

/// The text of a file that has no content (the same words as the GitHub adapter).
pub(crate) const NO_CONTENT: &str = "has no content";

impl MemoryBackend {
    /// The token belongs to `login` with the user id `id` (`None`: the answer has no id).
    pub fn set_identity(&self, login: &str, id: Option<u64>) {
        let mut s = self.s.borrow_mut();
        s.me = login.to_string();
        s.me_id = id;
    }

    /// The scopes of a classic token (`None`: a fine-grained token).
    pub fn set_scopes(&self, scopes: Option<&str>) {
        self.s.borrow_mut().host.scopes = scopes.map(str::to_string);
    }

    /// The account `login` exists with the user id `id`.
    pub fn account_seed(&self, login: &str, id: Option<u64>) {
        self.s
            .borrow_mut()
            .host
            .accounts
            .insert(login.to_string(), id);
    }

    /// May the token push to `repo`? (`None`: the answer does not say.)
    pub fn set_push(&self, repo: &str, push: Option<bool>) {
        self.s.borrow_mut().host.push.insert(repo.to_string(), push);
    }

    /// The default branch of `repo` is `branch`, and the branch exists.
    pub fn set_default_branch(&self, repo: &str, branch: &str) {
        let mut s = self.s.borrow_mut();
        s.host
            .default_branch
            .insert(repo.to_string(), branch.to_string());
        s.host
            .branches
            .insert((repo.to_string(), branch.to_string()));
    }

    /// The pull request `number` of `repo`. Its head branch exists.
    pub fn pull_seed(&self, repo: &str, number: u64, pull: Pull) {
        let mut s = self.s.borrow_mut();
        if let Some(h) = &pull.head_ref {
            s.host.branches.insert((repo.to_string(), h.clone()));
        }
        s.host.pulls.insert((repo.to_string(), number), pull);
    }

    /// A push moves the head of the pull request `number` to `sha`.
    pub fn move_head(&self, repo: &str, number: u64, sha: &str) {
        if let Some(p) = self
            .s
            .borrow_mut()
            .host
            .pulls
            .get_mut(&(repo.to_string(), number))
        {
            p.head_sha = Some(sha.to_string());
        }
    }

    /// The commit `head` is `n` commits behind the branch `base`.
    pub fn set_behind(&self, repo: &str, base: &str, head: &str, n: u64) {
        self.s
            .borrow_mut()
            .host
            .behind
            .insert((repo.to_string(), base.to_string(), head.to_string()), n);
    }

    /// The file `path` of `repo` at `git_ref` (`None`: the default branch, which must be set)
    /// has `text`; `Err`: the file is there but has no text (the reason).
    pub fn set_file(
        &self,
        repo: &str,
        git_ref: Option<&str>,
        path: &str,
        text: Result<&str, &str>,
    ) {
        let mut s = self.s.borrow_mut();
        let r = match git_ref {
            Some(r) => r.to_string(),
            None => s
                .host
                .default_branch
                .get(repo)
                .cloned()
                .expect("set_default_branch first"),
        };
        s.host.files.insert(
            (repo.to_string(), r, path.to_string()),
            text.map(str::to_string).map_err(str::to_string),
        );
    }

    /// The answer for the branch `branch` of `repo` (`GET repos/{r}/branches/{b}`).
    pub fn set_branch_info(&self, repo: &str, branch: &str, answer: Value) {
        self.s
            .borrow_mut()
            .host
            .branch_info
            .insert((repo.to_string(), branch.to_string()), answer);
    }

    /// The answer for the rules of the branch `branch` of `repo`.
    pub fn set_branch_rules(&self, repo: &str, branch: &str, answer: Value) {
        self.s
            .borrow_mut()
            .host
            .branch_rules
            .insert((repo.to_string(), branch.to_string()), answer);
    }

    /// The check results of the commit `sha` of `repo`.
    pub fn set_checks(&self, repo: &str, sha: &str, seed: CiSeed) {
        self.s
            .borrow_mut()
            .host
            .checks
            .insert((repo.to_string(), sha.to_string()), seed);
    }

    /// The branch `base` of `repo` requires the checks `names`.
    pub fn set_required(&self, repo: &str, base: &str, names: &[&str]) {
        self.s.borrow_mut().host.required.insert(
            (repo.to_string(), base.to_string()),
            names.iter().map(|n| n.to_string()).collect(),
        );
    }

    fn seed_of(&self, repo: &str, sha: &str) -> Option<CiSeed> {
        self.s
            .borrow()
            .host
            .checks
            .get(&(repo.to_string(), sha.to_string()))
            .cloned()
    }

    /// The read of one source of check results: unreadable, or the list. A commit without
    /// [`MemoryBackend::set_checks`] is not modelled: an error, never a quiet "no checks".
    fn source<T>(
        &self,
        repo: &str,
        sha: &str,
        list: impl Fn(&CiSeed) -> T,
    ) -> Result<SourceRead<T>, BackendError> {
        let seed = self
            .seed_of(repo, sha)
            .ok_or_else(|| not_modelled(&format!("the checks of {sha} (no set_checks)")))?;
        Ok(if seed.unreadable {
            SourceRead::Unreadable(NOT_ACCESSIBLE.into())
        } else {
            SourceRead::Read(list(&seed))
        })
    }
}

impl Identity for MemoryBackend {
    fn me(&self) -> Result<String, BackendError> {
        self.enter("me -".into())?;
        Ok(self.s.borrow().me.clone())
    }

    fn my_id(&self) -> Result<Option<u64>, BackendError> {
        self.enter("my_id -".into())?;
        Ok(self.s.borrow().me_id)
    }

    fn token_scopes(&self) -> Option<String> {
        // GitHub names the scopes in the header of an answer: before the first request, none
        let s = self.s.borrow();
        if s.calls.is_empty() {
            return None;
        }
        s.host.scopes.clone()
    }

    fn account(&self, login: &str) -> Result<Account, BackendError> {
        self.enter(format!("account {login}"))?;
        let s = self.s.borrow();
        let id = s
            .host
            .accounts
            .get(login)
            .ok_or_else(|| not_found(format!("account {login}")))?;
        Ok(Account {
            id: *id,
            node_id: Some(format!("U_{login}")),
            kind: Some("User".into()),
        })
    }

    fn push_access(&self, repo: &str) -> Result<Option<bool>, BackendError> {
        self.enter(format!("push_access {repo}"))?;
        let s = self.s.borrow();
        s.host
            .push
            .get(repo)
            .copied()
            .ok_or_else(|| not_found(format!("repo {repo}")))
    }

    fn budget(&self, resource: &str) -> Result<RateLimit, BackendError> {
        self.enter(format!("budget {resource}"))?;
        Ok(RateLimit {
            remaining: 5000,
            limit: 5000,
            reset: START + 3600,
        })
    }
}

impl Hosting for MemoryBackend {
    fn pull(&self, repo: &str, number: u64) -> Result<Pull, BackendError> {
        self.enter(format!("pull {repo}#{number}"))?;
        let s = self.s.borrow();
        s.host
            .pulls
            .get(&(repo.to_string(), number))
            .cloned()
            .ok_or_else(|| not_found(format!("pull {repo}#{number}")))
    }

    fn open_pulls(&self, _repo: &str, _order: Order) -> Result<Vec<PullSummary>, BackendError> {
        Err(not_modelled("open_pulls"))
    }

    fn find_open_pull(
        &self,
        _repo: &str,
        _order: Order,
        _hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, BackendError> {
        Err(not_modelled("find_open_pull"))
    }

    fn open_pull_pages<'a>(
        &'a self,
        _repo: &str,
        _order: Order,
    ) -> Result<Box<dyn OpenPullPages + 'a>, BackendError> {
        Err(not_modelled("open_pull_pages"))
    }

    fn pull_files(
        &self,
        _repo: &str,
        _number: u64,
        _max_pages: usize,
    ) -> Result<Listed<PullFile>, BackendError> {
        Err(not_modelled("pull_files"))
    }

    fn merge_pull(
        &self,
        repo: &str,
        number: u64,
        sha: &str,
        method: &str,
    ) -> Result<Option<String>, BackendError> {
        self.enter(format!("merge_pull {repo}#{number} {sha} {method}"))?;
        let mut s = self.s.borrow_mut();
        let (n, now) = Self::tick(&mut s);
        let (me, me_id) = (s.me.clone(), s.me_id);
        let p = s
            .host
            .pulls
            .get_mut(&(repo.to_string(), number))
            .ok_or_else(|| not_found(format!("pull {repo}#{number}")))?;
        let refuse = |status: u16, message: &str| BackendError::Http {
            status,
            message: message.to_string(),
            accepted_permissions: None,
        };
        if !matches!(method, "merge" | "squash" | "rebase") {
            return Err(refuse(422, "Invalid request: merge_method is not valid"));
        }
        let blocked = matches!(p.mergeable_state.as_deref(), Some("dirty" | "blocked"));
        if p.merged || p.state.as_deref() != Some("open") || blocked {
            return Err(refuse(405, "Pull Request is not mergeable"));
        }
        // the server checks the head: a moved head is refused, and nothing is merged
        if p.head_sha.as_deref() != Some(sha) {
            return Err(refuse(
                409,
                "Head branch was modified. Review and try the merge again.",
            ));
        }
        let commit = format!("{n:040x}");
        p.merged = true;
        p.state = Some("closed".into());
        p.merge_commit_sha = Some(commit.clone());
        p.merged_by = Some(me);
        p.merged_by_id = me_id;
        p.merged_at = Some(ts(now));
        Ok(Some(commit))
    }

    fn delete_branch(&self, repo: &str, branch: &str) -> Result<BranchDelete, BackendError> {
        if branch
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Ok(BranchDelete::NotSent(
                "its name has an empty segment or a dot segment, so no request was sent"
                    .to_string(),
            ));
        }
        self.enter(format!("delete_branch {repo} {branch}"))?;
        let mut s = self.s.borrow_mut();
        if s.host.default_branch.get(repo).map(String::as_str) == Some(branch) {
            return Err(BackendError::Http {
                status: 422,
                message: "Cannot delete the default branch".into(),
                accepted_permissions: None,
            });
        }
        if s.host
            .branches
            .remove(&(repo.to_string(), branch.to_string()))
        {
            Ok(BranchDelete::Deleted)
        } else {
            Err(BackendError::Http {
                status: 422,
                message: "Reference does not exist".into(),
                accepted_permissions: None,
            })
        }
    }

    fn commits_behind(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Option<u64>, BackendError> {
        self.enter(format!("commits_behind {repo} {base}...{head}"))?;
        let s = self.s.borrow();
        s.host
            .behind
            .get(&(repo.to_string(), base.to_string(), head.to_string()))
            .map(|n| Some(*n))
            .ok_or_else(|| not_found(format!("compare {base}...{head}")))
    }

    fn first_branch_starting(
        &self,
        _repo: &str,
        _start: &str,
    ) -> Result<BranchMatch, BackendError> {
        Err(not_modelled("first_branch_starting"))
    }

    fn default_branch_of(&self, repo: &str) -> Result<Option<String>, BackendError> {
        self.enter(format!("default_branch_of {repo}"))?;
        let s = self.s.borrow();
        s.host
            .default_branch
            .get(repo)
            .map(|b| Some(b.clone()))
            .ok_or_else(|| not_found(format!("repo {repo}")))
    }

    fn compare_files(
        &self,
        _repo: &str,
        _base: &str,
        _head: &str,
    ) -> Result<Vec<PullFile>, BackendError> {
        Err(not_modelled("compare_files"))
    }

    fn repo_file(
        &self,
        repo: &str,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<RepoFile, BackendError> {
        self.enter(format!(
            "repo_file {repo} {path} {}",
            git_ref.unwrap_or("-")
        ))?;
        let s = self.s.borrow();
        let r = match git_ref {
            Some(r) => r.to_string(),
            None => s
                .host
                .default_branch
                .get(repo)
                .cloned()
                .ok_or_else(|| not_found(format!("repo {repo}")))?,
        };
        let text = s
            .host
            .files
            .get(&(repo.to_string(), r, path.to_string()))
            .cloned()
            .ok_or_else(|| not_found(format!("file {path} of {repo}")))?;
        Ok(RepoFile {
            sha: format!("blob-{path}"),
            text,
        })
    }

    fn default_branch_file(&self, repo: &str, path: &str) -> Result<RepoFile, BackendError> {
        if let Some(why) = crate::base::trust_path::trust_path_problem(path) {
            return Err(BackendError::Shape(format!(
                "the trust file path {path:?} {why}; no request was sent"
            )));
        }
        self.repo_file(repo, path, None)
    }

    fn branch_info(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        self.enter(format!("branch_info {repo} {branch}"))?;
        let s = self.s.borrow();
        s.host
            .branch_info
            .get(&(repo.to_string(), branch.to_string()))
            .cloned()
            .ok_or_else(|| not_found(format!("branch {branch} of {repo}")))
    }

    fn branch_rule_list(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        self.enter(format!("branch_rule_list {repo} {branch}"))?;
        let s = self.s.borrow();
        if !s.host.default_branch.contains_key(repo) {
            return Err(not_found(format!("repo {repo}")));
        }
        // no rule applies: the empty list, as GitHub answers
        Ok(s.host
            .branch_rules
            .get(&(repo.to_string(), branch.to_string()))
            .cloned()
            .unwrap_or_else(|| json!([])))
    }

    fn dir_names(
        &self,
        _repo: &str,
        _dir: &str,
        _git_ref: &str,
    ) -> Result<Vec<String>, BackendError> {
        Err(not_modelled("dir_names"))
    }

    fn branch_protected(&self, _repo: &str, _branch: &str) -> Option<bool> {
        panic!("memory backend: branch_protected is not modelled")
    }

    fn branch_has_rules(&self, _repo: &str, _branch: &str) -> Option<bool> {
        panic!("memory backend: branch_has_rules is not modelled")
    }

    fn rule_state(&self, _repo: &str, _name: &str) -> Option<String> {
        panic!("memory backend: rule_state is not modelled")
    }

    fn require_pull_request_on_default_branch(
        &self,
        _repo: &str,
        _name: &str,
    ) -> Result<(), BackendError> {
        Err(not_modelled("require_pull_request_on_default_branch"))
    }

    fn commits_since(
        &self,
        _repo: &str,
        _since: &str,
        _max_pages: usize,
    ) -> Result<Listed<CommitInfo>, BackendError> {
        Err(not_modelled("commits_since"))
    }
}

impl Checks for MemoryBackend {
    fn runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<Run>>>, BackendError> {
        self.enter(format!("runs {repo} {sha} {declared}"))?;
        self.source(repo, sha, |c| Ok(c.runs.clone()))
    }

    fn check_runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<CheckRun>>>, BackendError> {
        self.enter(format!("check_runs {repo} {sha} {declared}"))?;
        self.source(repo, sha, |c| Ok(c.check_runs.clone()))
    }

    fn combined_status(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<CombinedStatus>, BackendError> {
        self.enter(format!("combined_status {repo} {sha} {declared}"))?;
        self.source(repo, sha, |c| CombinedStatus {
            sha: Some(sha.to_string()),
            total_count: Some(c.statuses.len() as u64),
            state: Some(c.combined.clone().unwrap_or_else(|| "pending".into())),
        })
    }

    fn statuses(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<StatusItem>>>, BackendError> {
        self.enter(format!("statuses {repo} {sha} {declared}"))?;
        self.source(repo, sha, |c| Ok(c.statuses.clone()))
    }

    fn run(&self, repo: &str, id: u64) -> Result<Option<Run>, BackendError> {
        self.enter(format!("run {repo} {id}"))?;
        let s = self.s.borrow();
        Ok(s.host
            .checks
            .iter()
            .filter(|((r, _), _)| r == repo)
            .flat_map(|(_, c)| c.runs.iter())
            .find(|r| r.id == id)
            .cloned())
    }

    fn required(&self, repo: &str, base: &str) -> Result<Option<Vec<String>>, BackendError> {
        self.enter(format!("required {repo} {base}"))?;
        let s = self.s.borrow();
        Ok(s.host
            .required
            .get(&(repo.to_string(), base.to_string()))
            .map(|names| {
                let mut n = names.clone();
                n.sort();
                n.dedup();
                n
            }))
    }

    fn definitions(
        &self,
        _repo: &str,
        _at: Option<&str>,
        _strict: bool,
    ) -> Result<Vec<(String, String)>, BackendError> {
        Err(not_modelled("definitions"))
    }

    fn branch(&self, _repo: &str, _branch: &str) -> Result<Value, BackendError> {
        Err(not_modelled("branch"))
    }

    fn branch_rules(&self, _repo: &str, _branch: &str) -> Result<RulesRead, BackendError> {
        Err(not_modelled("branch_rules"))
    }

    fn default_branch(&self, repo: &str) -> Option<String> {
        if self.enter(format!("default_branch {repo}")).is_err() {
            return None;
        }
        self.s.borrow().host.default_branch.get(repo).cloned()
    }

    fn counted<'a>(&'a self, _on_request: &'a dyn Fn()) -> Box<dyn Checks + 'a> {
        panic!("memory backend: counted is not modelled")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_text_is_the_text_of_the_host() {
        assert_eq!(ts(START), "2026-10-15T14:00:00Z");
        assert_eq!(ts(0), "1970-01-01T00:00:00Z");
        assert_eq!(ts(951_782_400), "2000-02-29T00:00:00Z");
        // the same text as the clock of the crate, which the readers parse
        for t in [0, START, 951_782_400, 4_102_444_799, START + 86_399] {
            assert_eq!(ts(t), crate::clock::format_ts(t), "{t}");
        }
    }

    #[test]
    fn a_failed_call_changes_nothing_and_the_next_one_runs() {
        let m = MemoryBackend::new("dev-bot", 5);
        m.issue_seed("o/r", 2, "t", "b");
        m.fail_next(not_found("x"));
        assert!(m.post_comment("o/r", 2, "hello").is_err());
        assert!(m.comment(101).is_none());
        let p = m.post_comment("o/r", 2, "hello").unwrap();
        assert_eq!(m.comment(p.id).unwrap().author.as_deref(), Some("dev-bot"));
        assert_eq!(m.writes(), vec!["post_comment o/r#2", "post_comment o/r#2"]);
    }
}
