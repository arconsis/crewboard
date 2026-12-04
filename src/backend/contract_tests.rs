//! The contract of the comment calls of [`Record`]: ONE list of cases ([`CASES`]), run by two
//! runners on two backends. The memory backend ([`super::memory`]) and the GitHub adapter
//! (`github::Client` on a loopback server that answers as the GitHub REST API does) must give the
//! same facts, so a drift of either fails a test.
//!
//! A case gets a fresh backend whose calls act as one account, with issue 2 of `o/r` and issue 3
//! of `o/r` there. It compares facts that do not depend on the backend (bodies, authors, order,
//! "unchanged"), never ids or times.
//!
//! Not in the contract: the edit history (`comment_edits`, a GraphQL read on GitHub). The feed
//! tests on the memory backend and the component tests on the HTTP fake cover it.

use super::memory::MemoryBackend;
use super::record::{CommentData, CommentsRead, Record};
use crate::github::{Client, Token};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

/// The account of the calls in every case.
const ME: &str = "dev-bot";
const ME_ID: u64 = 5;

/// A read with `tag` that must change: the list and its tag.
fn changed(r: CommentsRead) -> (Vec<CommentData>, String) {
    match r {
        CommentsRead::Changed { comments, tag } => (comments, tag.expect("a tag")),
        CommentsRead::Unchanged => panic!("expected the list, got unchanged"),
    }
}

fn bodies(c: &[CommentData]) -> Vec<&str> {
    c.iter().map(|c| c.body.as_str()).collect()
}

/// Two posts: the list of the issue holds both, oldest first, by the account of the calls, and
/// a post on another issue is not in it.
fn posts_come_back_oldest_first(r: &dyn Record) {
    let a = r.post_comment("o/r", 2, "first").unwrap();
    r.post_comment("o/r", 3, "elsewhere").unwrap();
    r.post_comment("o/r", 2, "second").unwrap();
    let (list, _) = changed(r.issue_comments("o/r", 2, None).unwrap());
    assert_eq!(bodies(&list), ["first", "second"]);
    assert!(list.iter().all(|c| c.issue == 2));
    assert!(
        list.iter()
            .all(|c| c.author.as_deref() == Some(ME) && c.author_id == Some(ME_ID))
    );
    assert_eq!(list[0].id, a.id);
    assert!(list.iter().all(|c| c.created_epoch == c.updated_epoch));
    assert!(
        list.iter()
            .all(|c| !c.node_id.is_empty() && !c.url.is_empty())
    );
    assert_eq!(a.created.as_deref(), Some(list[0].created.as_str()));
}

/// A read with the tag of the last read is "unchanged" while the list is the same; a new post
/// changes it; a wrong tag reads the list.
fn the_tag_of_a_read_holds_until_the_list_changes(r: &dyn Record) {
    r.post_comment("o/r", 2, "one").unwrap();
    let (_, tag) = changed(r.issue_comments("o/r", 2, None).unwrap());
    assert_eq!(
        r.issue_comments("o/r", 2, Some(&tag)).unwrap(),
        CommentsRead::Unchanged
    );
    let (list, _) = changed(r.issue_comments("o/r", 2, Some("\"other\"")).unwrap());
    assert_eq!(bodies(&list), ["one"]);
    r.post_comment("o/r", 2, "two").unwrap();
    let (list, fresh) = changed(r.issue_comments("o/r", 2, Some(&tag)).unwrap());
    assert_eq!(bodies(&list), ["one", "two"]);
    assert_ne!(fresh, tag);
}

/// An edit changes the body, keeps `created` and moves `updated`; a read with the tag from
/// before the edit gets the list.
fn an_edit_moves_updated_and_keeps_created(r: &dyn Record) {
    let p = r.post_comment("o/r", 2, "draft").unwrap();
    let (before, tag) = changed(r.issue_comments("o/r", 2, None).unwrap());
    r.edit_comment("o/r", p.id, "final").unwrap();
    let (after, _) = changed(r.issue_comments("o/r", 2, Some(&tag)).unwrap());
    assert_eq!(bodies(&after), ["final"]);
    assert_eq!(after[0].created, before[0].created);
    assert!(after[0].updated_epoch > after[0].created_epoch);
}

/// A delete takes the comment out of the list; a delete or an edit of a comment that is not
/// there is "not found".
fn a_deleted_comment_is_gone(r: &dyn Record) {
    let a = r.post_comment("o/r", 2, "keep").unwrap();
    let b = r.post_comment("o/r", 2, "drop").unwrap();
    r.delete_comment("o/r", b.id).unwrap();
    let (list, _) = changed(r.issue_comments("o/r", 2, None).unwrap());
    assert_eq!(bodies(&list), ["keep"]);
    assert_eq!(list[0].id, a.id);
    assert!(r.delete_comment("o/r", b.id).unwrap_err().is_not_found());
    assert!(r.edit_comment("o/r", b.id, "x").unwrap_err().is_not_found());
}

