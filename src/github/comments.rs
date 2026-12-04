//! Comments on GitHub: the calls behind the comment methods of [`crate::backend::record::Record`].
//! The comments of one issue and the comment feed of a repo (both conditional on an ETag), the
//! editors of comments (GraphQL), and post, edit and delete of a comment.

use super::paging::{MAX_PAGES, paged_from};
use super::{BackendError, Client, Conditional, Rest};
use crate::backend::record::{CommentData, CommentsRead, EditHistory, EditorData, PostedComment};
use crate::clock::parse_ts;
use serde_json::{Value, json};

/// One element of `GET /repos/{r}/issues/comments` or of the comments of an issue. Every field
/// that the logic needs is checked; a missing one is a shape error, never a default.
pub(crate) fn parse_comment(v: &Value) -> Result<CommentData, BackendError> {
    let shape = |m: &str| BackendError::Shape(format!("comment: {m}"));
    let s = |k: &str| -> Result<String, BackendError> {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| shape(&format!("`{k}` missing")))
    };
    let id = v
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| shape("`id` missing"))?;
    let issue_url = s("issue_url")?;
    let issue = issue_url
        .rsplit('/')
        .next()
        .and_then(|n| n.parse::<u64>().ok())
        .ok_or_else(|| shape("`issue_url` has no issue number"))?;
    let created = s("created_at")?;
    let updated = s("updated_at")?;
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(CommentData {
        id,
        issue,
        // a deleted user has `user: null`
        author: v
            .pointer("/user/login")
            .and_then(Value::as_str)
            .map(str::to_string),
        author_id: v.pointer("/user/id").and_then(Value::as_u64),
        created_epoch: parse_ts(&created).ok_or_else(|| shape("bad created_at"))?,
        updated_epoch: parse_ts(&updated).ok_or_else(|| shape("bad updated_at"))?,
        created,
        updated,
        body: text("body"),
        url: text("html_url"),
        node_id: text("node_id"),
    })
}

/// The comments of one page; a page that is not a list is a shape error, never an empty list.
fn comments_of(rest: &Rest, repo: &str) -> Result<Vec<CommentData>, BackendError> {
    let arr = rest.body.as_array().ok_or_else(|| {
        BackendError::Shape(format!(
            "comments feed of {repo} is not a list ({})",
            match &rest.body {
                Value::Object(o) => format!(
                    "object with keys {:?}",
                    o.keys().take(5).collect::<Vec<_>>()
                ),
                other => other.to_string().chars().take(80).collect(),
            }
        ))
    })?;
    arr.iter().map(parse_comment).collect()
}

/// Read all pages starting at `first`. Later pages are read without the ETag; the ETag of the
/// result is the one of the first page.
fn read_all(client: &Client, first: Rest, repo: &str) -> Result<CommentsRead, BackendError> {
    let tag = first.etag.clone();
    let paged = paged_from(client, first, MAX_PAGES)?.complete(&format!("comments of {repo}"))?;
    let mut comments = Vec::new();
    for page in &paged.pages {
        comments.extend(comments_of(page, repo)?);
    }
    Ok(CommentsRead::Changed { comments, tag })
}

/// A conditional read of `path`, then every page of the list.
fn read_list(
    client: &Client,
    path: &str,
    repo: &str,
    tag: Option<&str>,
) -> Result<CommentsRead, BackendError> {
    match client.get_conditional(path, tag)? {
        Conditional::NotModified => Ok(CommentsRead::Unchanged),
        Conditional::Modified(first) => read_all(client, first, repo),
    }
}

/// `GET /repos/{repo}/issues/{issue}/comments`.
pub(crate) fn issue_comments(
    client: &Client,
    repo: &str,
    issue: u64,
    tag: Option<&str>,
) -> Result<CommentsRead, BackendError> {
    let path = format!("repos/{repo}/issues/{issue}/comments?per_page=100");
    read_list(client, &path, repo, tag)
}

