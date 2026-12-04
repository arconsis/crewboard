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

// ---------------------------------------------------------------------------------------------
// The contract of the repo, its pull requests and the token (`Hosting`, `Identity`): one more
// list of cases ([`HOST_CASES`]), the same two runners. Each runner puts the same facts
// ([`host_facts`] on the memory backend, [`RestHost`] on the loopback) before a case.

use super::checks::{CheckRun, Checks, Run, SourceRead, StatusItem};
use super::hosting::{BranchDelete, Hosting};
use super::identity::Identity;
use super::memory::CiSeed;
use crate::base::BackendError;

/// A backend that a case of [`HOST_CASES`] reads: the repo, its pull requests, its checks and
/// the token.
trait HostBackend: Hosting + Checks + Identity {}
impl<T: Hosting + Checks + Identity> HostBackend for T {}

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
/// A commit whose checks the token may not read.
const HIDDEN: &str = "fedcba9876543210fedcba9876543210fedcba98";

/// The facts of every case, on the memory backend: the token `dev-bot` (id 5, classic scopes),
/// the account `maint-a` (id 501), the repo `o/r` (default branch `main`, the token may push),
/// the open PR 5 (head `SHA` on `dev-a/7-fix`, base `main`), `README.md` on `main` and on the
/// branch `dev`, the directory `docs`, and the head 2 commits behind `main`.
fn host_facts() -> MemoryBackend {
    let m = MemoryBackend::new(ME, ME_ID);
    m.set_scopes(Some("repo, project"));
    m.account_seed("maint-a", Some(501));
    m.set_default_branch("o/r", "main");
    m.set_push("o/r", Some(true));
    m.pull_seed(
        "o/r",
        5,
        super::hosting::Pull {
            state: Some("open".into()),
            head_ref: Some("dev-a/7-fix".into()),
            head_sha: Some(SHA.into()),
            base_ref: Some("main".into()),
            mergeable_state: Some("clean".into()),
            ..Default::default()
        },
    );
    m.set_file("o/r", None, "README.md", Ok("hello\n"));
    m.set_file("o/r", Some("dev"), "README.md", Ok("dev text\n"));
    m.set_file("o/r", None, "docs", Err(super::memory::NO_CONTENT));
    m.set_behind("o/r", "main", SHA, 2);
    m.set_branch_info("o/r", "main", json!({"name": "main", "protected": false}));
    m.set_required("o/r", "main", &["build"]);
    m.set_checks(
        "o/r",
        SHA,
        CiSeed {
            runs: vec![Run {
                id: 77,
                name: Some("ci".into()),
                event: Some("push".into()),
                status: Some("completed".into()),
                conclusion: Some("success".into()),
                head_sha: Some(SHA.into()),
                check_suite_id: Some(7),
                ..Run::default()
            }],
            check_runs: vec![CheckRun {
                id: 70,
                name: Some("build".into()),
                status: Some("completed".into()),
                conclusion: Some("success".into()),
                head_sha: Some(SHA.into()),
                check_suite_id: Some(7),
                ..CheckRun::default()
            }],
            statuses: vec![StatusItem {
                id: 9,
                context: Some("ci/ext".into()),
                state: Some("success".into()),
                ..StatusItem::default()
            }],
            combined: Some("success".into()),
            unreadable: false,
        },
    );
    m.set_checks(
        "o/r",
        HIDDEN,
        CiSeed {
            unreadable: true,
            ..CiSeed::default()
        },
    );
    m
}

/// Who the token is, its scopes, an account by login, and the push access of a repo.
fn the_token_and_an_account_are_read(r: &dyn HostBackend) {
    assert_eq!(r.me().unwrap(), ME);
    assert_eq!(r.my_id().unwrap(), Some(ME_ID));
    assert_eq!(r.token_scopes().as_deref(), Some("repo, project"));
    assert_eq!(r.account("maint-a").unwrap().id, Some(501));
    assert!(r.account("ghost").unwrap_err().is_not_found());
    assert_eq!(r.push_access("o/r").unwrap(), Some(true));
    assert!(r.push_access("o/none").unwrap_err().is_not_found());
}

