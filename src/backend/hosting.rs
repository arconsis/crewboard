//! The repo and its pull requests (facts 8 to 10 of `docs/design/backend-contract.md`): the
//! reads of a pull request (one PR, the open ones, the files of one), the merge at a commit, the
//! delete of a branch, reads of a repo (a file, a directory, a comparison, the branches), and
//! the rule of the default branch that `init` makes, and the trust root: a file of the default
//! branch and the guard of that branch.

use crate::base::BackendError;
use serde_json::Value;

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

/// One file of a repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFile {
    /// The text, or why there is none, as text that completes `<file> ...`.
    pub text: Result<String, String>,
    /// The blob SHA; empty when the answer has none.
    pub sha: String,
}

/// One commit of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub sha: String,
    /// The time of the commit as the server writes it (not parsed).
    pub date: String,
    pub message: String,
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

/// The open pull requests of one repo, read a page at a time and kept. A search reads the next
/// page only when the pages read so far hold no hit, so a search costs one read while its pull
/// request is on the first page.
pub trait OpenPullPages {
    /// The pages read so far.
    fn pages(&self) -> usize;

    /// The first pull request that `hit` accepts, in list order. Reads the next pages until one
    /// holds a hit or the list ends. A list that is too long to read to its end without a hit
    /// is an error.
    fn find(
        &mut self,
        hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, BackendError>;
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

    /// The open pull requests of `repo` in the order `order`, with the first page read
    /// ([`OpenPullPages`]).
    fn open_pull_pages<'a>(
        &'a self,
        repo: &str,
        order: Order,
    ) -> Result<Box<dyn OpenPullPages + 'a>, BackendError>;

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

    /// One file of `repo` at `git_ref` (`None`: the default branch). `path` and `git_ref` go
    /// into the request as they are: a caller encodes them when they may hold special
    /// characters. A file that is not there is the "not found" error of the server.
    fn repo_file(
        &self,
        repo: &str,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<RepoFile, BackendError>;

    /// One file of the default branch of `repo`: the trust root (`AUTHORITY.md`, the board
    /// file). The call takes no ref argument. A path that is no plain file path (the rule of
    /// `base::trust_path`: no `?`, `#`, `.`, `..` or empty segment, leading `/`, backslash, white
    /// space at either end, control or invisible format character) is an error and no request
    /// is sent; each segment of the path is encoded. A file that is not
    /// there is the "not found" error of the server.
    fn default_branch_file(&self, repo: &str, path: &str) -> Result<RepoFile, BackendError>;

    /// The branch `branch` of `repo` as the server answers (the name is encoded for the path).
    /// The branch guard judges it (`domain::branch_guard`).
    fn branch_info(&self, repo: &str, branch: &str) -> Result<Value, BackendError>;

    /// The rules that apply to the branch `branch` of `repo` as the server answers (the name is
    /// encoded for the path). The branch guard judges them.
    fn branch_rule_list(&self, repo: &str, branch: &str) -> Result<Value, BackendError>;

    /// The names of the entries of the directory `dir` of `repo` at `git_ref` (`dir` empty:
    /// the root). An answer that is no list gives no names. A directory that is not there is
    /// the "not found" error of the server.
    fn dir_names(&self, repo: &str, dir: &str, git_ref: &str) -> Result<Vec<String>, BackendError>;

    /// Is the branch protected by the older kind of rule? `None`: the answer does not say, or
    /// the read failed. The branch name is encoded for the path.
    fn branch_protected(&self, repo: &str, branch: &str) -> Option<bool>;

    /// Does a rule of the newer kind apply to the branch? `None`: the answer does not say, or
    /// the read failed. The branch name is encoded for the path.
    fn branch_has_rules(&self, repo: &str, branch: &str) -> Option<bool>;

    /// The state of the rule `name` of `repo` (for example `active`), or `unknown` when the
    /// rule names none. `None`: the answer of one read of the rules does not hold such a rule
    /// (there is none, the answer is no list, or the list is longer than the answer), or the
    /// read failed.
    fn rule_state(&self, repo: &str, name: &str) -> Option<String>;

    /// Create the rule `name` for the default branch of `repo`: a change needs a pull request
    /// (no approval is required), no force push, no deletion. A repo admin can pass it, on a
    /// pull request only.
    fn require_pull_request_on_default_branch(
        &self,
        repo: &str,
        name: &str,
    ) -> Result<(), BackendError>;

    /// The commits of `repo` from the time `since` on, at most `max_pages` pages of 100, each
    /// page read one time without a repeat. The request names no branch: the server gives the
    /// commits of its default branch. `since` is a UTC timestamp as the server reads it
    /// (`2026-01-02T03:04:05Z`) and goes into the request as it is. `truncated`: more commits
    /// were left, and then `items` is empty: no part of a cut list counts. A commit without an
    /// id, a time or a message is an error.
    fn commits_since(
        &self,
        repo: &str,
        since: &str,
        max_pages: usize,
    ) -> Result<Listed<CommitInfo>, BackendError>;
}
