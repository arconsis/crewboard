//! Issues on GitHub: [`Record`] for the client. The lists go over the typed REST calls of
//! [`super::api::issues`]. The read, the creation and the two writes of one issue and the calls
//! for a label are here.

use super::api::issues;
use super::{Client, GhError, is_already_exists, optional};
use crate::backend::record::{IssueInfo, IssueState, IssueSummary, Record};
use serde_json::{Value, json};

/// The issue of one answer of the server.
pub(crate) fn parse_issue(v: &Value) -> Result<IssueInfo, GhError> {
    let shape = |m: &str| GhError::Shape(format!("issue: {m}"));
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

impl Record for Client {
    fn issue(&self, repo: &str, number: u64) -> Result<IssueInfo, GhError> {
        let r = self.get(&format!("repos/{repo}/issues/{number}"))?;
        parse_issue(&r.body)
    }

    fn create_issue(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        labels: &[&str],
    ) -> Result<IssueInfo, GhError> {
        let r = self.post(
            &format!("repos/{repo}/issues"),
            &json!({"title": title, "body": body, "labels": labels}),
        )?;
        parse_issue(&r.body)
    }

    fn set_issue_body(&self, repo: &str, number: u64, body: &str) -> Result<(), GhError> {
        self.send(
            "PATCH",
            &format!("repos/{repo}/issues/{number}"),
            Some(&json!({"body": body})),
        )?;
        Ok(())
    }

    fn reopen_issue(&self, repo: &str, number: u64) -> Result<(), GhError> {
        self.send(
            "PATCH",
            &format!("repos/{repo}/issues/{number}"),
            Some(&json!({"state": "open"})),
        )?;
        Ok(())
    }

    fn issues_labelled(
        &self,
        repo: &str,
        label: &str,
        state: IssueState,
    ) -> Result<Vec<IssueSummary>, GhError> {
        issues::list_labelled(self, repo, label, state)
    }

    fn newest_closed_issues(
        &self,
        repo: &str,
        label: &str,
        n: usize,
    ) -> Result<Vec<IssueSummary>, GhError> {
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
    ) -> Result<(), GhError> {
        match self.post(
            &format!("repos/{repo}/labels"),
            &json!({"name": name, "color": color, "description": description}),
        ) {
            Ok(_) => Ok(()),
            Err(e) if is_already_exists(&e) => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn add_label(&self, repo: &str, number: u64, name: &str) -> Result<(), GhError> {
        self.post(
            &format!("repos/{repo}/issues/{number}/labels"),
            &json!({"labels": [name]}),
        )
        .map(|_| ())
    }

    fn remove_label(&self, repo: &str, number: u64, name: &str) -> Result<(), GhError> {
        // a 404 says the label is not on the issue: that is the wanted state
        optional(self.send(
            "DELETE",
            &format!("repos/{repo}/issues/{number}/labels/{}", encode_path(name)),
            None,
        ))
        .map(|_| ())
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
}
