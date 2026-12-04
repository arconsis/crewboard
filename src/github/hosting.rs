//! The repo and its pull requests on GitHub: [`Hosting`] for the client. The reads of a pull
//! request and of a repo file go over the typed REST calls of [`super::api`]. The merge call,
//! the delete of a branch and the other reads of a repo are here, and so is the request body of
//! the rule of the default branch that `init` creates (`ruleset_body`): a security control.

use super::api::{contents, pulls};
use super::paging::paged_once;
use super::{BackendError, Client};
use crate::backend::hosting::{
    BranchDelete, BranchMatch, CommitInfo, Hosting, Listed, OpenPullPages, Order, Pull, PullFile,
    PullSummary, RepoFile,
};
use crate::rules::text::url_encode;
use serde_json::{Value, json};

/// The merge call: path and body. `sha` is the verified head: GitHub refuses (409) if the
/// head moved.
fn merge_request(repo: &str, pr: u64, sha: &str, method: &str) -> (String, Value) {
    (
        format!("repos/{repo}/pulls/{pr}/merge"),
        json!({"sha": sha, "merge_method": method}),
    )
}

/// The path of the ref of `branch` in `repo`, with the name percent-encoded per segment. `None`
/// for a name with an empty segment or a dot segment (`.` or `..`): the URL parser folds a dot
/// segment, so such a name could make a request reach another ref. Git permits no such branch
/// name, so a real branch is never refused. A `%` in a name is encoded as `%25`, so a segment
/// such as `%2e%2e` is sent as text and folds nothing.
fn branch_ref_path(repo: &str, branch: &str) -> Option<String> {
    if branch
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    Some(format!(
        "repos/{repo}/git/refs/heads/{}",
        crate::rules::text::url_encode(branch, true)
    ))
}

/// The request body of `POST repos/{repo}/rulesets` for the rule `name`.
fn ruleset_body(name: &str) -> Value {
    json!({
        "name": name,
        "target": "branch",
        "enforcement": "active",
        "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
        // actor 5 is the repository role Admin; `pull_request`: the bypass works on a pull
        // request only, never for a direct push
        "bypass_actors": [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "pull_request"}],
        "rules": [
            {"type": "deletion"},
            {"type": "non_fast_forward"},
            {"type": "pull_request", "parameters": {
                "required_approving_review_count": 0,
                "dismiss_stale_reviews_on_push": false,
                "require_code_owner_review": false,
                "require_last_push_approval": false,
                "required_review_thread_resolution": false
            }}
        ]
    })
}

/// The first branch of a `matching-refs` answer.
fn first_branch(refs: &Value) -> BranchMatch {
    let Some(list) = refs.as_array() else {
        return BranchMatch::NoList;
    };
    let Some(first) = list.first() else {
        return BranchMatch::Empty;
    };
    BranchMatch::First(
        first
            .get("ref")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix("refs/heads/"))
            .map(str::to_string),
    )
}

/// [`OpenPullPages`] of one repo over the client.
struct PagesOf<'a> {
    client: &'a Client,
    repo: String,
    pages: pulls::OpenPrPages,
}

impl OpenPullPages for PagesOf<'_> {
    fn pages(&self) -> usize {
        self.pages.pages()
    }

    fn find(
        &mut self,
        hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, BackendError> {
        self.pages.find(self.client, &self.repo, hit)
    }
}

/// The path of a trust file as it goes into the request: refused unless it is a plain file path
/// (`base::trust_path`), then each segment percent-encoded. A plain name such as `AUTHORITY.md`
/// or `docs/AUTHORITY.md` is unchanged.
fn trust_file_path(path: &str) -> Result<String, BackendError> {
    if let Some(why) = crate::base::trust_path::trust_path_problem(path) {
        return Err(BackendError::Shape(format!(
            "the trust file path {path:?} {why}; no request was sent"
        )));
    }
    Ok(url_encode(path, true))
}

impl Hosting for Client {
    fn pull(&self, repo: &str, number: u64) -> Result<Pull, BackendError> {
        pulls::get(self, repo, number)
    }

    fn open_pulls(&self, repo: &str, order: Order) -> Result<Vec<PullSummary>, BackendError> {
        pulls::list_open(self, repo, order)
    }

