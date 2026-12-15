//! The record: the threads that hold the signed messages (facts 1 to 7 of
//! `docs/design/backend-contract.md`). This step has the issue itself: read one, create one,
//! write its body, open it again, close it, the lists by label, the labels of an issue, and the
//! pull requests that refer to it, and the comments: the comments of one issue, the comment feed
//! of a repo, the edit history of comments, and post, edit and delete of a comment.

use crate::base::BackendError;

/// One issue as a read of it or its creation gives it.
#[derive(Debug, Clone)]
pub struct IssueInfo {
    pub node_id: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub open: bool,
    pub labels: Vec<String>,
    pub is_pr: bool,
}

/// One issue as a list or a read of the issue shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueSummary {
    pub number: u64,
    pub node_id: String,
    pub title: String,
    pub body: String,
    pub open: bool,
    /// The conversation is locked.
    pub locked: bool,
    /// The time of the last change of the issue as the host gives it (`updated_at`): a new
    /// comment changes it. `None` when the answer has none.
    pub updated_at: Option<String>,
}

/// Which issues a whole list holds. The closed ones come as a sample ([`Record::newest_closed_issues`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueState {
    Open,
    All,
}

/// Why an issue is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// The work is done.
    Completed,
    /// The work is not done and will not be.
    NotPlanned,
}

/// The pull requests that refer to one issue ([`Record::pulls_referring`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferringPulls {
    /// Repo and number of each, oldest reference first, without repeats.
    pub pulls: Vec<(String, u64)>,
    /// The history of the issue was too long to read whole: the newest references are missing.
    pub truncated: bool,
}

/// One comment of an issue as the host stores it. The two times are the text of the host and
/// their Unix seconds; a read checks that both parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentData {
    pub id: u64,
    pub issue: u64,
    /// The login of the author; `None` for a deleted account.
    pub author: Option<String>,
    /// The user id of the author; `None` for a deleted account.
    pub author_id: Option<u64>,
    pub created: String,
    pub updated: String,
    pub created_epoch: i64,
    pub updated_epoch: i64,
    pub body: String,
    /// The web address of the comment; empty when the host gives none.
    pub url: String,
    /// The id of the comment for the read of its edits; empty when the host gives none.
    pub node_id: String,
}

/// A read of a comment list with the tag (ETag) of an earlier read. `Unchanged`: the list is as
/// it was at that tag, and the read cost no request budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentsRead {
    Unchanged,
    /// The whole list, in the order of the host, and the tag of this read.
    Changed {
        comments: Vec<CommentData>,
        tag: Option<String>,
    },
}

/// One account that edited a comment, as the host names it. `login` is `None` when the host
/// named no account (a deleted account); `id` is `None` when it named no user id (a bot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorData {
    pub login: Option<String>,
    pub id: Option<u64>,
}

/// The edit history of one comment ([`Record::comment_edits`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditHistory {
    /// The id of the comment (`CommentData::node_id`).
    pub node_id: String,
    /// The user id of the author as this read names it.
    pub author_id: Option<u64>,
    /// The last editor, then the editor of each recorded edit.
    pub editors: Vec<EditorData>,
    /// `false` when the history is longer than the read or the host did not give it: an edit by
    /// an account that is not listed is possible.
    pub complete: bool,
}

/// A comment that a post created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedComment {
    pub id: u64,
    /// The web address; empty when the host gives none.
    pub url: String,
    /// The creation time as the text of the host, when it gives one.
    pub created: Option<String>,
}

/// The reads and the writes of an issue.
pub trait Record {
    /// Issue `number` of `repo`. An answer without an id or a number is an error.
    fn issue(&self, repo: &str, number: u64) -> Result<IssueInfo, BackendError>;

    /// Create an issue with the labels `labels`. Returns it as the server made it.
    fn create_issue(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        labels: &[&str],
    ) -> Result<IssueInfo, BackendError>;

    /// Replace the body of issue `number`.
    fn set_issue_body(&self, repo: &str, number: u64, body: &str) -> Result<(), BackendError>;

    /// Open the closed issue `number` again.
    fn reopen_issue(&self, repo: &str, number: u64) -> Result<(), BackendError>;