/// `GET /repos/{r}/issues/comments?since=&sort=updated` for one repo
/// (spec/events#polling-and-rate-limits).
///
/// The list is read newest first, so a new comment always lands on page 1 and the ETag of
/// page 1 changes (an ascending list would put it on the last page, behind an unchanged
/// page 1).
pub(crate) fn comments_since(
    client: &Client,
    repo: &str,
    since_epoch: i64,
    tag: Option<&str>,
) -> Result<CommentsRead, BackendError> {
    let since = crate::clock::format_ts(since_epoch);
    let path = format!(
        "repos/{repo}/issues/comments?since={since}&sort=updated&direction=desc&per_page=100"
    );
    read_list(client, &path, repo, tag)
}

/// GraphQL document that names the author and the editors of issue comments by node id, each
/// with its GitHub user id (`databaseId` of a `User`; a bot or a deleted account has none).
const EDITORS_QUERY: &str = "query($ids:[ID!]!){nodes(ids:$ids){... on IssueComment{id author{login ... on User{databaseId}} editor{login ... on User{databaseId}} userContentEdits(first:100){totalCount nodes{editor{login ... on User{databaseId}}}}}}}";

/// Comments per editor query (the `nodes` limit of GraphQL).
const EDITORS_BATCH: usize = 100;

/// The edit history of one `IssueComment` node of the editors query: the user id of the author,
/// and the last editor plus the editor of every recorded edit, each with its user id. A missing
/// editor (deleted account) has no login and no id. A history that is longer than the page, or
/// an answer without the history or its count, is not complete.
pub(crate) fn edit_history_of_node(node: &Value) -> EditHistory {
    let editor = |v: &Value| match v.pointer("/editor/login").and_then(Value::as_str) {
        Some(login) => EditorData {
            login: Some(login.to_string()),
            id: v.pointer("/editor/databaseId").and_then(Value::as_u64),
        },
        None => EditorData {
            login: None,
            id: None,
        },
    };
    let mut editors = Vec::new();
    if !node["editor"].is_null() {
        editors.push(editor(node));
    }
    let edits = node.pointer("/userContentEdits");
    let nodes = edits.and_then(|e| e.get("nodes")).and_then(Value::as_array);
    let listed = nodes.map_or(&[][..], Vec::as_slice);
    editors.extend(listed.iter().map(editor));
    let total = edits
        .and_then(|e| e.get("totalCount"))
        .and_then(Value::as_u64);
    EditHistory {
        node_id: node
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        author_id: node.pointer("/author/databaseId").and_then(Value::as_u64),
        editors,
        complete: nodes.is_some() && total.is_some_and(|t| t <= listed.len() as u64),
    }
}

/// The edit history of each comment of `node_ids`: one GraphQL call per 100. A node that GitHub
/// does not return (null, or without an id) is left out. A failed call is an error.
pub(crate) fn comment_edits(
    client: &Client,
    node_ids: &[String],
) -> Result<Vec<EditHistory>, BackendError> {
    let mut out = Vec::new();
    for chunk in node_ids.chunks(EDITORS_BATCH) {
        let data = client.graphql(EDITORS_QUERY, json!({ "ids": chunk }))?;
        let nodes = data
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| BackendError::Shape("editors query: `nodes` is not a list".into()))?;
        out.extend(
            nodes
                .iter()
                .filter(|n| n.get("id").and_then(Value::as_str).is_some())
                .map(edit_history_of_node),
        );
    }
    Ok(out)
}