/// The default branch of a repo, and one pull request; what is not there is "not found".
fn the_default_branch_and_a_pull_are_read(r: &dyn HostBackend) {
    assert_eq!(r.default_branch_of("o/r").unwrap().as_deref(), Some("main"));
    assert!(r.default_branch_of("o/none").unwrap_err().is_not_found());
    let p = r.pull("o/r", 5).unwrap();
    assert_eq!(p.state.as_deref(), Some("open"));
    assert_eq!(p.head_sha.as_deref(), Some(SHA));
    assert_eq!(p.head_ref.as_deref(), Some("dev-a/7-fix"));
    assert_eq!(p.base_ref.as_deref(), Some("main"));
    assert_eq!(p.mergeable_state.as_deref(), Some("clean"));
    assert!(!p.merged);
    assert!(r.pull("o/r", 6).unwrap_err().is_not_found());
    assert_eq!(r.commits_behind("o/r", "main", SHA).unwrap(), Some(2));
}

/// A file of the default branch and of another branch; a directory has no text; a file that
/// is not there is "not found"; a trust path that is no plain path is refused.
fn files_are_read_by_branch(r: &dyn HostBackend) {
    assert_eq!(
        r.repo_file("o/r", "README.md", None).unwrap().text,
        Ok("hello\n".to_string())
    );
    assert_eq!(
        r.default_branch_file("o/r", "README.md").unwrap().text,
        Ok("hello\n".to_string())
    );
    assert_eq!(
        r.repo_file("o/r", "README.md", Some("dev")).unwrap().text,
        Ok("dev text\n".to_string())
    );
    assert_eq!(
        r.repo_file("o/r", "docs", None).unwrap().text,
        Err(super::memory::NO_CONTENT.to_string())
    );
    assert!(
        r.repo_file("o/r", "missing.md", None)
            .unwrap_err()
            .is_not_found()
    );
    // no plain path: refused before any request (a 404 of a server would be another error)
    let e = r.default_branch_file("o/r", "../x").unwrap_err();
    assert!(matches!(e, BackendError::Shape(_)), "{e:?}");
}

/// The check sources of a commit, one run by id, the required checks of a branch, and a
/// commit whose sources the token may not read; the judgement of the CI on top of them.
fn the_checks_of_a_commit_are_read(r: &dyn HostBackend) {
    let SourceRead::Read(Ok(runs)) = r.runs("o/r", SHA, false).unwrap() else {
        panic!("the runs")
    };
    let run = (
        runs.len(),
        runs[0].id,
        runs[0].event.as_deref(),
        runs[0].check_suite_id,
    );
    assert_eq!(run, (1, 77, Some("push"), Some(7)));
    assert_eq!(runs[0].conclusion.as_deref(), Some("success"));
    let SourceRead::Read(Ok(checks)) = r.check_runs("o/r", SHA, false).unwrap() else {
        panic!("the check runs")
    };
    assert_eq!(checks[0].name.as_deref(), Some("build"));
    assert_eq!(checks[0].check_suite_id, Some(7));
    let SourceRead::Read(c) = r.combined_status("o/r", SHA, false).unwrap() else {
        panic!("the combined status")
    };
    assert_eq!(
        (c.state.as_deref(), c.total_count),
        (Some("success"), Some(1))
    );
    let SourceRead::Read(Ok(st)) = r.statuses("o/r", SHA, false).unwrap() else {
        panic!("the statuses")
    };
    assert_eq!(st[0].context.as_deref(), Some("ci/ext"));
    assert_eq!(r.run("o/r", 77).unwrap().map(|x| x.id), Some(77));
    assert!(r.run("o/r", 78).unwrap().is_none());
    assert_eq!(
        r.required("o/r", "main").unwrap(),
        Some(vec!["build".to_string()])
    );
    assert_eq!(r.required("o/r", "dev").unwrap(), None);
    // the token may not read: unreadable with the reason, never an empty list
    for read in [
        r.runs("o/r", HIDDEN, false)
            .map(|x| matches!(x, SourceRead::Unreadable(_))),
        r.check_runs("o/r", HIDDEN, false)
            .map(|x| matches!(x, SourceRead::Unreadable(_))),
        r.statuses("o/r", HIDDEN, false)
            .map(|x| matches!(x, SourceRead::Unreadable(_))),
    ] {
        assert!(read.unwrap());
    }
    let SourceRead::Unreadable(why) = r.runs("o/r", HIDDEN, false).unwrap() else {
        panic!()
    };
    assert_eq!(
        why,
        "HTTP 403, token lacks a permission (Resource not accessible by integration)"
    );
    // the judgement over the sources
    let q = crate::services::ci_evidence::CiQuery {
        repo: "o/r",
        sha: SHA,
        base: "main",
        ..Default::default()
    };
    let facts = crate::services::ci_evidence::fetch_ci(r, &q).unwrap().0;
    assert!(
        matches!(facts, crate::rules::evidence::CiFacts::Green { .. }),
        "{facts:?}"
    );
}

