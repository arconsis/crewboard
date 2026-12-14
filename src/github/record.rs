//! Issues on GitHub: [`Record`] for the client. The lists go over the typed REST calls of
//! [`super::api::issues`]. The read, the creation and the two writes of one issue and the calls
//! for a label are here.

use super::api::issues;
use super::{BackendError, Client, is_already_exists, optional};
use crate::backend::record::{
    CloseReason, CommentData, CommentsRead, EditHistory, IssueInfo, IssueState, IssueSummary,
    PostedComment, Record, ReferringPulls,
};
use serde_json::{Value, json};

/// The issue of one answer of the server.
pub(crate) fn parse_issue(v: &Value) -> Result<IssueInfo, BackendError> {
    let shape = |m: &str| BackendError::Shape(format!("issue: {m}"));
    Ok(IssueInfo {
        node_id: v
            .get("node_id")
            .and_then(Value::as_str)
            .ok_or_else(|| shape("`node_id` missing"))?
            .to_string(),
        number: v
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| shape("`number` missing"))?,
        title: v
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        body: v
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        open: v.get("state").and_then(Value::as_str) == Some("open"),
        labels: v
            .get("labels")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        is_pr: v.get("pull_request").is_some(),
    })
}

/// Percent-encode a label name for a URL path.
fn encode_path(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                o.push(b as char)
            }
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

/// The body of the write that closes an issue.
fn close_body(reason: CloseReason) -> Value {
    let state_reason = match reason {
        CloseReason::Completed => "completed",
        CloseReason::NotPlanned => "not_planned",
    };
    json!({"state": "closed", "state_reason": state_reason})
}

/// The PRs that the cross-references of an issue timeline name, in order, without repeats.
/// A cross-reference from an issue (not a PR) is skipped.
fn timeline_prs(timeline: &[Value]) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = Vec::new();
    for e in timeline {
        if e.get("event").and_then(Value::as_str) != Some("cross-referenced") {
            continue;
        }
        let Some(issue) = e.pointer("/source/issue") else {
            continue;
        };
        if issue.get("pull_request").is_none() {
            continue;
        }
        let repo = issue
            .pointer("/repository/full_name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                // `repository_url` is `https://api.github.com/repos/<owner>/<repo>`
                let u = issue.get("repository_url")?.as_str()?;
                let (_, rest) = u.split_once("/repos/")?;
                Some(rest.trim_end_matches('/').to_string())
            });
        let (Some(repo), Some(n)) = (repo, issue.get("number").and_then(Value::as_u64)) else {
            continue;
        };
        if !out
            .iter()
            .any(|(r, m)| crate::base::same_repo(r, &repo) && *m == n)
        {
            out.push((repo, n));
        }
    }
    out
}

impl Record for Client {
    fn issue(&self, repo: &str, number: u64) -> Result<IssueInfo, BackendError> {
        let r = self.get(&format!("repos/{repo}/issues/{number}"))?;
        parse_issue(&r.body)
    }

    fn create_issue(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        labels: &[&str],
    ) -> Result<IssueInfo, BackendError> {
        let r = self.post(
            &format!("repos/{repo}/issues"),
            &json!({"title": title, "body": body, "labels": labels}),
        )?;
        parse_issue(&r.body)
    }

    fn set_issue_body(&self, repo: &str, number: u64, body: &str) -> Result<(), BackendError> {
        self.send(
            "PATCH",
            &format!("repos/{repo}/issues/{number}"),
            Some(&json!({"body": body})),
        )?;
        Ok(())
    }

    fn reopen_issue(&self, repo: &str, number: u64) -> Result<(), BackendError> {
        self.send(
            "PATCH",
            &format!("repos/{repo}/issues/{number}"),
            Some(&json!({"state": "open"})),
        )?;
        Ok(())
    }

    fn close_issue(
        &self,
        repo: &str,
        number: u64,
        reason: CloseReason,
    ) -> Result<(), BackendError> {
        self.send(
            "PATCH",
            &format!("repos/{repo}/issues/{number}"),
            Some(&close_body(reason)),
        )?;
        Ok(())
    }

    fn pulls_referring(&self, repo: &str, number: u64) -> Result<ReferringPulls, BackendError> {
        let tl = issues::timeline(self, repo, number)?;
        Ok(ReferringPulls {
            pulls: timeline_prs(&tl.items),
            truncated: tl.truncated,
        })
    }

