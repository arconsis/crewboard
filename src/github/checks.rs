//! The checks of a commit on GitHub: [`Checks`] over the REST API. The paths, the pages and
//! the rule that says when a source is unreadable are here, and the reads of the workflow
//! files, of a branch and of the branch rules.

use super::paging::MAX_PAGES;
use super::{Client, GhError, Rest, optional};
use crate::backend::checks::{Checks, CiSource, RulesRead, SourceRead};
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

/// At most this many workflow files are read.
const MAX_WORKFLOWS: usize = 40;

/// Read the workflow files of a repo through the contents API over any GET function, at
/// `git_ref` (a SHA; `None`: the default branch). A repo without `.github/workflows` gives an
/// empty list. With `strict`, more than [`MAX_WORKFLOWS`] workflow files, a listing entry
/// without a path, or a file whose content is not base64 text is an error instead of being
/// skipped or read as empty.
fn read_workflows_with(
    get: &dyn Fn(&str) -> Result<Rest, GhError>,
    repo: &str,
    git_ref: Option<&str>,
    strict: bool,
) -> Result<Vec<(String, String)>, GhError> {
    use base64::Engine;
    let at = git_ref
        .map(|r| format!("?ref={}", crate::rules::text::url_encode(r, false)))
        .unwrap_or_default();
    let Some(r) = optional(get(&format!("repos/{repo}/contents/.github/workflows{at}")))? else {
        return Ok(vec![]);
    };
    let list = r.body;
    let Some(arr) = list.as_array() else {
        return Err(GhError::Shape("workflow directory is not an array".into()));
    };
    let yml: Vec<&Value> = arr
        .iter()
        .filter(|f| {
            let name = f.get("name").and_then(Value::as_str).unwrap_or("");
            name.ends_with(".yml") || name.ends_with(".yaml")
        })
        .collect();
    if strict && yml.len() > MAX_WORKFLOWS {
        return Err(GhError::Shape(format!(
            "{} workflow files; crewboard reads at most {MAX_WORKFLOWS}",
            yml.len()
        )));
    }
    let mut out = Vec::new();
    for f in yml.into_iter().take(MAX_WORKFLOWS) {
        let name = f.get("name").and_then(Value::as_str).unwrap_or("");
        let path = f.get("path").and_then(Value::as_str).unwrap_or("");
        if strict && path.is_empty() {
            return Err(GhError::Shape(format!("workflow {name} has no path")));
        }
        let r = get(&format!("repos/{repo}/contents/{path}{at}"))?;
        let b64 = r.body.get("content").and_then(Value::as_str).unwrap_or("");
        let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        let text = base64::engine::general_purpose::STANDARD
            .decode(clean)
            .ok()
            .and_then(|b| String::from_utf8(b).ok());
        let text = match text {
            Some(t) => t,
            None if strict => {
                return Err(GhError::Shape(format!(
                    "the content of workflow {name} is not base64 text"
                )));
            }
            None => String::new(),
        };
        out.push((name.to_string(), text));
    }
    Ok(out)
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

    fn definitions(
        &self,
        repo: &str,
        at: Option<&str>,
        strict: bool,
    ) -> Result<Vec<(String, String)>, GhError> {
        read_workflows_with(self.0, repo, at, strict)
    }

    fn branch(&self, repo: &str, branch: &str) -> Result<Value, GhError> {
        let branch = crate::rules::text::url_encode(branch, true);
        Ok((self.0)(&format!("repos/{repo}/branches/{branch}"))?.body)
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<RulesRead, GhError> {
        let branch = crate::rules::text::url_encode(branch, true);
        match (self.0)(&format!(
            "repos/{repo}/rules/branches/{branch}?per_page=100"
        )) {
            Ok(r) => Ok(RulesRead::Body(r.body)),
            Err(GhError::Http {
                status, message, ..
            }) => Ok(RulesRead::Refused { status, message }),
            Err(e) => Err(e),
        }
    }

    fn default_branch(&self, repo: &str) -> Option<String> {
        (self.0)(&format!("repos/{repo}")).ok().and_then(|r| {
            r.body
                .get("default_branch")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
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

    fn definitions(
        &self,
        repo: &str,
        at: Option<&str>,
        strict: bool,
    ) -> Result<Vec<(String, String)>, GhError> {
        OverGet(&|p| self.get(p)).definitions(repo, at, strict)
    }

    fn branch(&self, repo: &str, branch: &str) -> Result<Value, GhError> {
        OverGet(&|p| self.get(p)).branch(repo, branch)
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<RulesRead, GhError> {
        OverGet(&|p| self.get(p)).branch_rules(repo, branch)
    }

    fn default_branch(&self, repo: &str) -> Option<String> {
        OverGet(&|p| self.get(p)).default_branch(repo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    /// The paths that the reads of `f` ask for; every answer is an empty object.
    fn paths(f: impl Fn(&OverGet)) -> Vec<String> {
        let log: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let get = |p: &str| -> Result<Rest, GhError> {
            log.borrow_mut().push(p.to_string());
            Ok(Rest {
                etag: None,
                link_next: None,
                body: json!({}),
            })
        };
        f(&OverGet(&get));
        log.into_inner()
    }

    #[test]
    fn a_branch_name_keeps_its_slash_and_a_ref_does_not() {
        // a branch is a path: `/` stays, every other special byte is encoded
        let got = paths(|c| {
            let _ = c.branch("o/r", "release/1.0 x");
            let _ = c.branch_rules("o/r", "release/1.0 x");
        });
        assert_eq!(
            got,
            vec![
                "repos/o/r/branches/release/1.0%20x",
                "repos/o/r/rules/branches/release/1.0%20x?per_page=100",
            ]
        );
        // a ref is a query value: `/` is encoded too. An answer that is no list is an error.
        let got = paths(|c| {
            assert!(c.definitions("o/r", Some("a/b c"), true).is_err());
        });
        assert_eq!(
            got,
            vec!["repos/o/r/contents/.github/workflows?ref=a%2Fb%20c"]
        );
        // without a ref the default branch is read
        let got = paths(|c| {
            let _ = c.definitions("o/r", None, false);
        });
        assert_eq!(got, vec!["repos/o/r/contents/.github/workflows"]);
    }
}