/// A branch and its rules are read; a branch is deleted once; the default branch and a name
/// with a dot segment are not.
fn a_branch_is_read_and_deleted_once(r: &dyn HostBackend) {
    assert_eq!(
        r.branch_info("o/r", "main").unwrap()["protected"],
        json!(false)
    );
    assert_eq!(r.branch_rule_list("o/r", "main").unwrap(), json!([]));
    assert_eq!(
        r.delete_branch("o/r", "dev-a/7-fix").unwrap(),
        BranchDelete::Deleted
    );
    let gone = r.delete_branch("o/r", "dev-a/7-fix").unwrap_err();
    assert!(
        matches!(gone, BackendError::Http { status: 422, .. }),
        "{gone:?}"
    );
    let main = r.delete_branch("o/r", "main").unwrap_err();
    assert!(
        matches!(main, BackendError::Http { status: 422, .. }),
        "{main:?}"
    );
    assert!(matches!(
        r.delete_branch("o/r", "dev-a/../main").unwrap(),
        BranchDelete::NotSent(_)
    ));
}

/// The merge is at the verified head only: another SHA is refused (409) and merges nothing; at
/// the head it merges and closes the PR; a merged PR is not merged again (405).
fn a_merge_is_at_the_verified_head_only(r: &dyn HostBackend) {
    let stale = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    let e = r.merge_pull("o/r", 5, stale, "squash").unwrap_err();
    assert!(matches!(e, BackendError::Http { status: 409, .. }), "{e:?}");
    assert!(!r.pull("o/r", 5).unwrap().merged);
    assert!(r.merge_pull("o/r", 5, SHA, "squash").unwrap().is_some());
    let p = r.pull("o/r", 5).unwrap();
    assert!(p.merged);
    assert_eq!(p.state.as_deref(), Some("closed"));
    let e = r.merge_pull("o/r", 5, SHA, "squash").unwrap_err();
    assert!(matches!(e, BackendError::Http { status: 405, .. }), "{e:?}");
}

