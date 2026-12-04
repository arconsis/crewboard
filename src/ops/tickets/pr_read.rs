//! What GitHub says about a candidate PR, for the commands that judge a merged PR
//! (`owner_merge`, `merged_pr`, `merged_unverified`).

use crate::backend::hosting::{Hosting, Pull};
use crate::backend::optional;
use crate::ctx::Ctx;
use crate::error::CbResult;

/// What GitHub says about a candidate PR, as far as the judgement needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPr {
    pub repo: String,
    pub number: u64,
    pub merged: bool,
    pub body: String,
    /// `merged_by.login`.
    pub merged_by: Option<String>,
    /// `merged_by.id`: a maintainer's merge counts only with the pinned user id.
    pub merged_by_id: Option<u64>,
    /// `merged_at` in Unix seconds: a maintainer's merge counts inside a stretch of its login.
    pub merged_at: Option<i64>,
    pub merge_commit: Option<String>,
    /// `head.sha`: the head of the PR (for a merged PR, the head that was merged).
    pub head_sha: Option<String>,
    /// `base.ref`: the base branch of the PR.
    pub base: Option<String>,
}

impl MergedPr {
    pub fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo, self.number)
    }

    fn from_pull(repo: &str, number: u64, p: Pull) -> MergedPr {
        MergedPr {
            repo: repo.to_string(),
            number,
            merged: p.merged,
            body: p.body.unwrap_or_default(),
            merged_at: p.merged_at.as_deref().and_then(crate::clock::parse_ts),
            merged_by: p.merged_by,
            merged_by_id: p.merged_by_id,
            merge_commit: p.merge_commit_sha,
            head_sha: p.head_sha,
            base: p.base_ref,
        }
    }
}

pub(super) fn read_pr(ctx: &Ctx, repo: &str, number: u64) -> CbResult<Option<MergedPr>> {
    let got = optional(ctx.client().pull(repo, number))?;
    Ok(got.map(|p| MergedPr::from_pull(repo, number, p)))
}