/// The feed of a repo: every issue, newest change first, only the changes at or after
/// `since`; an edit moves a comment to the front; the tag holds as for one issue.
fn the_feed_is_newest_change_first(r: &dyn Record) {
    let a = r.post_comment("o/r", 2, "a").unwrap();
    r.post_comment("o/r", 3, "b").unwrap();
    r.post_comment("o/r", 2, "c").unwrap();
    let (all, tag) = changed(r.comments_since("o/r", 0, None).unwrap());
    assert_eq!(bodies(&all), ["c", "b", "a"]);
    assert_eq!(
        r.comments_since("o/r", 0, Some(&tag)).unwrap(),
        CommentsRead::Unchanged
    );
    r.edit_comment("o/r", a.id, "a2").unwrap();
    let (all, _) = changed(r.comments_since("o/r", 0, Some(&tag)).unwrap());
    assert_eq!(bodies(&all), ["a2", "c", "b"]);
    let since = all[1].updated_epoch;
    let (recent, _) = changed(r.comments_since("o/r", since, None).unwrap());
    assert_eq!(bodies(&recent), ["a2", "c"]);
    let (none, _) = changed(
        r.comments_since("o/r", all[0].updated_epoch + 1, None)
            .unwrap(),
    );
    assert!(none.is_empty());
}

/// One case of the contract: its name and the check it runs on a backend.
type Case = (&'static str, fn(&dyn Record));

/// Issue 99 is not there: its comments cannot be read, and a post on it fails, as "not
/// found".
fn an_unknown_issue_is_not_found(r: &dyn Record) {
    assert!(r.post_comment("o/r", 99, "x").unwrap_err().is_not_found());
    assert!(
        r.issue_comments("o/r", 99, None)
            .unwrap_err()
            .is_not_found()
    );
    let (all, _) = changed(r.comments_since("o/r", 0, None).unwrap());
    assert!(all.is_empty(), "the failed post left nothing");
}

/// THE list of cases. Both runners run each of them.
const CASES: &[Case] = &[
    ("posts_come_back_oldest_first", posts_come_back_oldest_first),
    (
        "the_tag_of_a_read_holds_until_the_list_changes",
        the_tag_of_a_read_holds_until_the_list_changes,
    ),
    (
        "an_edit_moves_updated_and_keeps_created",
        an_edit_moves_updated_and_keeps_created,
    ),
    ("a_deleted_comment_is_gone", a_deleted_comment_is_gone),
    (
        "the_feed_is_newest_change_first",
        the_feed_is_newest_change_first,
    ),
    (
        "an_unknown_issue_is_not_found",
        an_unknown_issue_is_not_found,
    ),
];

#[test]
fn the_comment_contract_holds_on_the_memory_backend() {
    for (name, case) in CASES {
        let m = MemoryBackend::new(ME, ME_ID);
        m.issue_seed("o/r", 2, "two", "");
        m.issue_seed("o/r", 3, "three", "");
        eprintln!("memory: {name}");
        case(&m);
    }
}

#[test]
fn the_comment_contract_holds_on_the_github_adapter() {
    for (name, case) in CASES {
        let port = RestComments::start();
        let c = Client::for_base(
            Token::new("contract-token"),
            &format!("http://127.0.0.1:{port}"),
        )
        .unwrap();
        eprintln!("github: {name}");
        case(&c);
    }
}

/// Each case has its own name, so a failure names the case.
#[test]
fn the_case_names_are_unique() {
    let names: Vec<&str> = CASES.iter().map(|(n, _)| *n).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "a case name twice");
}

/// A loopback server that answers the comment calls as the GitHub REST API does: the comments
/// of an issue oldest first, the feed of a repo by `since` newest change first, an `ETag` on each
/// list and a `304` for the `If-None-Match` of an unchanged list, `201` for a post, `200` for an
/// edit, `204` for a delete, and `404` for a comment or an issue that is not there (issues 2 and
/// 3 are there). The feed is sorted as the query asks (`sort`, `direction`), by default oldest
/// creation first, as GitHub does. Its tag is its own (a hash of the JSON of the list), not the
/// one of the memory backend.
struct RestComments {
    clock: i64,
    next: u64,
    /// id -> (issue, created, updated, body)
    comments: BTreeMap<u64, (u64, i64, i64, String)>,
}

