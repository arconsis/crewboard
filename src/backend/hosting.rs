//! Pull requests (fact 10 of `docs/design/backend-contract.md`): the reads of a pull request
//! (one PR, the open ones, the files of one), the merge at a commit, and the delete of a branch.

use crate::base::BackendError;

/// A list read with a bound: the items, and whether more were left after the last page read.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

/// One pull request as the server gives it. A field that the answer does not have (or has as
/// null or of another type) is `None`; each caller decides what that means.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pull {
    /// `open` or `closed`.
    pub state: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    /// `head.ref`: the branch of the head.
    pub head_ref: Option<String>,
    /// `head.sha`.
    pub head_sha: Option<String>,
    /// `head.repo.full_name`: the repo of the head branch (another one for a PR from a fork).
    pub head_repo: Option<String>,
    /// `base.ref`: the branch that the PR merges into.
    pub base_ref: Option<String>,
    /// `base.repo.default_branch`: the default branch of the repo of the PR.
    pub base_default: Option<String>,
    pub mergeable_state: Option<String>,
    /// `merged` is true, or `merged_at` is set.
    pub merged: bool,
    /// `merged_by.login`.
    pub merged_by: Option<String>,
    /// `merged_by.id`.
    pub merged_by_id: Option<u64>,
    /// `merged_at`: when the PR was merged (ISO 8601, UTC).
    pub merged_at: Option<String>,
    pub merge_commit_sha: Option<String>,
}

/// One PR as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullSummary {
    pub number: u64,
    /// The branch of the head.
    pub head_ref: String,
    pub head_sha: String,
    /// The branch that the PR merges into.
    pub base_ref: String,
}

/// The order of the open PR list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The order of the server: the newest PR first.
    Created,
    /// The PR with the newest change first.
    Updated,
}

/// One file of a PR: its path, and the old path of a renamed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullFile {
    pub filename: String,
    pub previous_filename: Option<String>,
}

/// The answer to "which branches start with this text" ([`Hosting::first_branch_starting`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchMatch {
    /// The answer is no list: nothing is known.
    NoList,
    /// No branch starts with the text.
    Empty,
    /// At least one branch does. The name of the first one, or `None` when its entry names no
    /// branch.
    First(Option<String>),
}

/// What [`Hosting::delete_branch`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchDelete {
    /// The server deleted the branch.
    Deleted,
    /// No request was sent; the text says why.
    NotSent(String),
}

/// The reads of pull requests, the merge and the delete of a branch.
pub trait Hosting {
    /// The pull request `number` of `repo`. One that is not there is the "not found" error of
    /// the backend ([`BackendError::is_not_found`]).
    fn pull(&self, repo: &str, number: u64) -> Result<Pull, BackendError>;

    /// Every open pull request of `repo`. A list that is too long to read whole is an error.
    /// An entry without the fields of [`PullSummary`] is left out.
    fn open_pulls(&self, repo: &str, order: Order) -> Result<Vec<PullSummary>, BackendError>;

    /// The first open pull request of `repo` that `hit` accepts, in the order `order`. The list
    /// is read a page at a time, and only as far as the first hit. A list that is too long to
    /// read to its end without a hit is an error.
    fn find_open_pull(
        &self,
        repo: &str,
        order: Order,
        hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, BackendError>;

    /// The files of the pull request `number`, at most `max_pages` pages of 100. `truncated`:
    /// more files were left after the last page read.
    fn pull_files(
        &self,
        repo: &str,
        number: u64,
        max_pages: usize,
    ) -> Result<Listed<PullFile>, BackendError>;

    /// Merge the pull request `number` of `repo` with the merge method `method`, only if its
    /// head is still the commit `sha`: when the head moved, the server refuses and nothing is
    /// merged. There is no merge without a `sha`; the server makes the check, and the caller
    /// gives the SHA that was verified. Returns the merge commit, if the answer names it. A
    /// refusal of the server (not mergeable, head moved, method not allowed) is its HTTP error.
    /// This is a write: the write cap of a wake can refuse it before it is sent.
    fn merge_pull(
        &self,
        repo: &str,
        number: u64,
        sha: &str,
        method: &str,
    ) -> Result<Option<String>, BackendError>;

    /// Delete the branch `branch` of `repo`. The caller decides whether the branch is its own
    /// to delete. For a name with an empty segment or a dot segment (`.` or `..`) nothing is
    /// sent ([`BranchDelete::NotSent`]): such a name could reach another ref, and no real
    /// branch has one. A branch that is gone already is the HTTP error of the server.
    fn delete_branch(&self, repo: &str, branch: &str) -> Result<BranchDelete, BackendError>;

    /// How many commits the commit `head` is behind the branch `base`. `None`: the answer does
    /// not say.
    fn commits_behind(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Option<u64>, BackendError>;

    /// The branches of `repo` whose name starts with `start`: whether there is one, and the
    /// name of the first.
    fn first_branch_starting(&self, repo: &str, start: &str) -> Result<BranchMatch, BackendError>;

    /// The name of the default branch of `repo`. `None`: the answer names none. A read that
    /// fails is an error here (the same read in `Checks` gives `None`).
    fn default_branch_of(&self, repo: &str) -> Result<Option<String>, BackendError>;

    /// The files that differ between the merge base of the branch `base` and `head` and the
    /// commit `head`, in one request. The server lists a bounded number of files and has no
    /// further page; the caller knows the bound. The branch is named so that a tag of the same
    /// name cannot be meant. A file without a name is an error, not a skip.
    fn compare_files(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Vec<PullFile>, BackendError>;
}
