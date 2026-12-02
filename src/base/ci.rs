//! The results of the checks of one commit, as values: a run, a check of a run, a status. The
//! backend reads them (`backend::checks`), and the judge reads only these values
//! (`domain::ci::evaluate`). A field that the answer of the server does not have, or has in
//! another type, is `None` (an id is 0): the judge decides what that means.

/// One run of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Run {
    /// 0 when the answer has no id.
    pub id: u64,
    pub name: Option<String>,
    /// What started the run (`push`, `pull_request`, `schedule`, ...).
    pub event: Option<String>,
    /// `completed`, or the state of a run that is not finished.
    pub status: Option<String>,
    pub conclusion: Option<String>,
    /// The commit that the run ran on.
    pub head_sha: Option<String>,
    /// The id that the checks of this run share.
    pub check_suite_id: Option<u64>,
    /// The page that shows the run.
    pub html_url: Option<String>,
    /// The time of the last change of the run, as the server writes it.
    pub updated_at: Option<String>,
}

/// One check of a commit (a job of a run, or the check of another app).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CheckRun {
    /// 0 when the answer has no id.
    pub id: u64,
    pub name: Option<String>,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub head_sha: Option<String>,
    /// The id that this check shares with its run ([`Run::check_suite_id`]).
    pub check_suite_id: Option<u64>,
    pub html_url: Option<String>,
    /// The time at which the check completed, as the server writes it.
    pub completed_at: Option<String>,
}

/// The combined status of a commit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CombinedStatus {
    pub sha: Option<String>,
    /// How many statuses the commit has.
    pub total_count: Option<u64>,
    pub state: Option<String>,
}

/// One commit status (a result that an external system reported).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusItem {
    /// 0 when the answer has no id. A higher id is a newer status.
    pub id: u64,
    pub context: Option<String>,
    pub state: Option<String>,
    pub target_url: Option<String>,
    /// The time of the last change of the status, as the server writes it.
    pub updated_at: Option<String>,
}

/// A list from an answer of the server, or the text that says why the answer is no such list.
/// The judge raises that text as an error at the point where it reads the list, so a source
/// with a wrong shape is an error exactly when it is used.
pub type Shaped<T> = Result<T, String>;
