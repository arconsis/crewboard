//! The checks of a commit on GitHub: [`Checks`] over the REST API. The paths, the pages and
//! the rule that says when a source is unreadable are here, and the reads of the workflow
//! files, of a branch and of the branch rules.

use super::paging::MAX_PAGES;
use super::{BackendError, Client, Rest, optional};
use crate::backend::checks::{
    CheckRun, Checks, CombinedStatus, RulesRead, Run, Shaped, SourceRead, StatusItem,
};
use serde_json::Value;

/// [`Checks`] over any GET function: the client of a command, or the recorded answers of a
/// test.
pub struct OverGet<'a>(pub &'a dyn Fn(&str) -> Result<Rest, BackendError>);

/// One read of a CI source before its answer is parsed: the answer with the items of every
/// page, or the reason that the source cannot be read.
#[derive(Debug, Clone, PartialEq)]
enum RawRead {
    Body(Value),
    Unreadable(String),
}

impl RawRead {
    /// The parsed form of the read.
    fn map<T>(self, parse: impl FnOnce(&Value) -> T) -> SourceRead<T> {
        match self {
            RawRead::Body(b) => SourceRead::Read(parse(&b)),
            RawRead::Unreadable(why) => SourceRead::Unreadable(why),
        }
    }
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn id_of(v: &Value) -> u64 {
    v.get("id").and_then(Value::as_u64).unwrap_or(0)
}

/// The list `key` of an answer, or the text that says what the answer is.
fn list<'a>(body: &'a Value, key: &str, what: &str) -> Shaped<&'a Vec<Value>> {
    body.get(key).and_then(Value::as_array).ok_or_else(|| {
        format!(
            "{what} answer has no `{key}` list (got {})",
            match body {
                Value::Object(o) => format!(
                    "object with keys {:?}",
                    o.keys().take(5).collect::<Vec<_>>()
                ),
                other => other.to_string().chars().take(60).collect(),
            }
        )
    })
}

/// One workflow run of an answer.
pub(crate) fn parse_run(v: &Value) -> Run {
    Run {
        id: id_of(v),
        name: text(v, "name"),
        event: text(v, "event"),
        status: text(v, "status"),
        conclusion: text(v, "conclusion"),
        head_sha: text(v, "head_sha"),
        check_suite_id: v.get("check_suite_id").and_then(Value::as_u64),
        html_url: text(v, "html_url"),
        updated_at: text(v, "updated_at"),
    }
}

/// The runs of a `GET actions/runs?head_sha=` answer.
pub(crate) fn parse_runs(body: &Value) -> Shaped<Vec<Run>> {
    Ok(list(body, "workflow_runs", "workflow runs")?
        .iter()
        .map(parse_run)
        .collect())
}

/// The check runs of a `GET commits/{sha}/check-runs` answer.
pub(crate) fn parse_check_runs(body: &Value) -> Shaped<Vec<CheckRun>> {
    Ok(list(body, "check_runs", "check runs")?
        .iter()
        .map(|v| CheckRun {
            id: id_of(v),
            name: text(v, "name"),
            status: text(v, "status"),
            conclusion: text(v, "conclusion"),
            head_sha: text(v, "head_sha"),
            check_suite_id: v.pointer("/check_suite/id").and_then(Value::as_u64),
            html_url: text(v, "html_url"),
            completed_at: text(v, "completed_at"),
        })
        .collect())
}

/// The combined status of a `GET commits/{sha}/status` answer.
pub(crate) fn parse_combined(body: &Value) -> CombinedStatus {
    CombinedStatus {
        sha: text(body, "sha"),
        total_count: body.get("total_count").and_then(Value::as_u64),
        state: text(body, "state"),
    }
}

/// The statuses of a `GET commits/{sha}/statuses` answer.
pub(crate) fn parse_statuses(body: &Value) -> Shaped<Vec<StatusItem>> {
    let arr = body.as_array().ok_or_else(|| {
        format!(
            "statuses answer is not a list ({})",
            body.to_string().chars().take(60).collect::<String>()
        )
    })?;
    Ok(arr
        .iter()
        .map(|s| StatusItem {
            id: id_of(s),
            context: text(s, "context"),
            state: text(s, "state"),
            target_url: text(s, "target_url"),
            updated_at: text(s, "updated_at"),
        })
        .collect())
}

