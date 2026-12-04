//! The results of the checks of one commit (fact 11 of `docs/design/backend-contract.md`), and
//! the reads that say whether checks run and are required: the files that define the checks, a
//! branch and its rules.
//!
//! The results of the checks of a commit are values (`base::ci`): the judge
//! (`domain::ci::evaluate`) reads no answer of a server. The answers about a branch and its
//! rules are still JSON in the shape of GitHub, because the judge of the triggers
//! (`domain::ci::triggers`) reads that shape.

use crate::base::BackendError;
use serde_json::Value;

pub use crate::base::ci::{CheckRun, CombinedStatus, Run, Shaped, StatusItem};

/// One read of a source of check results: what it holds, or the reason that the source cannot
/// be read. An unreadable source is never judged as green.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceRead<T> {
    Read(T),
    Unreadable(String),
}

/// The read of the rules of a branch: the answer, or the refusal of the server with its HTTP
/// status and text. The judge reads both: a plan without such rules answers with a refusal.
#[derive(Debug, Clone, PartialEq)]
pub enum RulesRead {
    Body(Value),
    Refused { status: u16, message: String },
}

/// The reads of the checks of a commit, and of what decides whether checks run and are required.
pub trait Checks {
    /// The workflow runs of the commit `sha` in `repo`, every page. `declared` is true when the
    /// ticket declares that it has no CI.
    ///
    /// Unreadable: the token may not read the source, the source has more pages than the bound,
    /// or (only with `declared`) the source does not exist. Every other error is returned: a
    /// source that does not exist without `declared`, a server error, a rate limit, the network.
    /// An answer of another shape is not an error of the read: it is the `Err` of [`Shaped`].
    /// This is a duty of each implementation, and the trait cannot enforce it: a broken answer
    /// must never come back as an empty list, because an empty list can be judged as "no CI".
    fn runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<Run>>>, BackendError>;

    /// The checks of the commit `sha`, every page. Unreadable and errors as for [`Checks::runs`].
    fn check_runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<CheckRun>>>, BackendError>;

    /// The combined status of the commit `sha`. Unreadable and errors as for [`Checks::runs`].
    fn combined_status(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<CombinedStatus>, BackendError>;

    /// The statuses of the commit `sha`, every page. Unreadable and errors as for
    /// [`Checks::runs`].
    fn statuses(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<StatusItem>>>, BackendError>;

    /// The run `id` of `repo`, or `None` when it does not exist.
    fn run(&self, repo: &str, id: u64) -> Result<Option<Run>, BackendError>;

    /// The names of the checks that the branch `base` of `repo` requires, sorted and without
    /// doubles, or `None` when the branch has no such list or the token cannot read it. An
    /// answer that names no such list at all is an error.
    fn required(&self, repo: &str, base: &str) -> Result<Option<Vec<String>>, BackendError>;

    /// The files of `repo` that define its checks, each with its name and its text, at the
    /// commit `at` (`None`: the default branch). A repo without such files gives an empty list.
    /// At most a fixed number of files is read. A file that cannot be fetched, or that cannot be
    /// read as text (no content, not base64, not UTF-8), is always an error with its reason.
    /// With `strict`, more files than the limit or an entry without a path is an error too;
    /// without it, the files past the limit and such entries are left out.
    fn definitions(
        &self,
        repo: &str,
        at: Option<&str>,
        strict: bool,
    ) -> Result<Vec<(String, String)>, BackendError>;

    /// The answer that describes the branch `branch` of `repo` and its protection.
    fn branch(&self, repo: &str, branch: &str) -> Result<Value, BackendError>;

    /// The rules that apply to the branch `branch` of `repo`. Only the first page (100 rules)
    /// is read. A refusal of the server is a result; any other error (the network, the login, a
    /// bad answer) is returned.
    fn branch_rules(&self, repo: &str, branch: &str) -> Result<RulesRead, BackendError>;

    /// The name of the default branch of `repo`, or `None` when it cannot be read.
    fn default_branch(&self, repo: &str) -> Option<String>;

    /// The same reads, and `on_request` is called once before each read of one answer (a read
    /// of a list is one call per page; a repeat that the backend makes by itself after a fault
    /// of the network is not counted again). For a caller that has a budget of requests.
    fn counted<'a>(&'a self, on_request: &'a dyn Fn()) -> Box<dyn Checks + 'a>;
}