impl RestComments {
    fn start() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(RestComments {
            clock: 1_792_072_800,
            next: 9_000,
            comments: BTreeMap::new(),
        }));
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                let Some((method, path, headers, body)) = read_request(&mut c) else {
                    continue;
                };
                let (status, extra, out) = state
                    .lock()
                    .unwrap()
                    .answer(&method, &path, &headers, &body);
                let reason = match status {
                    200 => "OK",
                    201 => "Created",
                    204 => "No Content",
                    304 => "Not Modified",
                    _ => "Not Found",
                };
                let text = out.map(|v| v.to_string()).unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n",
                    text.len()
                );
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(text.as_bytes());
            }
        });
        port
    }

    fn json_of(&self, id: u64) -> Value {
        let (issue, created, updated, body) = &self.comments[&id];
        let ts = crate::clock::format_ts;
        json!({
            "id": id,
            "node_id": format!("IC_kwgh{id}"),
            "issue_url": format!("http://127.0.0.1/repos/o/r/issues/{issue}"),
            "html_url": format!("https://github.com/o/r/issues/{issue}#issuecomment-{id}"),
            "user": {"login": ME, "id": ME_ID},
            "created_at": ts(*created),
            "updated_at": ts(*updated),
            "body": body,
        })
    }

    /// A list with its tag, or a 304 for the tag of the caller.
    fn list(
        &self,
        ids: Vec<u64>,
        headers: &BTreeMap<String, String>,
    ) -> (u16, String, Option<Value>) {
        let v = Value::Array(ids.into_iter().map(|id| self.json_of(id)).collect());
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in v.to_string().bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let tag = format!("W/\"{h:016x}\"");
        if headers.get("if-none-match") == Some(&tag) {
            return (304, format!("etag: {tag}\r\n"), None);
        }
        (200, format!("etag: {tag}\r\n"), Some(v))
    }

    fn answer(
        &mut self,
        method: &str,
        path: &str,
        headers: &BTreeMap<String, String>,
        body: &str,
    ) -> (u16, String, Option<Value>) {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let text = || {
            serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|v| v.get("body").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default()
        };
        let missing = (404, String::new(), Some(json!({"message": "Not Found"})));
        match (method, parts.as_slice()) {
            // the feed of the repo
            ("GET", ["repos", "o", "r", "issues", "comments"]) => {
                let arg = |k: &str| {
                    query
                        .split('&')
                        .find_map(|kv| kv.strip_prefix(k)?.strip_prefix('='))
                };
                let since = arg("since").and_then(crate::clock::parse_ts).unwrap_or(0);
                let mut ids: Vec<u64> = self
                    .comments
                    .iter()
                    .filter(|(_, c)| c.2 >= since)
                    .map(|(id, _)| *id)
                    .collect();
                let by_updated = arg("sort") == Some("updated");
                ids.sort_by_key(|id| {
                    let c = &self.comments[id];
                    (if by_updated { c.2 } else { c.1 }, *id)
                });
                if arg("direction") == Some("desc") {
                    ids.reverse();
                }
                self.list(ids, headers)
            }
            ("GET", ["repos", "o", "r", "issues", n, "comments"]) => {
                let n: u64 = n.parse().unwrap_or(0);
                if !(2..=3).contains(&n) {
                    return missing;
                }
                let ids = self
                    .comments
                    .iter()
                    .filter(|(_, c)| c.0 == n)
                    .map(|(id, _)| *id)
                    .collect();
                self.list(ids, headers)
            }
            ("POST", ["repos", "o", "r", "issues", n, "comments"]) => {
                if !matches!(*n, "2" | "3") {
                    return missing;
                }
                self.next += 1;
                self.clock += 1;
                let id = self.next;
                let n: u64 = n.parse().unwrap_or(0);
                self.comments
                    .insert(id, (n, self.clock, self.clock, text()));
                (201, String::new(), Some(self.json_of(id)))
            }
            ("PATCH", ["repos", "o", "r", "issues", "comments", id]) => {
                let id: u64 = id.parse().unwrap_or(0);
                self.clock += 1;
                let now = self.clock;
                let body = text();
                match self.comments.get_mut(&id) {
                    Some(c) => {
                        c.2 = now;
                        c.3 = body;
                        (200, String::new(), Some(self.json_of(id)))
                    }
                    None => missing,
                }
            }
            ("DELETE", ["repos", "o", "r", "issues", "comments", id]) => {
                let id: u64 = id.parse().unwrap_or(0);
                match self.comments.remove(&id) {
                    Some(_) => (204, String::new(), None),
                    None => missing,
                }
            }
            _ => missing,
        }
    }
}

/// One HTTP request: method, path with query, lower-case headers, and the body (read by its
/// `content-length`).
fn read_request(
    c: &mut std::net::TcpStream,
) -> Option<(String, String, BTreeMap<String, String>, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = c.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let headers: BTreeMap<String, String> = lines
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_ascii_lowercase(), v.trim().to_string()))
        })
        .collect();
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() < head_end + len {
        let n = c.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
    Some((method, path, headers, body))
}