    fn issues_labelled(
        &self,
        repo: &str,
        label: &str,
        state: IssueState,
    ) -> Result<Vec<IssueSummary>, BackendError> {
        issues::list_labelled(self, repo, label, state)
    }

    fn newest_closed_issues(
        &self,
        repo: &str,
        label: &str,
        n: usize,
    ) -> Result<Vec<IssueSummary>, BackendError> {
        issues::newest_closed(self, repo, label, n)
    }

    fn label_exists(&self, repo: &str, name: &str) -> bool {
        self.get(&format!("repos/{repo}/labels/{}", encode_path(name)))
            .is_ok()
    }

    fn create_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), BackendError> {
        match self.post(
            &format!("repos/{repo}/labels"),
            &json!({"name": name, "color": color, "description": description}),
        ) {
            Ok(_) => Ok(()),
            Err(e) if is_already_exists(&e) => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn add_label(&self, repo: &str, number: u64, name: &str) -> Result<(), BackendError> {
        self.post(
            &format!("repos/{repo}/issues/{number}/labels"),
            &json!({"labels": [name]}),
        )
        .map(|_| ())
    }

    fn remove_label(&self, repo: &str, number: u64, name: &str) -> Result<(), BackendError> {
        // a 404 says the label is not on the issue: that is the wanted state
        optional(self.send(
            "DELETE",
            &format!("repos/{repo}/issues/{number}/labels/{}", encode_path(name)),
            None,
        ))
        .map(|_| ())
    }

    fn issue_comments(
        &self,
        repo: &str,
        number: u64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError> {
        super::comments::issue_comments(self, repo, number, tag)
    }

    fn comments_since(
        &self,
        repo: &str,
        since_epoch: i64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError> {
        super::comments::comments_since(self, repo, since_epoch, tag)
    }

    fn comments_all(
        &self,
        repo: &str,
        progress: &dyn Fn(usize, Option<u64>),
    ) -> Result<Vec<CommentData>, BackendError> {
        super::comments::comments_all(self, repo, progress)
    }

    fn comment_edits(&self, node_ids: &[String]) -> Result<Vec<EditHistory>, BackendError> {
        super::comments::comment_edits(self, node_ids)
    }

    fn post_comment(
        &self,
        repo: &str,
        number: u64,
        body: &str,
    ) -> Result<PostedComment, BackendError> {
        super::comments::post_comment(self, repo, number, body)
    }

    fn edit_comment(&self, repo: &str, id: u64, body: &str) -> Result<(), BackendError> {
        super::comments::edit_comment(self, repo, id, body)
    }

    fn delete_comment(&self, repo: &str, id: u64) -> Result<(), BackendError> {
        super::comments::delete_comment(self, repo, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_name_is_encoded_for_a_url_path() {
        assert_eq!(
            encode_path("agent: hermes@host-b"),
            "agent%3A%20hermes%40host-b"
        );
        assert_eq!(encode_path("needs-owner"), "needs-owner");
    }

    #[test]
    fn the_close_write_has_the_state_and_its_reason() {
        assert_eq!(
            close_body(CloseReason::Completed),
            json!({"state": "closed", "state_reason": "completed"})
        );
        assert_eq!(
            close_body(CloseReason::NotPlanned),
            json!({"state": "closed", "state_reason": "not_planned"})
        );
    }

    #[test]
    fn the_timeline_names_the_prs_that_refer_to_the_issue() {
        let t = json!([
            {"event": "labeled"},
            // a PR, with the repo in the answer
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {
                "number": 9, "pull_request": {}, "repository": {"full_name": "o/r"}}}},
            // the same PR again: once
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {
                "number": 9, "pull_request": {}, "repository": {"full_name": "O/R"}}}},
            // a plain issue: skipped
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {
                "number": 10, "repository": {"full_name": "o/r"}}}},
            // a PR with only the repository URL
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {
                "number": 11, "pull_request": {},
                "repository_url": "https://api.github.com/repos/o/r2"}}},
            // no repo at all: skipped
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {
                "number": 12, "pull_request": {}}}},
        ]);
        assert_eq!(
            timeline_prs(t.as_array().unwrap()),
            vec![("o/r".to_string(), 9), ("o/r2".to_string(), 11)]
        );
        assert!(timeline_prs(&[]).is_empty());
    }
}