    fn find_open_pull(
        &self,
        repo: &str,
        order: Order,
        hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, BackendError> {
        pulls::find_open(self, repo, order, hit)
    }

    fn open_pull_pages<'a>(
        &'a self,
        repo: &str,
        order: Order,
    ) -> Result<Box<dyn OpenPullPages + 'a>, BackendError> {
        Ok(Box::new(PagesOf {
            client: self,
            repo: repo.to_string(),
            pages: pulls::OpenPrPages::first(self, repo, order)?,
        }))
    }

    fn pull_files(
        &self,
        repo: &str,
        number: u64,
        max_pages: usize,
    ) -> Result<Listed<PullFile>, BackendError> {
        pulls::files(self, repo, number, max_pages)
    }

    fn merge_pull(
        &self,
        repo: &str,
        number: u64,
        sha: &str,
        method: &str,
    ) -> Result<Option<String>, BackendError> {
        let (path, body) = merge_request(repo, number, sha, method);
        let merged = self.send("PUT", &path, Some(&body))?.body;
        Ok(merged
            .get("sha")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    fn delete_branch(&self, repo: &str, branch: &str) -> Result<BranchDelete, BackendError> {
        let Some(path) = branch_ref_path(repo, branch) else {
            return Ok(BranchDelete::NotSent(
                "its name has an empty segment or a dot segment, so no request was sent"
                    .to_string(),
            ));
        };
        self.send("DELETE", &path, None)
            .map(|_| BranchDelete::Deleted)
    }

    fn commits_behind(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Option<u64>, BackendError> {
        // `per_page=1` keeps the answer small: only `behind_by` is read.
        let r = self.get(&format!(
            "repos/{repo}/compare/{}...{}?per_page=1",
            url_encode(base, true),
            url_encode(head, true)
        ))?;
        Ok(r.body.get("behind_by").and_then(Value::as_u64))
    }

    fn first_branch_starting(&self, repo: &str, start: &str) -> Result<BranchMatch, BackendError> {
        let r = self.get(&format!("repos/{repo}/git/matching-refs/heads/{start}"))?;
        Ok(first_branch(&r.body))
    }

    fn default_branch_of(&self, repo: &str) -> Result<Option<String>, BackendError> {
        Ok(self
            .get(&format!("repos/{repo}"))?
            .body
            .get("default_branch")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    fn compare_files(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Vec<PullFile>, BackendError> {
        // The branch is named as `heads/<base>`: a short name could mean a tag of the same
        // name. GitHub gives the files of the whole comparison with the first page and has no
        // further page of files.
        let path = format!(
            "repos/{repo}/compare/heads/{}...{}?per_page=1&page=1",
            url_encode(base, true),
            url_encode(head, true)
        );
        let r = self.get(&path)?;
        let files = r
            .body
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                BackendError::Shape(format!(
                    "the comparison {base}...{head} of {repo} has no file list"
                ))
            })?;
        let mut list = Vec::with_capacity(files.len());
        for f in files {
            let s = |k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);
            // a file without a name is a shape that proves nothing: no silent skip
            let filename = s("filename").ok_or_else(|| {
                BackendError::Shape(format!(
                    "a file of the comparison {base}...{head} of {repo} has no name"
                ))
            })?;
            list.push(PullFile {
                filename,
                previous_filename: s("previous_filename"),
            });
        }
        Ok(list)
    }

    fn repo_file(
        &self,
        repo: &str,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<RepoFile, BackendError> {
        contents::file(self, repo, path, git_ref)
    }

    fn default_branch_file(&self, repo: &str, path: &str) -> Result<RepoFile, BackendError> {
        contents::file(self, repo, &trust_file_path(path)?, None)
    }

    fn branch_info(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        Ok(self
            .get(&format!(
                "repos/{repo}/branches/{}",
                url_encode(branch, true)
            ))?
            .body)
    }

    fn branch_rule_list(&self, repo: &str, branch: &str) -> Result<Value, BackendError> {
        Ok(self
            .get(&format!(
                "repos/{repo}/rules/branches/{}",
                url_encode(branch, true)
            ))?
            .body)
    }

    fn dir_names(&self, repo: &str, dir: &str, git_ref: &str) -> Result<Vec<String>, BackendError> {
        contents::dir_names(self, repo, dir, git_ref)
    }

    fn branch_protected(&self, repo: &str, branch: &str) -> Option<bool> {
        self.get(&format!(
            "repos/{repo}/branches/{}",
            url_encode(branch, true)
        ))
        .ok()
        .and_then(|r| r.body.get("protected").and_then(Value::as_bool))
    }

    fn branch_has_rules(&self, repo: &str, branch: &str) -> Option<bool> {
        self.get(&format!(
            "repos/{repo}/rules/branches/{}",
            url_encode(branch, true)
        ))
        .ok()
        .and_then(|r| r.body.as_array().map(|a| !a.is_empty()))
    }

    fn rule_state(&self, repo: &str, name: &str) -> Option<String> {
        let r = self.get(&format!("repos/{repo}/rulesets")).ok()?;
        let rule = r
            .body
            .as_array()?
            .iter()
            .find(|x| x.get("name").and_then(Value::as_str) == Some(name))?;
        Some(
            rule.get("enforcement")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
        )
    }

    fn require_pull_request_on_default_branch(
        &self,
        repo: &str,
        name: &str,
    ) -> Result<(), BackendError> {
        self.post(&format!("repos/{repo}/rulesets"), &ruleset_body(name))?;
        Ok(())
    }

    fn commits_since(
        &self,
        repo: &str,
        since: &str,
        max_pages: usize,
    ) -> Result<Listed<CommitInfo>, BackendError> {
        let path = format!("repos/{repo}/commits?since={since}&per_page=100");
        let list = paged_once(self, &path, max_pages)?;
        if list.truncated {
            return Ok(Listed {
                items: Vec::new(),
                truncated: true,
            });
        }
        let mut items = Vec::new();
        for c in list.items("commits")? {
            let text = |at: &str| {
                c.pointer(at)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| BackendError::Shape(format!("a commit of {repo} has no `{at}`")))
            };
            items.push(CommitInfo {
                sha: text("/sha")?,
                date: text("/commit/committer/date")?,
                message: text("/commit/message")?,
            });
        }
        Ok(Listed {
            items,
            truncated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_trust_file_path_is_encoded_and_a_path_that_could_name_a_ref_is_refused() {
        assert_eq!(trust_file_path("AUTHORITY.md").unwrap(), "AUTHORITY.md");
        assert_eq!(
            trust_file_path(".crewboard.toml").unwrap(),
            ".crewboard.toml"
        );
        assert_eq!(
            trust_file_path("docs/AUTHORITY.md").unwrap(),
            "docs/AUTHORITY.md"
        );
        // each segment is encoded: a `%` stays text, a space is no raw byte in the request
        assert_eq!(
            trust_file_path("my docs/%2e%2e.md").unwrap(),
            "my%20docs/%252e%252e.md"
        );
        for bad in [
            "AUTHORITY.md?ref=x",
            "A#b",
            "../A.md",
            "/A.md",
            "a\\b",
            "A\n",
            "",
        ] {
            assert!(
                matches!(trust_file_path(bad), Err(BackendError::Shape(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn the_merge_call_carries_the_verified_sha() {
        let (path, body) = merge_request("a/b", 7, SHA, "squash");
        assert_eq!(path, "repos/a/b/pulls/7/merge");
        assert_eq!(body["sha"], SHA);
        assert_eq!(body["merge_method"], "squash");
        // the body has these two fields and no other
        assert_eq!(body.as_object().map(|o| o.len()), Some(2));
    }

    #[test]
    fn a_good_branch_name_is_encoded_per_segment_in_the_delete_path() {
        let path = branch_ref_path("a/b", "crew/hermes@b/12-v1.2_x").unwrap();
        assert_eq!(path, "repos/a/b/git/refs/heads/crew/hermes%40b/12-v1.2_x");
        let url = reqwest::Url::parse(&format!("https://api.github.com/{path}")).unwrap();
        assert_eq!(
            url.path(),
            "/repos/a/b/git/refs/heads/crew/hermes%40b/12-v1.2_x"
        );
    }

    #[test]
    fn a_hostile_branch_name_cannot_make_the_delete_path_leave_refs_heads() {
        // a dot segment or an empty segment: no path, so no request
        for bad in [
            "crew/a@h/1-x/../../main",
            "crew/a@h/1-x/./main",
            "crew/a@h//main",
            "crew/a@h/1-x/",
            "/crew/a@h/1-x",
            "../main",
            "..",
            ".",
            "",
        ] {
            assert_eq!(branch_ref_path("a/b", bad), None, "{bad:?}");
        }
        // Every other name is sent, and what the HTTP client requests is the path that was
        // built: reqwest parses the path with the `url` crate, which folds a dot segment, also
        // one written as %2e. The path holds `%` as `%25`, so a `%2e` of the name is text.
        // `;`, `?`, `#` and a backslash are encoded, so they start no parameter, query,
        // fragment or segment.
        for odd in [
            "crew/a@h/1-x/%2e%2e/main",
            "crew/a@h/1-x/%2E%2E/%2e%2e/%2e%2e/main",
            "crew/a@h/1-x/.%2e/main",
            "crew/a@h/1-x/%252e%252e/main",
            "crew/a@h/1-x/.../main",
            "crew/a@h/1-x\\..\\main",
            "crew/a@h/1-x/\u{ff0e}\u{ff0e}/main",
            "crew/a@h/1-x\t..\n/main",
            "crew/a@h/1-x;id",
            "crew/a@h/1-x?y#z",
            "crew/a@h/1-x%2fmain",
        ] {
            let path = branch_ref_path("a/b", odd).unwrap();
            let url = reqwest::Url::parse(&format!("https://api.github.com/{path}")).unwrap();
            assert!(
                url.path()
                    .starts_with("/repos/a/b/git/refs/heads/crew/a%40h/1-x")
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "{odd:?}: requests {url}"
            );
            // nothing was folded
            assert_eq!(url.path(), format!("/{path}"), "{odd:?}");
        }
    }

    #[test]
    fn the_first_branch_comes_from_the_refs_answer() {
        assert_eq!(
            first_branch(&json!([{"ref": "refs/heads/crew/old@h/5-x"}, {"ref": "refs/heads/z"}])),
            BranchMatch::First(Some("crew/old@h/5-x".into()))
        );
        assert_eq!(first_branch(&json!([])), BranchMatch::Empty);
        // an entry that names no branch still says that there is one
        for odd in [
            json!([{}]),
            json!([{"ref": 7}]),
            json!([{"ref": "refs/tags/v1"}]),
        ] {
            assert_eq!(first_branch(&odd), BranchMatch::First(None), "{odd}");
        }
        for no_list in [json!({}), json!(null), json!("x")] {
            assert_eq!(first_branch(&no_list), BranchMatch::NoList, "{no_list}");
        }
    }

    /// Every key and value of the rule: a change of one of them must be made here too, on
    /// purpose. The rule is a security control (who can change the default branch, and how).
    #[test]
    fn the_whole_body_of_the_rule_is_fixed() {
        let want: Value = serde_json::from_str(
            r#"{
              "name": "n",
              "target": "branch",
              "enforcement": "active",
              "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
              "bypass_actors": [
                {"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "pull_request"}
              ],
              "rules": [
                {"type": "deletion"},
                {"type": "non_fast_forward"},
                {"type": "pull_request", "parameters": {
                  "required_approving_review_count": 0,
                  "dismiss_stale_reviews_on_push": false,
                  "require_code_owner_review": false,
                  "require_last_push_approval": false,
                  "required_review_thread_resolution": false
                }}
              ]
            }"#,
        )
        .unwrap();
        assert_eq!(ruleset_body("n"), want);
    }

    #[test]
    fn the_body_asks_for_a_pull_request_and_no_approval_and_no_status_check() {
        let b = ruleset_body("crewboard: default branch");
        assert_eq!(b["name"], "crewboard: default branch");
        assert_eq!(
            b["conditions"]["ref_name"]["include"],
            json!(["~DEFAULT_BRANCH"])
        );
        let types: Vec<&str> = b["rules"]
            .as_array()
            .map(|a| a.iter().filter_map(|r| r["type"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(types, ["deletion", "non_fast_forward", "pull_request"]);
        assert_eq!(
            b["rules"][2]["parameters"]["required_approving_review_count"],
            0
        );
        assert_eq!(b["bypass_actors"][0]["bypass_mode"], "pull_request");
    }
}
