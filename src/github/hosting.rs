//! Pull requests on GitHub: [`Hosting`] for the client. The reads go over the typed REST calls
//! of [`super::api::pulls`]; the merge call and the delete of a branch are here.

use super::api::pulls;
use super::{Client, GhError};
use crate::backend::hosting::{BranchDelete, Hosting, Listed, Order, Pull, PullFile, PullSummary};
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

impl Hosting for Client {
    fn pull(&self, repo: &str, number: u64) -> Result<Pull, GhError> {
        pulls::get(self, repo, number)
    }

    fn open_pulls(&self, repo: &str, order: Order) -> Result<Vec<PullSummary>, GhError> {
        pulls::list_open(self, repo, order)
    }

    fn find_open_pull(
        &self,
        repo: &str,
        order: Order,
        hit: &dyn Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, GhError> {
        pulls::find_open(self, repo, order, hit)
    }

    fn pull_files(
        &self,
        repo: &str,
        number: u64,
        max_pages: usize,
    ) -> Result<Listed<PullFile>, GhError> {
        pulls::files(self, repo, number, max_pages)
    }

    fn merge_pull(
        &self,
        repo: &str,
        number: u64,
        sha: &str,
        method: &str,
    ) -> Result<Option<String>, GhError> {
        let (path, body) = merge_request(repo, number, sha, method);
        let merged = self.send("PUT", &path, Some(&body))?.body;
        Ok(merged
            .get("sha")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    fn delete_branch(&self, repo: &str, branch: &str) -> Result<BranchDelete, GhError> {
        let Some(path) = branch_ref_path(repo, branch) else {
            return Ok(BranchDelete::NotSent(
                "its name has an empty segment or a dot segment, so no request was sent"
                    .to_string(),
            ));
        };
        self.send("DELETE", &path, None)
            .map(|_| BranchDelete::Deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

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
}