    /// Close issue `number` with the reason `reason`. The call has no check of its own: the
    /// caller owns the decision. On an issue that is closed already it writes the reason again,
    /// so a caller must not call it for a closed issue.
    fn close_issue(&self, repo: &str, number: u64, reason: CloseReason)
    -> Result<(), BackendError>;

    /// The pull requests that refer to issue `number` (in their text or in a comment), as the
    /// history of the issue names them. A reference from an issue that is no pull request is
    /// left out. The list is a hint from text that anyone can write: it can name a pull request
    /// of any repo, and the caller must judge each one.
    fn pulls_referring(&self, repo: &str, number: u64) -> Result<ReferringPulls, BackendError>;

    /// Every issue of `repo` with `label` in `state`, without pull requests. A list that is
    /// too long to read whole is an error.
    fn issues_labelled(
        &self,
        repo: &str,
        label: &str,
        state: IssueState,
    ) -> Result<Vec<IssueSummary>, BackendError>;

    /// The closed issues of `repo` with `label`, newest change first, at most `n`: a sample of
    /// the recent ones, not the list.
    fn newest_closed_issues(
        &self,
        repo: &str,
        label: &str,
        n: usize,
    ) -> Result<Vec<IssueSummary>, BackendError>;

    /// Does `repo` have the label `name`? A read that fails is `false`.
    fn label_exists(&self, repo: &str, name: &str) -> bool;

    /// Create the label `name` in `repo`. A label that exists already is no error.
    fn create_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), BackendError>;

    /// Put the label `name` on issue `number`. The label must exist in the repo.
    fn add_label(&self, repo: &str, number: u64, name: &str) -> Result<(), BackendError>;

    /// Take the label `name` off issue `number`. A label that is not on the issue is no
    /// error: that is the wanted state.
    fn remove_label(&self, repo: &str, number: u64, name: &str) -> Result<(), BackendError>;

    /// All comments of issue `number` of `repo`, oldest first. With `tag`, `Unchanged` when the
    /// list did not change since the read that gave the tag. A list that is too long to read
    /// whole is an error.
    fn issue_comments(
        &self,
        repo: &str,
        number: u64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError>;

    /// The comments of every issue of `repo` that changed at or after `since_epoch`, newest
    /// change first, each comment one time. With `tag`, `Unchanged` as for
    /// [`Record::issue_comments`]. The age of the repo is no reason for an error: a host that
    /// bounds one list read reads a longer feed in more than one read. An error
    /// ([`BackendError::PageLimit`]) is right only past a bound that stops a runaway read.
    fn comments_since(
        &self,
        repo: &str,
        since_epoch: i64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError>;

    /// Every comment of every issue of `repo`, newest change first, each comment one time:
    /// [`Record::comments_since`] from time 0 for a reader that wants the whole feed and keeps
    /// it (`status`, `audit`). A host may read further than for `comments_since` before it
    /// stops a runaway read, and it stops with [`BackendError::BudgetReserve`] before the read
    /// uses up the request budget of the account. `progress` gets the number of pages read so
    /// far and the requests that the account has left (`None`: not known), now and then during
    /// a long read.
    fn comments_all(
        &self,
        repo: &str,
        _progress: &dyn Fn(usize, Option<u64>),
    ) -> Result<Vec<CommentData>, BackendError> {
        match self.comments_since(repo, 0, None)? {
            CommentsRead::Changed { comments, .. } => Ok(comments),
            CommentsRead::Unchanged => Err(BackendError::Shape(format!(
                "comments feed of {repo}: `not modified` for a read without a tag"
            ))),
        }
    }

    /// The edit history of each comment of `node_ids`, in the order of the host. A comment that
    /// the host does not return is left out. A failed read is an error.
    fn comment_edits(&self, node_ids: &[String]) -> Result<Vec<EditHistory>, BackendError>;

    /// Post a comment with `body` on issue `number` of `repo`. One request: no retry here.
    fn post_comment(
        &self,
        repo: &str,
        number: u64,
        body: &str,
    ) -> Result<PostedComment, BackendError>;

    /// Replace the body of comment `id` of `repo`.
    fn edit_comment(&self, repo: &str, id: u64, body: &str) -> Result<(), BackendError>;

    /// Delete comment `id` of `repo`.
    fn delete_comment(&self, repo: &str, id: u64) -> Result<(), BackendError>;
}
