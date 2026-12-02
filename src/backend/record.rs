//! The record: the threads that hold the signed messages (facts 1 to 7 of
//! `docs/design/backend-contract.md`). This step has the issue itself: read one, create one,
//! write its body, open it again, close it, the lists by label, the labels of an issue, and the
//! pull requests that refer to it. The comments
//! of an issue are not behind this trait yet.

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
}