/// The comment that a post created, from the answer of GitHub.
fn posted(r: &Rest) -> Result<PostedComment, BackendError> {
    let id = r
        .body
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| BackendError::Shape("posted comment has no id".into()))?;
    Ok(PostedComment {
        id,
        url: r
            .body
            .get("html_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        created: r
            .body
            .get("created_at")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// `POST /repos/{repo}/issues/{issue}/comments`, once.
pub(crate) fn post_comment(
    client: &Client,
    repo: &str,
    issue: u64,
    body: &str,
) -> Result<PostedComment, BackendError> {
    let r = client.post(
        &format!("repos/{repo}/issues/{issue}/comments"),
        &json!({"body": body}),
    )?;
    posted(&r)
}

/// `PATCH /repos/{repo}/issues/comments/{id}`. Only the author of a comment, or an account with
/// Write, can.
pub(crate) fn edit_comment(
    client: &Client,
    repo: &str,
    id: u64,
    body: &str,
) -> Result<(), BackendError> {
    client.send(
        "PATCH",
        &format!("repos/{repo}/issues/comments/{id}"),
        Some(&json!({"body": body})),
    )?;
    Ok(())
}

/// `DELETE /repos/{repo}/issues/comments/{id}`.
pub(crate) fn delete_comment(client: &Client, repo: &str, id: u64) -> Result<(), BackendError> {
    client.send(
        "DELETE",
        &format!("repos/{repo}/issues/comments/{id}"),
        None,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_comment() -> Value {
        json!({
            "id": 99,
            "issue_url": "https://api.github.com/repos/example-org/app/issues/2",
            "html_url": "https://github.com/example-org/app/issues/2#issuecomment-99",
            "user": {"login": "owner-login", "id": 7},
            "created_at": "2026-10-15T14:00:00Z",
            "updated_at": "2026-10-15T14:00:00Z",
            "body": "hello",
            "node_id": "IC_99"
        })
    }

    #[test]
    fn parses_a_feed_element() {
        let c = parse_comment(&json_comment()).unwrap();
        assert_eq!((c.id, c.issue), (99, 2));
        assert_eq!(c.author.as_deref(), Some("owner-login"));
        assert_eq!(c.author_id, Some(7));
        assert_eq!(c.created_epoch, c.updated_epoch);
        assert_eq!(c.body, "hello");
        assert_eq!(c.node_id, "IC_99");
        assert!(c.url.ends_with("#issuecomment-99"));
    }

    #[test]
    fn a_deleted_user_has_no_author_and_missing_fields_are_errors() {
        let mut j = json_comment();
        j["user"] = Value::Null;
        let c = parse_comment(&j).unwrap();
        assert_eq!((c.author, c.author_id), (None, None));
        for k in ["id", "issue_url", "created_at", "updated_at"] {
            let mut j = json_comment();
            j.as_object_mut().unwrap().remove(k);
            let e = parse_comment(&j).unwrap_err();
            assert!(e.to_string().contains("comment: "), "{k}: {e}");
        }
        let mut j = json_comment();
        j["issue_url"] = json!("https://api.github.com/x/issues/abc");
        assert!(parse_comment(&j).is_err());
        let mut j = json_comment();
        j["updated_at"] = json!("yesterday");
        assert!(
            parse_comment(&j)
                .unwrap_err()
                .to_string()
                .contains("bad updated_at")
        );
        // body, url and node id may be missing: empty text
        let mut j = json_comment();
        for k in ["body", "html_url", "node_id"] {
            j.as_object_mut().unwrap().remove(k);
        }
        let c = parse_comment(&j).unwrap();
        assert_eq!(
            (c.body, c.url, c.node_id),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn a_feed_that_is_an_object_is_a_shape_error_not_an_empty_list() {
        let rest = Rest {
            etag: None,
            link_next: None,
            body: json!({"message": "Not Found", "documentation_url": "x"}),
        };
        let e = comments_of(&rest, "a/b").unwrap_err();
        assert!(e.to_string().contains("not a list"), "{e}");
        // control: a list parses
        let ok = Rest {
            body: json!([]),
            ..rest
        };
        assert!(comments_of(&ok, "a/b").unwrap().is_empty());
    }

    #[test]
    fn a_post_answer_without_an_id_is_a_shape_error() {
        let r = |body: Value| Rest {
            etag: None,
            link_next: None,
            body,
        };
        let e = posted(&r(json!({"html_url": "u"}))).unwrap_err();
        assert!(e.to_string().contains("posted comment has no id"), "{e}");
        let p = posted(&r(json!({"id": 5, "created_at": "2026-10-15T14:00:00Z"}))).unwrap();
        assert_eq!(
            (p.id, p.url.as_str(), p.created.as_deref()),
            (5, "", Some("2026-10-15T14:00:00Z"))
        );
    }

    /// A loopback server for the comment list of an issue: a request with `If-None-Match: "e1"`
    /// gets a 304, any other one the list of one comment with the ETag `"e1"`. It records the
    /// `If-None-Match` header of each request (`None`: not sent).
    fn etag_server() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                let mut buf = [0u8; 8192];
                let n = c.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let tag = req.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("if-none-match")
                        .then(|| v.trim().to_string())
                });
                let hit = tag.as_deref() == Some("\"e1\"");
                seen2.lock().unwrap().push(tag);
                let answer = if hit {
                    "HTTP/1.1 304 Not Modified\r\netag: \"e1\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                } else {
                    let body = json!([json_comment()]).to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\netag: \"e1\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = c.write_all(answer.as_bytes());
            }
        });
        (port, seen)
    }

    #[test]
    fn the_tag_of_an_earlier_read_is_sent_and_a_304_is_unchanged() {
        let (port, seen) = etag_server();
        let c = Client::with_base(
            super::super::Token::new("secret-token-xyz"),
            format!("http://127.0.0.1:{port}"),
        )
        .unwrap();
        // without a tag: the list and its tag
        match issue_comments(&c, "o/r", 2, None).unwrap() {
            CommentsRead::Changed { comments, tag } => {
                assert_eq!(comments.len(), 1);
                assert_eq!(tag.as_deref(), Some("\"e1\""));
            }
            CommentsRead::Unchanged => panic!("no tag was sent"),
        }
        // with the tag: the header is sent and the 304 is "unchanged"
        assert_eq!(
            issue_comments(&c, "o/r", 2, Some("\"e1\"")).unwrap(),
            CommentsRead::Unchanged
        );
        // the feed of the repo too; another tag reads the list
        assert_eq!(
            comments_since(&c, "o/r", 0, Some("\"e1\"")).unwrap(),
            CommentsRead::Unchanged
        );
        assert!(matches!(
            comments_since(&c, "o/r", 0, Some("\"old\"")).unwrap(),
            CommentsRead::Changed { .. }
        ));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                None,
                Some("\"e1\"".to_string()),
                Some("\"e1\"".to_string()),
                Some("\"old\"".to_string())
            ]
        );
    }

    #[test]
    fn the_history_of_a_node_names_each_editor_and_whether_it_is_complete() {
        let full = json!({
            "id": "IC_1",
            "author": {"login": "owner-login", "databaseId": 7},
            "editor": {"login": "owner-login", "databaseId": 7},
            "userContentEdits": {"totalCount": 2, "nodes": [
                {"editor": {"login": "owner-login", "databaseId": 7}},
                {"editor": {"login": "crew-bot"}}
            ]}
        });
        let h = edit_history_of_node(&full);
        assert_eq!(
            (h.node_id.as_str(), h.author_id, h.complete),
            ("IC_1", Some(7), true)
        );
        assert_eq!(h.editors.len(), 3);
        assert_eq!(
            h.editors[2],
            EditorData {
                login: Some("crew-bot".into()),
                id: None
            }
        );
        // a deleted editor: no login, no id, also when an id is there
        let deleted = json!({"editor": {"login": null, "databaseId": 3},
            "userContentEdits": {"totalCount": 1, "nodes": [{"editor": null}]}});
        let h = edit_history_of_node(&deleted);
        assert_eq!(
            h.editors,
            vec![
                EditorData {
                    login: None,
                    id: None
                };
                2
            ]
        );
        assert!(h.complete);
        // a cut-off history, and answers without the history or its count: not complete
        let owner = json!({"login": "o", "databaseId": 1});
        for node in [
            json!({"editor": owner, "userContentEdits": {"totalCount": 150, "nodes": [{"editor": owner}]}}),
            json!({"editor": owner}),
            json!({"editor": owner, "userContentEdits": {"nodes": []}}),
            json!({"editor": owner, "userContentEdits": {"totalCount": 1}}),
        ] {
            assert!(!edit_history_of_node(&node).complete, "{node}");
        }
    }
}