/// One case of the host contract: its name and the check it runs on a backend.
type HostCase = (&'static str, fn(&dyn HostBackend));

/// THE list of host cases. Both runners run each of them.
const HOST_CASES: &[HostCase] = &[
    (
        "the_token_and_an_account_are_read",
        the_token_and_an_account_are_read,
    ),
    (
        "the_default_branch_and_a_pull_are_read",
        the_default_branch_and_a_pull_are_read,
    ),
    ("files_are_read_by_branch", files_are_read_by_branch),
    (
        "a_merge_is_at_the_verified_head_only",
        a_merge_is_at_the_verified_head_only,
    ),
    (
        "the_checks_of_a_commit_are_read",
        the_checks_of_a_commit_are_read,
    ),
    (
        "a_branch_is_read_and_deleted_once",
        a_branch_is_read_and_deleted_once,
    ),
];

#[test]
fn the_host_contract_holds_on_the_memory_backend() {
    for (name, case) in HOST_CASES {
        eprintln!("memory: {name}");
        case(&host_facts());
    }
}

#[test]
fn the_host_contract_holds_on_the_github_adapter() {
    for (name, case) in HOST_CASES {
        let port = RestHost::start();
        let c = Client::for_base(
            Token::new("contract-token"),
            &format!("http://127.0.0.1:{port}"),
        )
        .unwrap();
        eprintln!("github: {name}");
        case(&c);
    }
}

#[test]
fn the_host_case_names_are_unique() {
    let mut names: Vec<&str> = HOST_CASES.iter().map(|(n, _)| *n).collect();
    let all = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all, "a case name twice");
}

/// A loopback server with the facts of [`host_facts`], answering as the GitHub REST API does:
/// `GET /user` (with the `x-oauth-scopes` header on every answer), `GET /users/{login}`,
/// `GET /repos/{r}` (default branch, permissions), `GET /repos/{r}/pulls/{n}`, `PUT
/// /repos/{r}/pulls/{n}/merge` (409 for another head, 405 for a merged PR), `GET
/// /repos/{r}/contents/{path}[?ref=]` (a file in base64, a directory as a list), `GET
/// /repos/{r}/compare/{base}...{head}`, and 404 for everything else.
struct RestHost {
    merged: bool,
    /// The head branch of PR 5 is there until it is deleted.
    head_branch: bool,
}

