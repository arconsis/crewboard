//! The results of the checks of one commit (fact 11 of `docs/design/backend-contract.md`).
//!
//! The answers are still JSON in the shape of GitHub, because the judge
//! (`domain::ci::evaluate`) reads that shape. The paths, the pages and the rule that says when
//! a source is unreadable are behind the trait.

use crate::base::BackendError;
use serde_json::Value;

/// One source of check results for a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiSource {
    /// The workflow runs of the commit.
    Runs,
    /// The check runs of the commit.
    CheckRuns,
    /// The combined status of the commit.
    CombinedStatus,
    /// The list of the commit statuses.
    Statuses,
}

/// One read of a source: its answer with the items of every page, or the reason that the source
/// cannot be read. An unreadable source is never judged as green.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceRead {
    Body(Value),
    Unreadable(String),
}

/// The reads of the checks of a commit.
pub trait Checks {
    /// Read the source `which` of the commit `sha` in `repo`, every page. `declared` is true
    /// when the ticket declares that it has no CI.
    ///
    /// Unreadable: the token may not read the source, the source has more pages than the bound,
    /// or (only with `declared`) the source does not exist. Every other error is returned: a
    /// source that does not exist without `declared`, a server error, a rate limit, the network.
    fn source(
        &self,
        repo: &str,
        sha: &str,
        which: CiSource,
        declared: bool,
    ) -> Result<SourceRead, BackendError>;

    /// The run `id` of `repo`, or `None` when it does not exist.
    fn run(&self, repo: &str, id: u64) -> Result<Option<Value>, BackendError>;

    /// The answer that lists the checks that the branch `base` of `repo` requires, or `None`
    /// when the branch has no such list or the token cannot read it.
    fn required(&self, repo: &str, base: &str) -> Result<Option<Value>, BackendError>;
}
