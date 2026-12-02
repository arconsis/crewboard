//! The checks of a commit on GitHub: [`Checks`] over the REST API. The paths, the pages and
//! the rule that says when a source is unreadable are here.

use super::paging::MAX_PAGES;
use super::{Client, GhError, Rest, optional};
use crate::backend::checks::{Checks, CiSource, SourceRead};
use serde_json::Value;

/// [`Checks`] over any GET function: the client of a command, a GET that counts its calls, or
/// the recorded answers of a test.
pub struct OverGet<'a>(pub &'a dyn Fn(&str) -> Result<Rest, GhError>);

/// Why a 403 on a CI source is "unreadable": names the endpoint class and the permission
/// that GitHub says the token lacks (header `x-accepted-github-permissions`).
fn unreadable_why(status: u16, message: &str, perms: Option<&str>) -> String {
    match (status, perms) {
        (403, Some(p)) => format!("HTTP 403, token lacks {p}"),
        (403, None) => format!("HTTP 403, token lacks a permission ({message})"),
        _ => format!("HTTP {status}: {message}"),
    }
}

/// Read one CI source, every page. The items of a later page join the list of the first
/// answer ([`list_mut`]). A list longer than `MAX_PAGES` pages is unreadable: a part of the CI
/// is never judged as the whole.
fn read_source(
    get: &dyn Fn(&str) -> Result<Rest, GhError>,
    path: &str,
    declared: bool,
) -> Result<SourceRead, GhError> {
    let first = match get(path) {
        Ok(r) => r,
        Err(e) => return refused(e, declared),
    };
    let mut body = first.body;
    let mut next = first.link_next;
    let mut pages = 1;
    while let Some(url) = next.take() {
        if pages >= MAX_PAGES {
            return Ok(SourceRead::Unreadable(format!(
                "more than {MAX_PAGES} pages of 100"
            )));
        }
        let page = match get(&url) {
            Ok(r) => r,
            Err(e) => return refused(e, declared),
        };
        pages += 1;
        next = page.link_next;
        let (Some(all), Some(more)) = (list_mut(&mut body), list_of(page.body)) else {
            return Ok(SourceRead::Unreadable(format!(
                "page {pages} is not a list"
            )));
        };
        all.extend(more);
    }
    Ok(SourceRead::Body(body))
}

/// The list of a CI answer: the answer itself, or its `workflow_runs`, `check_runs` or
/// `statuses` (the combined status).
fn list_mut(body: &mut Value) -> Option<&mut Vec<Value>> {
    if body.is_array() {
        return body.as_array_mut();
    }
    let key = ["workflow_runs", "check_runs", "statuses"]
        .into_iter()
        .find(|k| body.get(k).is_some_and(Value::is_array))?;
    body.get_mut(key)?.as_array_mut()
}

fn list_of(mut body: Value) -> Option<Vec<Value>> {
    list_mut(&mut body).map(std::mem::take)
}

/// A failed read of a CI source: a 403 (not a rate limit), and a 404 of a declared source, make
/// the source unreadable; any other error stops the judgement.
fn refused(e: GhError, declared: bool) -> Result<SourceRead, GhError> {
    match e {
        GhError::Http {
            status,
            message,
            accepted_permissions,
        } if (status == 403 && !message.starts_with("rate limited"))
            || (declared && status == 404) =>
        {
            Ok(SourceRead::Unreadable(unreadable_why(
                status,
                &message,
                accepted_permissions.as_deref(),
            )))
        }
        e => Err(e),
    }
}

impl Checks for OverGet<'_> {
    fn source(
        &self,
        repo: &str,
        sha: &str,
        which: CiSource,
        declared: bool,
    ) -> Result<SourceRead, GhError> {
        let path = match which {
            CiSource::Runs => format!("repos/{repo}/actions/runs?head_sha={sha}&per_page=100"),
            CiSource::CheckRuns => format!("repos/{repo}/commits/{sha}/check-runs?per_page=100"),
            CiSource::CombinedStatus => format!("repos/{repo}/commits/{sha}/status"),
            CiSource::Statuses => format!("repos/{repo}/commits/{sha}/statuses?per_page=100"),
        };
        read_source(self.0, &path, declared)
    }

    fn run(&self, repo: &str, id: u64) -> Result<Option<Value>, GhError> {
        let path = format!("repos/{repo}/actions/runs/{id}");
        Ok(optional((self.0)(&path))?.map(|r| r.body))
    }

    // Branch protection: 404 (not protected) and 403 (token cannot read it) both mean
    // "no list of required contexts".
    fn required(&self, repo: &str, base: &str) -> Result<Option<Value>, GhError> {
        match (self.0)(&format!(
            "repos/{repo}/branches/{base}/protection/required_status_checks"
        )) {
            Ok(r) => Ok(Some(r.body)),
            Err(GhError::Http {
                status: 403 | 404, ..
            }) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl Checks for Client {
    fn source(
        &self,
        repo: &str,
        sha: &str,
        which: CiSource,
        declared: bool,
    ) -> Result<SourceRead, GhError> {
        OverGet(&|p| self.get(p)).source(repo, sha, which, declared)
    }

    fn run(&self, repo: &str, id: u64) -> Result<Option<Value>, GhError> {
        OverGet(&|p| self.get(p)).run(repo, id)
    }

    fn required(&self, repo: &str, base: &str) -> Result<Option<Value>, GhError> {
        OverGet(&|p| self.get(p)).required(repo, base)
    }
}