impl RestHost {
    fn start() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(RestHost {
            merged: false,
            head_branch: true,
        }));
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                let Some((method, path, _, body)) = read_request(&mut c) else {
                    continue;
                };
                let (status, out) = state.lock().unwrap().answer(&method, &path, &body);
                let reason = match status {
                    200 => "OK",
                    204 => "No Content",
                    403 => "Forbidden",
                    405 => "Method Not Allowed",
                    409 => "Conflict",
                    422 => "Unprocessable Entity",
                    _ => "Not Found",
                };
                // a 204 has no body
                let text = if out.is_null() {
                    String::new()
                } else {
                    out.to_string()
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\nx-oauth-scopes: repo, project\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    text.len()
                );
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(text.as_bytes());
            }
        });
        port
    }

    fn answer(&mut self, method: &str, path: &str, body: &str) -> (u16, Value) {
        use base64::Engine;
        let run_json = || {
            json!({
                "id": 77, "name": "ci", "event": "push", "status": "completed",
                "conclusion": "success", "head_sha": SHA, "check_suite_id": 7
            })
        };
        let b64 = |t: &str| base64::engine::general_purpose::STANDARD.encode(t);
        let file =
            |t: &str| json!({"type": "file", "encoding": "base64", "content": b64(t), "sha": "b1"});
        let missing = (404, json!({"message": "Not Found"}));
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        match (method, parts.as_slice()) {
            ("GET", ["user"]) => (200, json!({"login": ME, "id": ME_ID})),
            ("GET", ["users", "maint-a"]) => {
                (200, json!({"id": 501, "node_id": "U_m", "type": "User"}))
            }
            ("GET", ["repos", "o", "r"]) => (
                200,
                json!({"default_branch": "main", "permissions": {"push": true}}),
            ),
            ("GET", ["repos", "o", "r", "pulls", "5"]) => (
                200,
                json!({
                    "number": 5,
                    "state": if self.merged { "closed" } else { "open" },
                    "head": {"ref": "dev-a/7-fix", "sha": SHA, "repo": {"full_name": "o/r"}},
                    "base": {"ref": "main", "repo": {"default_branch": "main"}},
                    "mergeable_state": "clean",
                    "merged": self.merged,
                    "merge_commit_sha": if self.merged { Value::from("c0ffee") } else { Value::Null },
                }),
            ),
            ("PUT", ["repos", "o", "r", "pulls", "5", "merge"]) => {
                let sha = serde_json::from_str::<Value>(body)
                    .ok()
                    .and_then(|v| v.get("sha").and_then(Value::as_str).map(str::to_string));
                if self.merged {
                    (405, json!({"message": "Pull Request is not mergeable"}))
                } else if sha.as_deref() != Some(SHA) {
                    (
                        409,
                        json!({"message": "Head branch was modified. Review and try the merge again."}),
                    )
                } else {
                    self.merged = true;
                    (200, json!({"sha": "c0ffee", "merged": true}))
                }
            }
            ("GET", ["repos", "o", "r", "contents", "README.md"]) => match query {
                "" => (200, file("hello\n")),
                "ref=dev" => (200, file("dev text\n")),
                _ => missing,
            },
            ("GET", ["repos", "o", "r", "contents", "docs"]) if query.is_empty() => {
                (200, json!([{"name": "a.md", "type": "file"}]))
            }
            ("GET", ["repos", "o", "r", "compare", range]) if *range == format!("main...{SHA}") => {
                (200, json!({"behind_by": 2, "ahead_by": 1}))
            }
            // the checks: a 403 for the commit that the token may not read
            ("GET", ["repos", "o", "r", "actions", "runs"])
            | ("GET", ["repos", "o", "r", "commits", _, "check-runs"])
            | ("GET", ["repos", "o", "r", "commits", _, "status"])
            | ("GET", ["repos", "o", "r", "commits", _, "statuses"])
                if path.contains(HIDDEN) || query.contains(HIDDEN) =>
            {
                (
                    403,
                    json!({"message": "Resource not accessible by integration"}),
                )
            }
            ("GET", ["repos", "o", "r", "actions", "runs"]) if query.contains(SHA) => (
                200,
                json!({"total_count": 1, "workflow_runs": [run_json()]}),
            ),
            ("GET", ["repos", "o", "r", "actions", "runs", "77"]) => (200, run_json()),
            ("GET", ["repos", "o", "r", "commits", sha, "check-runs"]) if *sha == SHA => (
                200,
                json!({"total_count": 1, "check_runs": [{
                    "id": 70, "name": "build", "status": "completed", "conclusion": "success",
                    "head_sha": SHA, "check_suite": {"id": 7}
                }]}),
            ),
            ("GET", ["repos", "o", "r", "commits", sha, "status"]) if *sha == SHA => (
                200,
                json!({"sha": SHA, "total_count": 1, "state": "success", "statuses": []}),
            ),
            ("GET", ["repos", "o", "r", "commits", sha, "statuses"]) if *sha == SHA => (
                200,
                json!([{"id": 9, "context": "ci/ext", "state": "success"}]),
            ),
            (
                "GET",
                [
                    "repos",
                    "o",
                    "r",
                    "branches",
                    "main",
                    "protection",
                    "required_status_checks",
                ],
            ) => (
                200,
                json!({"contexts": ["build"], "checks": [{"context": "build"}]}),
            ),
            ("GET", ["repos", "o", "r", "branches", "main"]) => {
                (200, json!({"name": "main", "protected": false}))
            }
            ("GET", ["repos", "o", "r", "rules", "branches", "main"]) => (200, json!([])),
            ("DELETE", ["repos", "o", "r", "git", "refs", "heads", rest @ ..]) => {
                let branch = rest.join("/");
                if branch == "main" {
                    (422, json!({"message": "Cannot delete the default branch"}))
                } else if branch == "dev-a/7-fix" && self.head_branch {
                    self.head_branch = false;
                    (204, Value::Null)
                } else {
                    (422, json!({"message": "Reference does not exist"}))
                }
            }
            _ => missing,
        }
    }
}
