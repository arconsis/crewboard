//! Pull requests: one PR, the open list and the files of one PR.

use super::{Listed, repo_path};
pub use crate::backend::hosting::{Order, Pull, PullFile, PullSummary};
use crate::github::paging::{MAX_PAGES, paged};
use crate::github::{BackendError, Client, Rest};
use serde_json::Value;

impl Pull {
    fn from_json(v: &Value) -> Pull {
        let s = |ptr: &str| v.pointer(ptr).and_then(Value::as_str).map(str::to_string);
        Pull {
            state: s("/state"),
            title: s("/title"),
            body: s("/body"),
            head_ref: s("/head/ref"),
            head_sha: s("/head/sha"),
            head_repo: s("/head/repo/full_name"),
            base_ref: s("/base/ref"),
            base_default: s("/base/repo/default_branch"),
            mergeable_state: s("/mergeable_state"),
            merged: v.get("merged").and_then(Value::as_bool).unwrap_or(false)
                || v.get("merged_at").is_some_and(|m| !m.is_null()),
            merged_by: s("/merged_by/login"),
            merged_by_id: v.pointer("/merged_by/id").and_then(Value::as_u64),
            merged_at: s("/merged_at"),
            merge_commit_sha: s("/merge_commit_sha"),
        }
    }
}

/// One PR of `repo`. A PR that is not there is the HTTP 404 of the client: wrap the call in
/// [`crate::github::optional`] for `None`.
pub fn get(client: &Client, repo: &str, number: u64) -> Result<Pull, BackendError> {
    let r = client.get(&format!("{}/pulls/{number}", repo_path(repo)?))?;
    Ok(Pull::from_json(&r.body))
}

impl PullSummary {
    /// `None` for an entry without a number, head branch, head SHA or base branch.
    fn from_json(p: &Value) -> Option<PullSummary> {
        let s = |ptr: &str| p.pointer(ptr).and_then(Value::as_str).map(str::to_string);
        Some(PullSummary {
            number: p.get("number")?.as_u64()?,
            head_ref: s("/head/ref")?,
            head_sha: s("/head/sha")?,
            base_ref: s("/base/ref")?,
        })
    }
}

fn open_path(repo: &str, order: Order) -> Result<String, BackendError> {
    let sort = match order {
        Order::Created => "",
        Order::Updated => "&sort=updated&direction=desc",
    };
    Ok(format!(
        "{}/pulls?state=open&per_page=100{sort}",
        repo_path(repo)?
    ))
}

/// Every open PR of `repo`, all pages. A list cut at `MAX_PAGES` is an error. An entry without
/// the fields of [`PullSummary`] is left out.
pub fn list_open(
    client: &Client,
    repo: &str,
    order: Order,
) -> Result<Vec<PullSummary>, BackendError> {
    let what = format!("open PRs of {repo}");
    let pages = paged(client, &open_path(repo, order)?, MAX_PAGES)?.complete(&what)?;
    Ok(pages
        .items(&what)?
        .into_iter()
        .filter_map(PullSummary::from_json)
        .collect())
}

/// The open PR list of one repo, read a page at a time and kept. A search reads the next page
/// only when the pages read so far hold no hit, so a search for the PR of a ticket costs one
/// read while that PR is on the first page, however many PRs the repo has.
#[derive(Debug, Clone)]
pub struct OpenPrPages {
    prs: Vec<PullSummary>,
    next: Option<String>,
    pages: usize,
}

impl OpenPrPages {
    /// The first page of the open PRs of `repo`.
    pub fn first(client: &Client, repo: &str, order: Order) -> Result<OpenPrPages, BackendError> {
        let mut p = OpenPrPages {
            prs: Vec::new(),
            next: None,
            pages: 0,
        };
        p.add(client.get(&open_path(repo, order)?)?, repo)?;
        Ok(p)
    }

    /// The pages read so far.
    pub fn pages(&self) -> usize {
        self.pages
    }

    fn add(&mut self, page: Rest, repo: &str) -> Result<(), BackendError> {
        let list = page
            .body
            .as_array()
            .ok_or_else(|| BackendError::Shape(format!("open PRs of {repo} is not an array")))?;
        self.prs
            .extend(list.iter().filter_map(PullSummary::from_json));
        self.next = page.link_next;
        self.pages += 1;
        Ok(())
    }

    /// The first PR that `hit` accepts, in list order. Reads the next pages until one holds a
    /// hit or the list ends. A list cut at `MAX_PAGES` without a hit is an error.
    pub fn find(
        &mut self,
        client: &Client,
        repo: &str,
        hit: impl Fn(&PullSummary) -> bool,
    ) -> Result<Option<PullSummary>, BackendError> {
        let mut from = 0;
        loop {
            if let Some(p) = self.prs[from..].iter().find(|p| hit(p)) {
                return Ok(Some(p.clone()));
            }
            from = self.prs.len();
            let Some(url) = self.next.clone() else {
                return Ok(None);
            };
            if self.pages >= MAX_PAGES {
                return Err(BackendError::PageLimit(format!(
                    "open PRs of {repo} have more than {} pages",
                    self.pages
                )));
            }
            self.add(client.get(&url)?, repo)?;
        }
    }
}

/// The first open PR of `repo` that `hit` accepts, read a page at a time ([`OpenPrPages`]).
pub fn find_open(
    client: &Client,
    repo: &str,
    order: Order,
    hit: impl Fn(&PullSummary) -> bool,
) -> Result<Option<PullSummary>, BackendError> {
    OpenPrPages::first(client, repo, order)?.find(client, repo, hit)
}

/// The files of PR `number`, at most `max_pages` pages of 100. `truncated`: more files were
/// left after the last page read.
pub fn files(
    client: &Client,
    repo: &str,
    number: u64,
    max_pages: usize,
) -> Result<Listed<PullFile>, BackendError> {
    let path = format!("{}/pulls/{number}/files?per_page=100", repo_path(repo)?);
    let pages = paged(client, &path, max_pages)?;
    let items = pages
        .items(&format!("the file list of {repo}#{number}"))?
        .into_iter()
        .filter_map(|f| {
            let s = |k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);
            Some(PullFile {
                filename: s("filename")?,
                previous_filename: s("previous_filename"),
            })
        })
        .collect();
    Ok(Listed {
        items,
        truncated: pages.truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pr_entry_needs_number_head_and_base() {
        let p = json!({"number": 7, "head": {"ref": "crew/a/5-x", "sha": "abc"},
                       "base": {"ref": "main"}});
        assert_eq!(
            PullSummary::from_json(&p),
            Some(PullSummary {
                number: 7,
                head_ref: "crew/a/5-x".into(),
                head_sha: "abc".into(),
                base_ref: "main".into(),
            })
        );
        for broken in [
            json!({"head": {"ref": "b", "sha": "s"}, "base": {"ref": "main"}}),
            json!({"number": 7, "head": {"sha": "s"}, "base": {"ref": "main"}}),
            json!({"number": 7, "head": {"ref": "b", "sha": "s"}}),
        ] {
            assert_eq!(PullSummary::from_json(&broken), None, "{broken}");
        }
    }
}
