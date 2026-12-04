//! The memory backend: a second implementation of [`BoardStore`] and [`Record`], for the unit
//! tests of the crate only (`#[cfg(test)]` in `backend/mod.rs`; a release build never has it).
//!
//! One struct holds the issues, the labels, the comments and one board in maps. A test seeds
//! them with the knobs (`issue_seed`, `comment_by`, `board_seed`, `item_seed`), changes facts
//! behind the back of the crew (`edit_by`, `delete`, `fail_next`) and reads the log of every call
//! (`calls`). It sits beside the HTTP fake of `tests/support`, which stays the proof of the
//! GitHub adapter and of the binary.
//!
//! The rules of the host that the crew relies on are kept here as GitHub keeps them, and
//! `backend/contract_tests.rs` runs the same comment cases on this backend and on the GitHub
//! adapter, so the two cannot drift:
//! - a comment list read with the tag of an earlier read is `Unchanged` while the list is the
//!   same; the tag is a function of the list;
//! - the comments of an issue come oldest first, the feed of a repo newest change first;
//! - an edit keeps `created` and moves `updated`; the editor is named in the edit history.

use crate::backend::board::{
    BoardSchema, BoardStore, CellValue, Draft, FieldInfo, IssueBody, ItemId, ItemSnapshot,
    ListedValue, Missing, OptionInfo, OptionInput, OwnerInfo, OwnerKind, StatusUpdate, Workflow,
};
use crate::backend::record::{
    CloseReason, CommentData, CommentsRead, EditHistory, EditorData, IssueInfo, IssueState,
    IssueSummary, PostedComment, Record, ReferringPulls,
};
use crate::base::BackendError;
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
    me_id: u64,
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
                me_id,
                clock: START,
                next: 100,
                fail_next: None,
                fail_on: None,
                calls: Vec::new(),
                issues: BTreeMap::new(),
                labels: BTreeMap::new(),
                comments: BTreeMap::new(),
                board: None,
            }),
        }
    }

    /// Every call of the traits so far, as `name args`, in order.
    pub fn calls(&self) -> Vec<String> {
        self.s.borrow().calls.clone()
    }

    /// The writes among [`MemoryBackend::calls`]: every call that is not a read.
    pub fn writes(&self) -> Vec<String> {
        const READS: &[&str] = &[
            "issue ",
            "pulls_referring ",
            "issues_labelled ",
            "newest_closed_issues ",
            "label_exists ",
            "issue_comments ",
            "comments_since ",
            "comment_edits ",
            "board_owner ",
            "board_schema ",
            "board_items ",
            "board_issue_bodies ",
            "board_item_ids ",
            "board_select_values ",
            "board_draft ",
            "board_workflows ",
            "board_last_status_actor ",
            "board_newest_status_update ",
        ];
        self.calls()
            .into_iter()
            .filter(|c| !READS.iter().any(|r| c.starts_with(r)))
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
        let id = self.comment_by(repo, number, Some(&me), Some(me_id), body);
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
        self.edit_by(id, &me, Some(me_id), body);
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