/// The contexts that the branch protection requires, from the answer of
/// `GET /repos/{r}/branches/{b}/protection/required_status_checks`.
pub(crate) fn parse_required(body: &Value) -> Result<Vec<String>, BackendError> {
    if body.get("contexts").is_none() && body.get("checks").is_none() {
        return Err(BackendError::Shape(
            "required_status_checks answer has neither `contexts` nor `checks`".into(),
        ));
    }
    let mut out: Vec<String> = Vec::new();
    if let Some(a) = body.get("contexts").and_then(Value::as_array) {
        out.extend(a.iter().filter_map(|c| c.as_str().map(str::to_string)));
    }
    if let Some(a) = body.get("checks").and_then(Value::as_array) {
        out.extend(a.iter().filter_map(|c| text(c, "context")));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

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
    get: &dyn Fn(&str) -> Result<Rest, BackendError>,
    path: &str,
    declared: bool,
) -> Result<RawRead, BackendError> {
    let first = match get(path) {
        Ok(r) => r,
        Err(e) => return refused(e, declared),
    };
    let mut body = first.body;
    let mut next = first.link_next;
    let mut pages = 1;
    while let Some(url) = next.take() {
        if pages >= MAX_PAGES {
            return Ok(RawRead::Unreadable(format!(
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
            return Ok(RawRead::Unreadable(format!("page {pages} is not a list")));
        };
        all.extend(more);
    }
    Ok(RawRead::Body(body))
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
fn refused(e: BackendError, declared: bool) -> Result<RawRead, BackendError> {
    match e {
        BackendError::Http {
            status,
            message,
            accepted_permissions,
        } if (status == 403 && !message.starts_with("rate limited"))
            || (declared && status == 404) =>
        {
            Ok(RawRead::Unreadable(unreadable_why(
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

/// What the reason [`super::api::contents::NO_CONTENT`] of the decoder means for a workflow.
const NO_CONTENT_HINT: &str = " (a directory, a submodule, a symlink that is not to a file, or a file over the 1 MB limit of the contents API)";

/// Read the workflow files of a repo through the contents API over any GET function, at
/// `git_ref` (a SHA; `None`: the default branch). A repo without `.github/workflows` gives an
/// empty list. A listed file that cannot be read as text (a directory, a file over the 1 MB
/// limit of the contents API, text that is not base64 or not UTF-8) is an error in both modes,
/// with its reason: it is never judged as an empty file. With `strict`, more than
/// [`MAX_WORKFLOWS`] workflow files or a listing entry without a path is an error too, instead
/// of being skipped.
fn read_workflows_with(
    get: &dyn Fn(&str) -> Result<Rest, BackendError>,
    repo: &str,
    git_ref: Option<&str>,
    strict: bool,
) -> Result<Vec<(String, String)>, BackendError> {
    let at = git_ref
        .map(|r| format!("?ref={}", crate::rules::text::url_encode(r, false)))
        .unwrap_or_default();
    let Some(r) = optional(get(&format!("repos/{repo}/contents/.github/workflows{at}")))? else {
        return Ok(vec![]);
    };
    let list = r.body;
    let Some(arr) = list.as_array() else {
        return Err(BackendError::Shape(
            "workflow directory is not an array".into(),
        ));
    };
    let yml: Vec<&Value> = arr
        .iter()
        .filter(|f| {
            let name = f.get("name").and_then(Value::as_str).unwrap_or("");
            name.ends_with(".yml") || name.ends_with(".yaml")
        })
        .collect();
    if strict && yml.len() > MAX_WORKFLOWS {
        return Err(BackendError::Shape(format!(
            "{} workflow files; crewboard reads at most {MAX_WORKFLOWS}",
            yml.len()
        )));
    }
    let mut out = Vec::new();
    for f in yml.into_iter().take(MAX_WORKFLOWS) {
        let name = f.get("name").and_then(Value::as_str).unwrap_or("");
        let path = f.get("path").and_then(Value::as_str).unwrap_or("");
        if path.is_empty() {
            if strict {
                return Err(BackendError::Shape(format!("workflow {name} has no path")));
            }
            // without a path the read would name the root of the repo, which has no text
            continue;
        }
        // the path is a name from the server: encoded, so a `?` or a `#` in a file name cannot
        // name another ref or cut the request
        let path = crate::rules::text::url_encode(path, true);
        let r = get(&format!("repos/{repo}/contents/{path}{at}"))?;
        // the one decoder of repo files: a file without text is an error with its reason in
        // both modes, so the judges never read it as an empty file
        let text = super::api::contents::decode_contents(&r.body).map_err(|why| {
            let hint = if why == super::api::contents::NO_CONTENT {
                NO_CONTENT_HINT
            } else {
                ""
            };
            BackendError::Shape(format!("workflow {name} {why}{hint}"))
        })?;
        out.push((name.to_string(), text));
    }
    Ok(out)
}

impl Checks for OverGet<'_> {
    fn runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<Run>>>, BackendError> {
        let path = format!("repos/{repo}/actions/runs?head_sha={sha}&per_page=100");
        Ok(read_source(self.0, &path, declared)?.map(parse_runs))
    }

    fn check_runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<CheckRun>>>, BackendError> {
        let path = format!("repos/{repo}/commits/{sha}/check-runs?per_page=100");
        Ok(read_source(self.0, &path, declared)?.map(parse_check_runs))
    }

    fn combined_status(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<CombinedStatus>, BackendError> {
        let path = format!("repos/{repo}/commits/{sha}/status");
        Ok(read_source(self.0, &path, declared)?.map(parse_combined))
    }

    fn statuses(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<StatusItem>>>, BackendError> {
        let path = format!("repos/{repo}/commits/{sha}/statuses?per_page=100");
        Ok(read_source(self.0, &path, declared)?.map(parse_statuses))
    }

    fn run(&self, repo: &str, id: u64) -> Result<Option<Run>, BackendError> {
        let path = format!("repos/{repo}/actions/runs/{id}");
        Ok(optional((self.0)(&path))?.map(|r| parse_run(&r.body)))
    }

    // Branch protection: 404 (not protected) and 403 (token cannot read it) both mean
    // "no list of required contexts".
    fn required(&self, repo: &str, base: &str) -> Result<Option<Vec<String>>, BackendError> {
        match (self.0)(&format!(
            "repos/{repo}/branches/{base}/protection/required_status_checks"
        )) {
            Ok(r) => parse_required(&r.body).map(Some),
            Err(BackendError::Http {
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
    ) -> Result<Vec<(String, String)>, BackendError> {
        read_workflows_with(self.0, repo, at, strict)
    }

    fn branch(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        let branch = crate::rules::text::url_encode(branch, true);
        Ok((self.0)(&format!("repos/{repo}/branches/{branch}"))?.body)
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<RulesRead, BackendError> {
        let branch = crate::rules::text::url_encode(branch, true);
        match (self.0)(&format!(
            "repos/{repo}/rules/branches/{branch}?per_page=100"
        )) {
            Ok(r) => Ok(RulesRead::Body(r.body)),
            Err(BackendError::Http {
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

    fn counted<'a>(&'a self, on_request: &'a dyn Fn()) -> Box<dyn Checks + 'a> {
        Box::new(Metered(Box::new(move |p| {
            on_request();
            (self.0)(p)
        })))
    }
}

impl Checks for Client {
    fn runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<Run>>>, BackendError> {
        OverGet(&|p| self.get(p)).runs(repo, sha, declared)
    }

    fn check_runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<CheckRun>>>, BackendError> {
        OverGet(&|p| self.get(p)).check_runs(repo, sha, declared)
    }

    fn combined_status(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<CombinedStatus>, BackendError> {
        OverGet(&|p| self.get(p)).combined_status(repo, sha, declared)
    }

    fn statuses(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<StatusItem>>>, BackendError> {
        OverGet(&|p| self.get(p)).statuses(repo, sha, declared)
    }

    fn run(&self, repo: &str, id: u64) -> Result<Option<Run>, BackendError> {
        OverGet(&|p| self.get(p)).run(repo, id)
    }

    fn required(&self, repo: &str, base: &str) -> Result<Option<Vec<String>>, BackendError> {
        OverGet(&|p| self.get(p)).required(repo, base)
    }

    fn definitions(
        &self,
        repo: &str,
        at: Option<&str>,
        strict: bool,
    ) -> Result<Vec<(String, String)>, BackendError> {
        OverGet(&|p| self.get(p)).definitions(repo, at, strict)
    }

    fn branch(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        OverGet(&|p| self.get(p)).branch(repo, branch)
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<RulesRead, BackendError> {
        OverGet(&|p| self.get(p)).branch_rules(repo, branch)
    }

    fn default_branch(&self, repo: &str) -> Option<String> {
        OverGet(&|p| self.get(p)).default_branch(repo)
    }

    fn counted<'a>(&'a self, on_request: &'a dyn Fn()) -> Box<dyn Checks + 'a> {
        Box::new(Metered(Box::new(move |p| {
            on_request();
            self.get(p)
        })))
    }
}

/// [`Checks`] over a GET function that it owns: the reads of [`Checks::counted`].
struct Metered<'a>(Box<Get<'a>>);

/// A GET function: the path, and the answer.
type Get<'a> = dyn Fn(&str) -> Result<Rest, BackendError> + 'a;

impl Checks for Metered<'_> {
    fn runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<Run>>>, BackendError> {
        OverGet(&*self.0).runs(repo, sha, declared)
    }

    fn check_runs(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<CheckRun>>>, BackendError> {
        OverGet(&*self.0).check_runs(repo, sha, declared)
    }

    fn combined_status(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<CombinedStatus>, BackendError> {
        OverGet(&*self.0).combined_status(repo, sha, declared)
    }

    fn statuses(
        &self,
        repo: &str,
        sha: &str,
        declared: bool,
    ) -> Result<SourceRead<Shaped<Vec<StatusItem>>>, BackendError> {
        OverGet(&*self.0).statuses(repo, sha, declared)
    }

    fn run(&self, repo: &str, id: u64) -> Result<Option<Run>, BackendError> {
        OverGet(&*self.0).run(repo, id)
    }

    fn required(&self, repo: &str, base: &str) -> Result<Option<Vec<String>>, BackendError> {
        OverGet(&*self.0).required(repo, base)
    }

    fn definitions(
        &self,
        repo: &str,
        at: Option<&str>,
        strict: bool,
    ) -> Result<Vec<(String, String)>, BackendError> {
        OverGet(&*self.0).definitions(repo, at, strict)
    }

    fn branch(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        OverGet(&*self.0).branch(repo, branch)
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<RulesRead, BackendError> {
        OverGet(&*self.0).branch_rules(repo, branch)
    }

    fn default_branch(&self, repo: &str) -> Option<String> {
        OverGet(&*self.0).default_branch(repo)
    }

    fn counted<'a>(&'a self, on_request: &'a dyn Fn()) -> Box<dyn Checks + 'a> {
        Box::new(Metered(Box::new(move |p| {
            on_request();
            (self.0)(p)
        })))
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
        let get = |p: &str| -> Result<Rest, BackendError> {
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
    fn a_workflow_file_name_cannot_cut_the_request_or_name_another_ref() {
        let log: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let get = |p: &str| -> Result<Rest, BackendError> {
            log.borrow_mut().push(p.to_string());
            let body = if p.contains("/workflows?") {
                json!([{"name": "ci.yml#.yml", "path": ".github/workflows/ci.yml#.yml"}])
            } else {
                json!({"content": ""})
            };
            Ok(Rest {
                etag: None,
                link_next: None,
                body,
            })
        };
        let _ = OverGet(&get).definitions("o/r", Some("abc"), false);
        assert_eq!(
            log.into_inner(),
            vec![
                "repos/o/r/contents/.github/workflows?ref=abc",
                "repos/o/r/contents/.github/workflows/ci.yml%23.yml?ref=abc",
            ]
        );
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

    /// `definitions` over a listing of one workflow file `x.yml` whose read answers `file`.
    fn read_one(file: Value, strict: bool) -> Result<Vec<(String, String)>, BackendError> {
        let get = |p: &str| -> Result<Rest, BackendError> {
            let body = if p == "repos/o/r/contents/.github/workflows?ref=abc" {
                json!([{"name": "x.yml", "path": ".github/workflows/x.yml", "type": "file"}])
            } else {
                assert_eq!(p, "repos/o/r/contents/.github/workflows/x.yml?ref=abc");
                file.clone()
            };
            Ok(Rest {
                etag: None,
                link_next: None,
                body,
            })
        };
        OverGet(&get).definitions("o/r", Some("abc"), strict)
    }

    #[test]
    fn a_workflow_file_without_text_is_an_error_with_its_reason_in_both_modes() {
        let none = "workflow x.yml has no content (a directory, a submodule, a symlink that is not to a file, or a file over the 1 MB limit of the contents API)";
        let cases = [
            // a directory named x.yml: the answer is its listing
            (json!([{"name": "a.yml"}]), none),
            // a file over 1 MB: GitHub sends no content
            (
                json!({"encoding": "none", "content": "", "size": 2_000_000}),
                none,
            ),
            // a submodule: no content at all
            (json!({"type": "submodule", "sha": "abc"}), none),
            // a symlink that is not to a file: its target, no content
            (json!({"type": "symlink", "target": "../x"}), none),
            // a null content, and base64 without content
            (json!({"encoding": "base64", "content": null}), none),
            (json!({"encoding": "base64"}), none),
            // not base64
            (
                json!({"encoding": "base64", "content": "***"}),
                "workflow x.yml is not base64: ",
            ),
            // not UTF-8: the bytes ff fe
            (
                json!({"encoding": "base64", "content": "//4="}),
                "workflow x.yml is not UTF-8: ",
            ),
        ];
        for (file, want) in cases {
            for strict in [true, false] {
                let e = read_one(file.clone(), strict).unwrap_err().to_string();
                let want = format!("unexpected GitHub answer: {want}");
                assert!(e.starts_with(&want), "{file} strict={strict}: {e}");
            }
        }
        // control: a text file, and an empty one, are read in both modes
        for strict in [true, false] {
            assert_eq!(
                read_one(
                    json!({"encoding": "base64", "content": "b246IHB1c2gK\n"}),
                    strict
                )
                .unwrap(),
                vec![("x.yml".to_string(), "on: push\n".to_string())]
            );
            assert_eq!(
                read_one(json!({"encoding": "base64", "content": ""}), strict).unwrap(),
                vec![("x.yml".to_string(), String::new())]
            );
        }
    }

    #[test]
    fn a_missing_workflow_directory_is_no_workflow_and_an_entry_without_a_path_is_skipped() {
        let log: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let get = |p: &str| -> Result<Rest, BackendError> {
            log.borrow_mut().push(p.to_string());
            if p == "repos/m/r/contents/.github/workflows" {
                return Err(BackendError::Http {
                    status: 404,
                    message: "Not Found".into(),
                    accepted_permissions: None,
                });
            }
            Ok(Rest {
                etag: None,
                link_next: None,
                body: json!([{"name": "x.yml"}]),
            })
        };
        for strict in [true, false] {
            assert_eq!(
                OverGet(&get).definitions("m/r", None, strict).unwrap(),
                vec![]
            );
        }
        // not strict: the entry without a path is left out, with no read of the repo root
        log.borrow_mut().clear();
        assert_eq!(
            OverGet(&get).definitions("o/r", None, false).unwrap(),
            vec![]
        );
        assert_eq!(*log.borrow(), vec!["repos/o/r/contents/.github/workflows"]);
        // strict: it is an error
        let e = OverGet(&get).definitions("o/r", None, true).unwrap_err();
        assert!(e.to_string().ends_with("workflow x.yml has no path"), "{e}");
    }
}
