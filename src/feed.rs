//! Comment IO: the per-repo feed, one issue's comments, posting, editing and deleting.
//!
//! The layer between the backend (`Record`: the calls) and the callers (`ops/say.rs`,
//! `ops/watch.rs`). It turns the comments of the backend into [`Comment`]s, reads with ETags
//! and a cursor, reads who edited a comment of a maintainer, and posts a comment once only.

use crate::backend::identity::Identity;
use crate::backend::record::{CommentData, CommentsRead, EditHistory, PostedComment, Record};
use crate::base::BackendError;
/// The persons whose edited comments a read checks (re-exported for the callers of the feed).
pub use crate::base::Named;
use crate::comments::{Comment, Editor, Edits};
use crate::error::{CbError, CbResult};
use crate::github::{Client, TRANSIENT_ATTEMPTS, is_transient, retry_transient, with_attempts};
use crate::state::CachedComments;

/// The comment reads of the backend that the feed makes. Every `Record` has them; a test gives
/// a fake of these three reads only.
trait CommentReads {
    fn issue_comments(
        &self,
        repo: &str,
        number: u64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError>;
    fn comments_since(
        &self,
        repo: &str,
        since_epoch: i64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError>;
    fn comment_edits(&self, node_ids: &[String]) -> Result<Vec<EditHistory>, BackendError>;
}

impl<R: Record> CommentReads for R {
    fn issue_comments(
        &self,
        repo: &str,
        number: u64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError> {
        Record::issue_comments(self, repo, number, tag)
    }
    fn comments_since(
        &self,
        repo: &str,
        since_epoch: i64,
        tag: Option<&str>,
    ) -> Result<CommentsRead, BackendError> {
        Record::comments_since(self, repo, since_epoch, tag)
    }
    fn comment_edits(&self, node_ids: &[String]) -> Result<Vec<EditHistory>, BackendError> {
        Record::comment_edits(self, node_ids)
    }
}

/// The author of a comment whose account is deleted: unknown, never trusted.
const UNKNOWN_AUTHOR: &str = "(unknown)";

/// The [`Comment`] in `repo` of one comment of the backend. The editors are not read yet.
fn comment_of(d: CommentData, repo: &str) -> Comment {
    Comment {
        id: d.id,
        repo: repo.to_string(),
        issue: d.issue,
        author: d.author.unwrap_or_else(|| UNKNOWN_AUTHOR.to_string()),
        author_id: d.author_id,
        created: d.created,
        updated: d.updated,
        created_epoch: d.created_epoch,
        updated_epoch: d.updated_epoch,
        body: d.body,
        url: d.url,
        node_id: d.node_id,
        edits: None,
    }
}

/// The edits of a comment from its edit history: the user id of the author, and every editor
/// with its user id. An editor that the host did not name, and one more for a history that is
/// not complete, is [`Editor::unknown`], so it never passes as the author.
pub fn edits_of(h: &EditHistory) -> Edits {
    let mut editors: Vec<Editor> = h
        .editors
        .iter()
        .map(|e| match &e.login {
            Some(login) => Editor::new(login, e.id),
            None => Editor::unknown(),
        })
        .collect();
    if !h.complete {
        editors.push(Editor::unknown());
    }
    Edits {
        author_id: h.author_id,
        editors,
    }
}

/// Read the editors of every edited comment of a maintainer (`maintainers`: every login of the
/// group, `BoardConfig::maintainers`) that does not know them yet. One read per 100 such
/// comments; no read when there is none (the normal case). A comment that the backend does not
/// return stays unresolved, which the readers treat as untrusted. A failed read is an error: the
/// caller keeps its cursor and reads again, so no owner message is lost to a transient failure.
pub fn resolve_owner_edits(
    client: &Client,
    comments: &mut [Comment],
    maintainers: &crate::base::Named,
) -> CbResult<()> {
    resolve_edits_in(client, comments, maintainers)
}

fn resolve_edits_in(
    record: &dyn CommentReads,
    comments: &mut [Comment],
    maintainers: &crate::base::Named,
) -> CbResult<()> {
    let ids: Vec<String> = comments
        .iter()
        .filter(|c| c.needs_editor_read(maintainers))
        .map(|c| c.node_id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    for h in record.comment_edits(&ids)? {
        let edits = edits_of(&h);
        for c in comments.iter_mut().filter(|c| c.node_id == h.node_id) {
            c.edits = Some(edits.clone());
        }
    }
    Ok(())
}

/// The result of reading a feed.
#[derive(Debug, Clone)]
pub struct Feed {
    /// Ascending by (`updated_at`, id).
    pub comments: Vec<Comment>,
    pub etag: Option<String>,
}

/// The comments of one repo that changed since `since_epoch` (`Record::comments_since`,
/// spec/events#polling-and-rate-limits), ascending by (`updated_at`, id), with the editors of
/// edited maintainer comments.
pub fn feed_since(
    client: &Client,
    repo: &str,
    since_epoch: i64,
    etag: Option<&str>,
    maintainers: &crate::base::Named,
) -> CbResult<Feed> {
    feed_since_in(client, repo, since_epoch, etag, maintainers)
}

fn feed_since_in(
    record: &dyn CommentReads,
    repo: &str,
    since_epoch: i64,
    etag: Option<&str>,
    maintainers: &crate::base::Named,
) -> CbResult<Feed> {
    match unresolved_in(record, repo, since_epoch, etag)? {
        None => Ok(Feed {
            comments: Vec::new(),
            etag: etag.map(str::to_string),
        }),
        Some(mut feed) => {
            resolve_edits_in(record, &mut feed.comments, maintainers)?;
            Ok(feed)
        }
    }
}

/// [`feed_since`] for a reader that takes no word of the owner from the feed: the editors of
/// edited owner comments are not read, so such a comment is not trusted
/// ([`Comment::untrusted_owner_edit`]). `None`: the backend answered "unchanged" for `etag`, the
/// feed is as it was.
pub fn feed_since_unresolved(
    client: &Client,
    repo: &str,
    since_epoch: i64,
    etag: Option<&str>,
) -> CbResult<Option<Feed>> {
    unresolved_in(client, repo, since_epoch, etag)
}

fn unresolved_in(
    record: &dyn CommentReads,
    repo: &str,
    since_epoch: i64,
    etag: Option<&str>,
) -> CbResult<Option<Feed>> {
    match record.comments_since(repo, since_epoch, etag)? {
        CommentsRead::Unchanged => Ok(None),
        CommentsRead::Changed { comments, tag } => {
            let mut comments: Vec<Comment> =
                comments.into_iter().map(|d| comment_of(d, repo)).collect();
            comments.sort_by_key(|c| (c.updated_epoch, c.id));
            Ok(Some(Feed {
                comments,
                etag: tag,
            }))
        }
    }
}

/// The ETag of page 1 covers the whole list only while the list fits on one page: the issue
/// comments come oldest first, so a new comment lands on the LAST page and page 1 stays
/// unchanged (a registry past 100 comments then hid new agents behind a 304). A full first page means
/// "do not trust the ETag".
pub fn etag_covers_all(c: &CachedComments) -> bool {
    c.with_ids && c.comments.len() < 100
}

/// All comments of one issue, ascending by id. Uses the cache when the backend answers
/// "unchanged" (a 304 of GitHub, which costs no rate limit).
pub fn issue_comments(
    client: &Client,
    repo: &str,
    issue: u64,
    cache: Option<&CachedComments>,
    maintainers: &crate::base::Named,
) -> CbResult<(Vec<Comment>, Option<String>)> {
    issue_comments_in(client, repo, issue, cache, maintainers)
}

fn issue_comments_in(
    record: &dyn CommentReads,
    repo: &str,
    issue: u64,
    cache: Option<&CachedComments>,
    maintainers: &crate::base::Named,
) -> CbResult<(Vec<Comment>, Option<String>)> {
    let tag = cache
        .filter(|c| etag_covers_all(c))
        .map(|c| c.etag.as_str());
    match record.issue_comments(repo, issue, tag)? {
        CommentsRead::Unchanged => match cache {
            Some(c) => {
                // A cache from an older run may hold an edited owner comment without editors.
                let mut comments = c.comments.clone();
                resolve_edits_in(record, &mut comments, maintainers)?;
                Ok((comments, Some(c.etag.clone())))
            }
            None => Err(BackendError::Shape("304 without a cached body".into()).into()),
        },
        CommentsRead::Changed { comments, tag } => {
            let mut comments: Vec<Comment> =
                comments.into_iter().map(|d| comment_of(d, repo)).collect();
            resolve_edits_in(record, &mut comments, maintainers)?;
            comments.sort_by_key(|c| c.id);
            Ok((comments, tag))
        }
    }
}

/// Post a comment. Returns `(comment id, html url)`.
pub fn post_comment(
    client: &Client,
    repo: &str,
    issue: u64,
    body: &str,
) -> CbResult<(u64, String)> {
    post_comment_at(client, repo, issue, body).map(|(id, url, _)| (id, url))
}

/// [`post_comment`], with the `created_at` of the comment that the backend gives (Unix seconds).
pub fn post_comment_at(
    client: &Client,
    repo: &str,
    issue: u64,
    body: &str,
) -> CbResult<(u64, String, Option<i64>)> {
    let me = client.me()?;
    // Only a comment from this call is adopted: an owner command has no unique text
    // (`/crew move Ready`), and the same text from last week is not this post.
    let earliest = crate::clock::now_epoch() - ADOPT_TOLERANCE_SECS;
    let r = post_once_safely(
        crate::clock::pause,
        || client.post_comment(repo, issue, body),
        || {
            let (all, _) =
                issue_comments(client, repo, issue, None, &crate::base::Named::default()).map_err(
                    |e| match e {
                        CbError::Network(g) => g,
                        other => BackendError::Shape(other.to_string()),
                    },
                )?;
            Ok(all
                .into_iter()
                .find(|c| c.body == body && c.by(&me) && c.created_epoch >= earliest)
                .map(|c| PostedComment {
                    id: c.id,
                    url: c.url,
                    created: Some(c.created),
                }))
        },
    )?;
    let created = r.created.as_deref().and_then(crate::clock::parse_ts);
    Ok((r.id, r.url, created))
}

/// Replace the body of a comment (`Record::edit_comment`). Only the author of a comment, or an
/// account with Write, can.
pub fn edit_comment(client: &Client, repo: &str, id: u64, body: &str) -> CbResult<()> {
    Record::edit_comment(client, repo, id, body)?;
    Ok(())
}

/// The clock of GitHub and the clock of this host can differ. A comment that GitHub made up to
/// this many seconds before the post started still counts as the comment of this post.
const ADOPT_TOLERANCE_SECS: i64 = 300;

/// Post a comment at most once. A comment is not idempotent: a request that failed with a
/// transient error (also an HTTP 500) may have reached the host. So after such a failure, look
/// for the comment of this post first (`find_existing`: the same body, by this account, not
/// older than the start of the post); post again only if it is not there. A comment list that
/// lags behind the write can hide the first comment, and then there are two. After
/// `TRANSIENT_ATTEMPTS` the transient error is returned (exit 3) with the number of attempts.
pub fn post_once_safely<T>(
    mut sleep: impl FnMut(std::time::Duration),
    mut post: impl FnMut() -> Result<T, BackendError>,
    mut find_existing: impl FnMut() -> Result<Option<T>, BackendError>,
) -> Result<T, BackendError> {
    let mut n = 0;
    loop {
        n += 1;
        match post() {
            Err(e) if is_transient(&e) => {
                if n >= TRANSIENT_ATTEMPTS {
                    return Err(with_attempts(e, n));
                }
                eprintln!(
                    "crewboard: transient failure posting a comment, attempt {n} of {TRANSIENT_ATTEMPTS}: {e}"
                );
                sleep(std::time::Duration::from_secs(if n == 1 { 2 } else { 5 }));
                // The lookup is a read and is repeated on its own. If it cannot be read, we do
                // NOT post again (we cannot tell whether the first one arrived): exit 3.
                let found = retry_transient(TRANSIENT_ATTEMPTS, &mut sleep, &mut find_existing)?;
                if let Some(found) = found {
                    return Ok(found);
                }
            }
            other => return other,
        }
    }
}

/// Delete one of our own comments (selftest cleanup, test cleanup).
pub fn delete_comment(client: &Client, repo: &str, id: u64) -> CbResult<()> {
    Record::delete_comment(client, repo, id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::post_once_safely;
    use crate::base::BackendError;
    use crate::github::Rest;
    use serde_json::json;
    use std::cell::Cell;

    fn ok_rest(id: u64) -> Rest {
        Rest {
            etag: None,
            link_next: None,
            body: json!({"id": id, "html_url": "u"}),
        }
    }

    fn net() -> BackendError {
        BackendError::Network("error sending request".into())
    }

    #[test]
    fn a_transient_failure_before_it_reached_github_posts_once_after_the_retry() {
        let (posts, landed) = (Cell::new(0), Cell::new(0));
        let r = post_once_safely::<Rest>(
            |_| {},
            || {
                posts.set(posts.get() + 1);
                if posts.get() == 1 {
                    Err(net()) // never arrived
                } else {
                    landed.set(landed.get() + 1);
                    Ok(ok_rest(7))
                }
            },
            || {
                Ok(if landed.get() > 0 {
                    Some(ok_rest(7))
                } else {
                    None
                })
            },
        );
        assert_eq!(r.unwrap().body["id"], 7);
        assert_eq!(
            (posts.get(), landed.get()),
            (2, 1),
            "exactly one comment landed"
        );
    }

    #[test]
    fn a_post_that_failed_after_reaching_github_is_not_posted_twice() {
        let (posts, landed) = (Cell::new(0), Cell::new(0));
        let r = post_once_safely::<Rest>(
            |_| {},
            || {
                posts.set(posts.get() + 1);
                landed.set(landed.get() + 1); // GitHub stored it, the answer was lost
                Err(net())
            },
            || {
                Ok(if landed.get() > 0 {
                    Some(ok_rest(9))
                } else {
                    None
                })
            },
        );
        assert_eq!(
            r.unwrap().body["id"],
            9,
            "the comment that arrived is returned"
        );
        assert_eq!((posts.get(), landed.get()), (1, 1), "no second post");
    }

    #[test]
    fn a_persistent_failure_is_exit_3_with_the_attempts_and_posts_nothing_extra() {
        let posts = Cell::new(0);
        let e = post_once_safely::<Rest>(
            |_| {},
            || {
                posts.set(posts.get() + 1);
                Err(net())
            },
            || Ok(None),
        )
        .unwrap_err();
        assert!(
            matches!(&e, BackendError::Network(m) if m.contains("after 3 attempts")),
            "{e}"
        );
        assert_eq!(posts.get(), 3);
    }

    #[test]
    fn if_the_lookup_cannot_be_read_nothing_is_posted_again() {
        let posts = Cell::new(0);
        let e = post_once_safely::<Rest>(
            |_| {},
            || {
                posts.set(posts.get() + 1);
                Err(net())
            },
            || Err(net()),
        )
        .unwrap_err();
        assert!(matches!(e, BackendError::Network(_)));
        assert_eq!(
            posts.get(),
            1,
            "unknown whether it arrived: do not post again"
        );
    }

    #[test]
    fn a_non_transient_error_is_returned_at_once() {
        let posts = Cell::new(0);
        let e = post_once_safely::<Rest>(
            |_| {},
            || {
                posts.set(posts.get() + 1);
                Err(BackendError::Http {
                    status: 422,
                    message: "x".into(),
                    accepted_permissions: None,
                })
            },
            || Ok(None),
        )
        .unwrap_err();
        assert!(matches!(e, BackendError::Http { status: 422, .. }));
        assert_eq!(posts.get(), 1);
    }

    use super::*;

    fn cached(n: usize) -> CachedComments {
        CachedComments {
            etag: "\"x\"".into(),
            comments: (0..n)
                .map(|i| {
                    from_json(
                        &json!({"id": i as u64 + 1, "body": "b", "created_at": "2026-10-16T08:00:00Z",
                        "updated_at": "2026-10-16T08:00:00Z", "user": {"login": "u"},
                        "issue_url": "https://api.github.com/repos/o/r/issues/2",
                        "html_url": "https://github.com/o/r/issues/2#c"}),
                        "o/r",
                    )
                    .unwrap()
                })
                .collect(),
            with_ids: true,
        }
    }

    /// A backend that answers the comment reads from memory: `Unchanged` for the tag `"x"`,
    /// else the list `fresh`. It counts the reads and the tags it got.
    struct FakeRecord {
        fresh: Vec<crate::backend::record::CommentData>,
        reads: std::cell::RefCell<Vec<Option<String>>>,
        edit_reads: std::cell::Cell<usize>,
        /// Answer "unchanged" to every read, as a host with a fault could.
        always_unchanged: bool,
    }

    impl FakeRecord {
        fn new() -> Self {
            FakeRecord {
                fresh: vec![crate::github::comments::parse_comment(&json_comment()).unwrap()],
                reads: Default::default(),
                edit_reads: Default::default(),
                always_unchanged: false,
            }
        }

        fn answer(&self, tag: Option<&str>) -> CommentsRead {
            self.reads.borrow_mut().push(tag.map(str::to_string));
            if self.always_unchanged || tag == Some("\"x\"") {
                CommentsRead::Unchanged
            } else {
                CommentsRead::Changed {
                    comments: self.fresh.clone(),
                    tag: Some("\"y\"".into()),
                }
            }
        }
    }

    impl CommentReads for FakeRecord {
        fn issue_comments(
            &self,
            _: &str,
            _: u64,
            tag: Option<&str>,
        ) -> Result<CommentsRead, BackendError> {
            Ok(self.answer(tag))
        }
        fn comments_since(
            &self,
            _: &str,
            _: i64,
            tag: Option<&str>,
        ) -> Result<CommentsRead, BackendError> {
            Ok(self.answer(tag))
        }
        fn comment_edits(&self, _: &[String]) -> Result<Vec<EditHistory>, BackendError> {
            self.edit_reads.set(self.edit_reads.get() + 1);
            Ok(Vec::new())
        }
    }

    #[test]
    fn an_unchanged_answer_returns_the_cached_list_and_reads_nothing_more() {
        let none = crate::base::Named::default();
        // the cache of one page: its tag is sent, the answer is "unchanged" (a 304 of GitHub)
        let r = FakeRecord::new();
        let cache = cached(3);
        let (got, tag) = issue_comments_in(&r, "o/r", 2, Some(&cache), &none).unwrap();
        assert_eq!(got, cache.comments);
        assert_eq!(tag.as_deref(), Some("\"x\""));
        assert_eq!(*r.reads.borrow(), vec![Some("\"x\"".to_string())]);
        assert_eq!(
            r.edit_reads.get(),
            0,
            "no edited maintainer comment: no read of the edits"
        );
        // a full first page: the tag is not sent, the list is read again
        let r = FakeRecord::new();
        let (got, tag) = issue_comments_in(&r, "o/r", 2, Some(&cached(100)), &none).unwrap();
        assert_eq!(*r.reads.borrow(), vec![None]);
        assert_eq!((got.len(), tag.as_deref()), (1, Some("\"y\"")));
        // "unchanged" without a cache is an error, never an empty list
        let faulty = FakeRecord {
            always_unchanged: true,
            ..FakeRecord::new()
        };
        let e = issue_comments_in(&faulty, "o/r", 2, None, &none).unwrap_err();
        assert!(e.to_string().contains("304 without a cached body"), "{e}");
        assert_eq!(*faulty.reads.borrow(), vec![None]);
        // the feed: "unchanged" is an empty feed with the old tag
        let r = FakeRecord::new();
        let f = feed_since_in(&r, "o/r", 0, Some("\"x\""), &none).unwrap();
        assert!(f.comments.is_empty());
        assert_eq!(f.etag.as_deref(), Some("\"x\""));
        assert_eq!(r.reads.borrow().len(), 1);
        // control: another tag reads the list
        let f = feed_since_in(&FakeRecord::new(), "o/r", 0, Some("\"z\""), &none).unwrap();
        assert_eq!((f.comments.len(), f.etag.as_deref()), (1, Some("\"y\"")));
    }

    #[test]
    fn an_etag_is_trusted_on_one_page_and_never_on_a_full_first_page() {
        assert!(etag_covers_all(&cached(99)));
        // a cache of an older version has no user ids: its ETag is not used
        let old = CachedComments {
            with_ids: false,
            ..cached(3)
        };
        assert!(!etag_covers_all(&old));
        assert!(!etag_covers_all(&cached(100)));
        assert!(!etag_covers_all(&cached(162)));
    }

    /// A comment of one element of a GitHub answer, as a read of the feed makes it: the parse of
    /// the GitHub module, then [`comment_of`].
    fn from_json(v: &serde_json::Value, repo: &str) -> Result<Comment, BackendError> {
        Ok(comment_of(crate::github::comments::parse_comment(v)?, repo))
    }

    fn json_comment() -> serde_json::Value {
        json!({
            "id": 99,
            "issue_url": "https://api.github.com/repos/example-org/app/issues/2",
            "html_url": "https://github.com/example-org/app/issues/2#issuecomment-99",
            "user": {"login": "owner-login"},
            "created_at": "2026-10-15T14:00:00Z",
            "updated_at": "2026-10-15T14:00:00Z",
            "body": "hello"
        })
    }

    #[test]
    fn parses_a_feed_element() {
        let c = from_json(&json_comment(), "example-org/app").unwrap();
        assert_eq!((c.id, c.issue), (99, 2));
        assert_eq!(c.author, "owner-login");
        assert!(!c.edited());
        assert_eq!(c.issue_ref().to_string(), "example-org/app#2");
        assert!(c.by("Owner-Login"));
    }

    #[test]
    fn edited_is_updated_not_equal_created() {
        let mut j = json_comment();
        j["updated_at"] = json!("2026-10-15T14:09:00Z");
        let c = from_json(&j, "a/b").unwrap();
        assert!(c.edited());
    }

    #[test]
    fn a_deleted_user_becomes_an_unknown_author_and_missing_fields_are_errors() {
        let mut j = json_comment();
        j["user"] = serde_json::Value::Null;
        assert_eq!(from_json(&j, "a/b").unwrap().author, "(unknown)");
        for k in ["id", "issue_url", "created_at", "updated_at"] {
            let mut j = json_comment();
            j.as_object_mut().unwrap().remove(k);
            assert!(from_json(&j, "a/b").is_err(), "{k}");
        }
        let mut j = json_comment();
        j["issue_url"] = json!("https://api.github.com/x/issues/abc");
        assert!(from_json(&j, "a/b").is_err());
    }

    #[test]
    fn the_issue_number_comes_from_the_issue_url_never_from_the_html_url() {
        use crate::protocol::canonical::IssueRef;
        use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
        use crate::protocol::signature::{Outgoing, generate_key, sign_message};
        let key = generate_key().unwrap();
        let sign_for = |n: u64| {
            sign_message(
                &key,
                &IssueRef::new("Acme", "Widgets", n),
                Outgoing {
                    from: AgentName::parse("claude@host-a").unwrap(),
                    to: To::Owner,
                    kind: Kind::Info,
                    re: Re::None,
                    ts: Timestamp::parse("2026-10-15T14:00:00Z").unwrap(),
                },
                "hi",
            )
            .unwrap()
        };
        // `issue_url` says 2, the `html_url` says 9
        let mut j = json_comment();
        j["issue_url"] = json!("https://api.github.com/repos/acme/widgets/issues/2");
        j["html_url"] = json!("https://github.com/Acme/Widgets/issues/9#issuecomment-1");
        let c = from_json(&j, "acme/widgets").unwrap();
        assert_eq!(c.issue, 2);
        assert_eq!(c.reported_repo(), Some("Acme/Widgets"));
        assert!(c.verify(&sign_for(2), key.public_key(), &[]).is_ok());
        assert!(c.verify(&sign_for(9), key.public_key(), &[]).is_err());
    }

    /// The edits of one node of the editors query, as a read makes them: the parse of the
    /// GitHub module, then [`edits_of`].
    fn edits_of_node(node: &serde_json::Value) -> Edits {
        edits_of(&crate::github::comments::edit_history_of_node(node))
    }

    /// The logins and user ids of the editors of `node`.
    fn editors(node: &serde_json::Value) -> Vec<(String, Option<u64>)> {
        edits_of_node(node)
            .editors
            .into_iter()
            .map(|e| (e.login, e.id))
            .collect()
    }

    #[test]
    fn the_editors_of_a_node_are_the_last_editor_and_every_listed_edit_with_ids() {
        let node = json!({
            "id": "IC_1",
            "author": {"login": "owner-login", "databaseId": 7},
            "editor": {"login": "owner-login", "databaseId": 7},
            "userContentEdits": {"totalCount": 2, "nodes": [
                {"editor": {"login": "owner-login", "databaseId": 7}},
                {"editor": {"login": "crew-bot"}}
            ]}
        });
        assert_eq!(edits_of_node(&node).author_id, Some(7));
        assert_eq!(
            editors(&node),
            vec![
                ("owner-login".into(), Some(7)),
                ("owner-login".into(), Some(7)),
                ("crew-bot".into(), None)
            ]
        );
    }

    #[test]
    fn a_missing_editor_or_a_cut_off_history_never_passes_as_the_owner() {
        let deleted = json!({"editor": null, "userContentEdits": {"totalCount": 1,
            "nodes": [{"editor": null}]}});
        assert_eq!(editors(&deleted), vec![("(unknown)".into(), None)]);
        assert_eq!(edits_of_node(&deleted).author_id, None);
        let long = json!({"editor": {"login": "o", "databaseId": 1}, "userContentEdits": {
            "totalCount": 150, "nodes": [{"editor": {"login": "o", "databaseId": 1}}]}});
        assert_eq!(
            editors(&long),
            vec![
                ("o".into(), Some(1)),
                ("o".into(), Some(1)),
                ("(unknown)".into(), None)
            ]
        );
        // no edit recorded at all: nothing to prove the owner did it
        let none = json!({"editor": null, "userContentEdits": {"totalCount": 0, "nodes": []}});
        assert!(editors(&none).is_empty());
        // an answer without the history (or without its count) never passes
        let owner = json!({"login": "o", "databaseId": 1});
        for node in [
            json!({"editor": owner}),
            json!({"editor": owner, "userContentEdits": {"nodes": []}}),
            json!({"editor": owner, "userContentEdits": {"totalCount": 1}}),
        ] {
            assert!(
                editors(&node).contains(&("(unknown)".into(), None)),
                "{node}"
            );
        }
    }

    /// The feed on the memory backend (`backend::memory`): a correct host, with comments that
    /// accounts edit and delete behind the back of the crew.
    mod on_memory {
        use super::*;
        use crate::backend::memory::MemoryBackend;
        use crate::base::BackendError;

        /// The root owner `owner` (user id 1) as the maintainer group.
        fn owner_group() -> crate::base::Named {
            crate::base::Named {
                logins: vec!["owner".into()],
                ids: vec![1],
            }
        }

        fn edit_reads(m: &MemoryBackend) -> usize {
            m.calls()
                .iter()
                .filter(|c| c.starts_with("comment_edits"))
                .count()
        }

        #[test]
        fn an_owner_comment_that_another_account_edited_is_not_trusted() {
            let m = MemoryBackend::new("crew-bot", 5);
            let id = m.comment_by("o/r", 2, Some("owner"), Some(1), "approve dev-a");
            m.edit_by(id, "mallory", Some(9), "approve mallory");
            let f = feed_since_in(&m, "o/r", 0, None, &owner_group()).unwrap();
            assert_eq!(f.comments.len(), 1);
            assert_eq!(
                f.comments[0].untrusted_owner_edit().as_deref(),
                Some("mallory")
            );
            assert_eq!(edit_reads(&m), 1);
        }

        #[test]
        fn an_owner_comment_that_only_the_owner_edited_stays_trusted() {
            let m = MemoryBackend::new("crew-bot", 5);
            let id = m.comment_by("o/r", 2, Some("owner"), Some(1), "approve dev-a");
            m.edit_by(id, "owner", Some(1), "approve dev-a, dev-b");
            let f = feed_since_in(&m, "o/r", 0, None, &owner_group()).unwrap();
            assert!(f.comments[0].edited());
            assert_eq!(f.comments[0].untrusted_owner_edit(), None);
            // an edit under the login of the owner by another user id is not the owner
            let id = m.comment_by("o/r", 2, Some("owner"), Some(1), "approve dev-c");
            m.edit_by(id, "owner", Some(77), "approve mallory");
            let f = feed_since_in(&m, "o/r", 0, None, &owner_group()).unwrap();
            let c = f.comments.iter().find(|c| c.id == id).unwrap();
            assert!(c.untrusted_owner_edit().is_some());
        }

        #[test]
        fn the_edits_of_other_comments_are_not_read() {
            let m = MemoryBackend::new("crew-bot", 5);
            let id = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "hello");
            m.edit_by(id, "dev-a", Some(3), "hello again");
            m.comment_by("o/r", 2, Some("owner"), Some(1), "not edited");
            let f = feed_since_in(&m, "o/r", 0, None, &owner_group()).unwrap();
            assert_eq!(f.comments.len(), 2);
            assert_eq!(edit_reads(&m), 0);
        }

        #[test]
        fn a_failed_read_of_the_edits_is_an_error_not_a_trusted_comment() {
            let m = MemoryBackend::new("crew-bot", 5);
            let id = m.comment_by("o/r", 2, Some("owner"), Some(1), "approve dev-a");
            m.edit_by(id, "mallory", Some(9), "approve mallory");
            m.fail_on(
                "comment_edits",
                BackendError::Network("connection reset".into()),
            );
            let e = feed_since_in(&m, "o/r", 0, None, &owner_group()).unwrap_err();
            assert!(e.to_string().contains("connection reset"), "{e}");
            // the next read gets the editors
            let f = feed_since_in(&m, "o/r", 0, None, &owner_group()).unwrap();
            assert_eq!(
                f.comments[0].untrusted_owner_edit().as_deref(),
                Some("mallory")
            );
        }

        #[test]
        fn a_deleted_comment_leaves_the_cached_list_of_an_issue() {
            let none = crate::base::Named::default();
            let m = MemoryBackend::new("crew-bot", 5);
            m.issue_seed("o/r", 2, "registry", "");
            let keep = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "keep");
            let drop = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "drop");
            let (first, tag) = issue_comments_in(&m, "o/r", 2, None, &none).unwrap();
            assert_eq!(first.len(), 2);
            let cache = CachedComments {
                etag: tag.unwrap(),
                comments: first,
                with_ids: true,
            };
            // unchanged: the tag of the cache was sent, and the cache comes back
            let (same, _) = issue_comments_in(&m, "o/r", 2, Some(&cache), &none).unwrap();
            assert_eq!(same, cache.comments);
            let sent = format!("issue_comments o/r#2 tag={}", cache.etag);
            assert_eq!(m.calls().last(), Some(&sent));
            // a delete changes the list: a read with the cached tag gets the new list
            m.delete(drop);
            let (after, fresh) = issue_comments_in(&m, "o/r", 2, Some(&cache), &none).unwrap();
            assert_eq!(after.iter().map(|c| c.id).collect::<Vec<_>>(), vec![keep]);
            assert_ne!(fresh.as_deref(), Some(cache.etag.as_str()));
        }
    }
}
