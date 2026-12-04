//! Repo files through the contents API (`GET repos/<owner>/<name>/contents/<path>`).

use super::repo_path;
use crate::github::{BackendError, Client};
use serde_json::Value;

pub use crate::backend::hosting::RepoFile;

/// One file of `repo`, at `git_ref` (`None`: the default branch). `path` and `git_ref` go into
/// the URL as they are: a caller encodes them when they may hold special characters. A file
/// that is not there is the HTTP 404 of the client: wrap the call in [`crate::github::optional`]
/// for `None`.
pub fn file(
    client: &Client,
    repo: &str,
    path: &str,
    git_ref: Option<&str>,
) -> Result<RepoFile, BackendError> {
    let at = git_ref.map(|r| format!("?ref={r}")).unwrap_or_default();
    let r = client.get(&format!("{}/contents/{path}{at}", repo_path(repo)?))?;
    Ok(RepoFile {
        text: decode_contents(&r.body),
        sha: r
            .body
            .get("sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

/// The names of the entries of a directory of `repo` at `git_ref` (`dir` empty: the root). An
/// answer that is not a list (a file) gives no names. A directory that is not there is the HTTP
/// 404 of the client.
pub fn dir_names(
    client: &Client,
    repo: &str,
    dir: &str,
    git_ref: &str,
) -> Result<Vec<String>, BackendError> {
    let path = if dir.is_empty() {
        format!("{}/contents?ref={git_ref}", repo_path(repo)?)
    } else {
        format!("{}/contents/{dir}?ref={git_ref}", repo_path(repo)?)
    };
    let r = client.get(&path)?;
    Ok(r.body
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

/// The reason of [`decode_contents`] for an answer without content.
pub(crate) const NO_CONTENT: &str = "has no content";

/// The text of a file from the answer of the contents API: base64 in lines, UTF-8 inside. The
/// one decoder for every read of a repo file. `Err` holds the reason as text that completes
/// `<file> ...`: no content (a directory, or a file over the 1 MB limit of the API, which
/// answers `encoding: none`), not base64, or not UTF-8. The reads of the workflow files use it
/// too ([`crate::github::checks`]).
pub(crate) fn decode_contents(body: &Value) -> Result<String, String> {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    let content = body.get("content").and_then(Value::as_str);
    let Some(b64) = content.filter(|_| {
        body.get("encoding")
            .and_then(Value::as_str)
            .is_none_or(|e| e == "base64")
    }) else {
        return Err(NO_CONTENT.to_string());
    };
    let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(clean)
        .map_err(|e| format!("is not base64: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("is not UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_base64_text_answer_has_text() {
        // "a\n" in base64, also in lines
        assert_eq!(
            decode_contents(&json!({"encoding": "base64", "content": "YQo=\n"})),
            Ok("a\n".to_string())
        );
        // an empty file has text: the empty text
        assert_eq!(
            decode_contents(&json!({"encoding": "base64", "content": ""})),
            Ok(String::new())
        );
        // a directory (a list), a file over the size limit (`encoding: none`), no content
        for body in [
            json!([{"name": "x"}]),
            json!({"encoding": "none", "content": ""}),
            json!({"sha": "abc"}),
        ] {
            assert_eq!(
                decode_contents(&body),
                Err("has no content".to_string()),
                "{body}"
            );
        }
        assert!(
            decode_contents(&json!({"content": "***"}))
                .unwrap_err()
                .starts_with("is not base64")
        );
        // 0xff 0xfe is no UTF-8
        assert!(
            decode_contents(&json!({"content": "//4="}))
                .unwrap_err()
                .starts_with("is not UTF-8")
        );
    }
}
