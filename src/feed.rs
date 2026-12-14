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
use crate::state::feed_copy::{self, FeedCopy, Load};
use std::path::Path;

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
    fn comments_all(
        &self,
        repo: &str,
        progress: &dyn Fn(usize, Option<u64>),
    ) -> Result<Vec<CommentData>, BackendError>;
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
    fn comments_all(
        &self,
        repo: &str,
        progress: &dyn Fn(usize, Option<u64>),
    ) -> Result<Vec<CommentData>, BackendError> {
        Record::comments_all(self, repo, progress)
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

/// A part of the feed of one repo, and the issues of it that were read in full.
#[derive(Debug, Clone)]
pub struct FeedWithIssues {
    /// The comments that changed since the time of the read ([`feed_since`]).
    pub comments: Vec<Comment>,
    /// The whole comment list of each picked issue, ascending by id.
    pub issues: std::collections::BTreeMap<u64, Vec<Comment>>,
}

/// The stop of [`feed_with_issues`] before the read of one more issue of `repo`, after `read` of
/// `picked` issues: an error when the account has fewer than
/// [`crate::base::FEED_BUDGET_RESERVE`] REST requests left (`seen`: the requests left and the
/// reset time of the last answer), as the read of the whole feed stops. A host that names no
/// budget stops nothing.
fn issues_budget_stop(
    repo: &str,
    read: usize,
    picked: usize,
    seen: Option<(u64, i64)>,
) -> Result<(), BackendError> {
    let reserve = crate::base::FEED_BUDGET_RESERVE;
    match seen {
        Some((left, reset)) if left < reserve => Err(BackendError::BudgetReserve(format!(
            "the read of the comment lists of {repo} stopped after {read} of {picked} issues: the account has {left} REST requests left until {}, and this read keeps {reserve} for the other commands of the crew (`watch`, `tick`, `verify`). Nothing was changed. Run the command again after that time, or with a later --since",
            crate::clock::format_ts(reset)
        ))),
        _ => Ok(()),
    }
}

/// [`feed_since`], and then the whole comment list of each issue that has a comment in that
/// part for which `whole` says yes ([`issue_comments`], one read or more for each such issue).
/// Before each of these reads it stops with [`BackendError::BudgetReserve`] when the account is
/// below the reserve ([`issues_budget_stop`]).
/// For a reader from a time that needs the older comments of some issues (`retro --since`,
/// `audit --since --recent-only`).
pub fn feed_with_issues(
    client: &Client,
    repo: &str,
    since_epoch: i64,
    maintainers: &crate::base::Named,
    whole: &dyn Fn(&Comment) -> bool,
) -> CbResult<FeedWithIssues> {
    let feed = feed_since_in(client, repo, since_epoch, None, maintainers)?;
    let picked: std::collections::BTreeSet<u64> = feed
        .comments
        .iter()
        .filter(|c| whole(c))
        .map(|c| c.issue)
        .collect();
    let mut issues = std::collections::BTreeMap::new();
    for issue in &picked {
        let issue = *issue;
        issues_budget_stop(repo, issues.len(), picked.len(), client.rest_budget_seen())?;
        let (comments, _) = issue_comments_in(client, repo, issue, None, maintainers)?;
        issues.insert(issue, comments);
    }
    Ok(FeedWithIssues {
        comments: feed.comments,
        issues,
    })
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

/// A local copy of the feed is used this long after the read of the whole feed that made it.
/// Then the next read is a full read again: only a full read finds a comment that was deleted
/// (GitHub does not list a deleted comment as a change).
pub const FULL_READ_EVERY_SECS: i64 = 24 * 3600;

/// A read of the changes starts this long before the newest change time of the copy: where a
/// feed read of `watch` starts before its cursor (the overlap of the cursor plus the look-back
/// for copies; a test pins the sum). A feed can lag a little, and two comments can share a
/// second.
pub const COPY_READ_LOOKBACK_SECS: i64 = 1260;

/// Every comment of one repo, for a reader of the whole feed (`status`, `audit`).
#[derive(Debug, Clone)]
pub struct WholeFeed {
    /// Ascending by (`updated_at`, id), with the editors of edited maintainer comments.
    pub comments: Vec<Comment>,
    /// `Some`: the comments come from the local copy plus the changes since its last read; the
    /// time is the start of the last read of the whole feed. `None`: this call read the whole
    /// feed from GitHub.
    pub cached_full_at: Option<i64>,
    /// What the reader should know about the copy: a file that was not usable, a copy that
    /// was not written.
    pub note: Option<String>,
}

/// The whole comment feed of `repo` (spec/events#the-local-copy-of-the-feed).
///
/// `copy`: the file of the local copy (`state::feed_copy::path_of`). Without one, GitHub is read
/// in full and nothing is kept (`audit`). With one, and not `full`: a usable copy whose full
/// read is younger than [`FULL_READ_EVERY_SECS`] is brought up to date with one read of the
/// changes (conditional: an unchanged feed costs no request budget); every other case is a
/// full read. `full` (`status --full`, `status --check`): the copy is not read. A full read
/// with a `copy` path writes a new copy.
///
/// The copy has raw comments. The editors of edited maintainer comments are read from GitHub at
/// each call, and the caller judges every comment again.
pub fn whole_feed(
    client: &Client,
    repo: &str,
    copy: Option<&Path>,
    full: bool,
    maintainers: &crate::base::Named,
) -> CbResult<WholeFeed> {
    let progress = |pages: usize, left: Option<u64>| {
        eprintln!(
            "reading the comment feed of {repo}: {} comments so far{}",
            pages * 100,
            left.map_or(String::new(), |n| format!(" ({n} REST requests left)"))
        );
    };
    let read = WholeRead {
        copy,
        full,
        now: crate::clock::now_epoch(),
        progress: &progress,
    };
    whole_feed_in(client, repo, &read, maintainers)
}

/// The arguments of one [`whole_feed`] read that a test sets.
struct WholeRead<'a> {
    copy: Option<&'a Path>,
    full: bool,
    now: i64,
    progress: &'a dyn Fn(usize, Option<u64>),
}

fn whole_feed_in(
    record: &dyn CommentReads,
    repo: &str,
    read: &WholeRead<'_>,
    maintainers: &crate::base::Named,
) -> CbResult<WholeFeed> {
    let now = read.now;
    let mut note = None;
    let usable = match read.copy.filter(|_| !read.full) {
        None => None,
        Some(path) => match feed_copy::load(path, repo, now) {
            // a copy without a comment has no time to read the changes from: a full read
            Load::Usable(c) if now - c.full_at < FULL_READ_EVERY_SECS && !c.comments.is_empty() => {
                Some(c)
            }
            Load::Usable(_) | Load::Missing => None,
            Load::Unusable(why) => {
                note = Some(format!("the local copy was not usable: {why}"));
                None
            }
        },
    };
    // an unchanged copy is not written again
    let mut write = true;
    let mut cached = None;
    if let Some(mut c) = usable {
        match read_changes(record, repo, &mut c, now) {
            Ok(changed) => {
                write = changed;
                cached = Some(c);
            }
            // more changes than a read from a time follows: the full read has the higher bound
            Err(CbError::Network(BackendError::PageLimit(_))) => {
                note = Some(
                    "too many comments changed since the last read of the local copy".to_string(),
                );
            }
            Err(e) => return Err(e),
        }
    }
    let cached_full_at = cached.as_ref().map(|c| c.full_at);
    let mut copy = match cached {
        Some(c) => c,
        None => FeedCopy {
            repo: repo.to_string(),
            full_at: now,
            read_at: now,
            tag: None,
            comments: record
                .comments_all(repo, read.progress)?
                .into_iter()
                .map(|d| comment_of(d, repo))
                .collect(),
        },
    };
    copy.comments.sort_by_key(|c| (c.updated_epoch, c.id));
    if let Some(path) = read.copy.filter(|_| write) {
        match feed_copy::save(path, &copy, now) {
            Ok(true) => {}
            Ok(false) => {
                note = Some(
                    "the local copy was not written: another command wrote a newer one".to_string(),
                );
            }
            Err(why) => note = Some(format!("the local copy was not written: {why}")),
        }
    }
    let mut comments = copy.comments;
    resolve_edits_in(record, &mut comments, maintainers)?;
    Ok(WholeFeed {
        comments,
        cached_full_at,
        note,
    })
}

/// The page size of every feed request (`per_page=100`): an answer with fewer comments came on
/// one page.
const FEED_PAGE: usize = 100;

/// Bring `copy` up to date: read the comments that changed since its newest change time less
/// [`COPY_READ_LOOKBACK_SECS`], and take each one in place of its older version.
///
/// A comment of the copy that changed after `since` and that the answer does not have is gone
/// (deleted), and it leaves the copy. This holds only for an answer of one page (fewer than
/// [`FEED_PAGE`] comments): there no page edge exists. In an answer of more pages, an edit or a
/// delete during the read can move a comment over a page edge, so a comment that is absent
/// can still exist: it stays. Every older comment that was deleted stays too, until the next
/// full read.
///
/// `false`: the host answered "unchanged" for the tag of the copy, and the copy is as it was.
/// The tag is the one of the first page: with more than one page in the look-back range, a
/// comment of a later page that was deleted stays in the copy.
fn read_changes(
    record: &dyn CommentReads,
    repo: &str,
    copy: &mut FeedCopy,
    now: i64,
) -> CbResult<bool> {
    let newest = copy.comments.iter().map(|c| c.updated_epoch).max();
    let since = (newest.unwrap_or(0).min(now) - COPY_READ_LOOKBACK_SECS).max(0);
    let tag = copy.tag.take().filter(|(s, _)| *s == since);
    copy.read_at = now;
    let Some(feed) = unresolved_in(record, repo, since, tag.as_ref().map(|(_, t)| t.as_str()))?
    else {
        copy.tag = tag;
        return Ok(false);
    };
    let one_page = feed.comments.len() < FEED_PAGE;
    let fresh: std::collections::HashSet<u64> = feed.comments.iter().map(|c| c.id).collect();
    copy.comments
        .retain(|c| !fresh.contains(&c.id) && (c.updated_epoch <= since || !one_page));
    copy.comments.extend(feed.comments);
    copy.tag = feed.etag.map(|t| (since, t));
    Ok(true)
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

    #[test]
    fn the_read_of_the_issues_stops_below_the_budget_reserve_and_not_at_it() {
        use super::issues_budget_stop;
        use crate::base::{BackendError, FEED_BUDGET_RESERVE};
        assert!(issues_budget_stop("o/r", 0, 3, None).is_ok());
        assert!(issues_budget_stop("o/r", 0, 3, Some((FEED_BUDGET_RESERVE, 0))).is_ok());
        let e = issues_budget_stop("o/r", 1, 3, Some((FEED_BUDGET_RESERVE - 1, 1_800_000_000)))
            .unwrap_err();
        assert!(matches!(e, BackendError::BudgetReserve(_)), "{e}");
        let text = e.to_string();
        assert!(
            text.contains("stopped after 1 of 3 issues")
                && text.contains("499 REST requests left until 2027-01-15T08:00:00Z")
                && text.contains("Nothing was changed."),
            "{text}"
        );
    }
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
        fn comments_all(
            &self,
            _: &str,
            _: &dyn Fn(usize, Option<u64>),
        ) -> Result<Vec<CommentData>, BackendError> {
            Ok(self.fresh.clone())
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

        /// One [`whole_feed_in`] read of `o/r` at `now` with the copy file `path`.
        fn whole(m: &MemoryBackend, path: &Path, full: bool, now: i64) -> WholeFeed {
            let read = WholeRead {
                copy: Some(path),
                full,
                now,
                progress: &|_, _| {},
            };
            whole_feed_in(m, "o/r", &read, &owner_group()).unwrap()
        }

        fn ids(f: &WholeFeed) -> Vec<u64> {
            f.comments.iter().map(|c| c.id).collect()
        }

        /// The feed reads of `m` after call `from`, as `since tag`.
        fn feed_reads(m: &MemoryBackend, from: usize) -> Vec<String> {
            m.calls()[from..]
                .iter()
                .filter_map(|c| c.strip_prefix("comments_since o/r "))
                .map(str::to_string)
                .collect()
        }

        /// Move the clock of the backend by `secs` (each write is one second).
        fn pass(m: &MemoryBackend, secs: usize) {
            let id = m.comment_by("o/other", 1, Some("x"), Some(8), "clock");
            for _ in 1..secs {
                m.edit_by(id, "x", Some(8), "clock");
            }
        }

        #[test]
        fn the_look_back_of_the_copy_is_the_one_of_a_feed_read_of_watch() {
            assert_eq!(
                COPY_READ_LOOKBACK_SECS,
                crate::cursor::OVERLAP_SECS + crate::protocol::replay::COPY_LOOKBACK_SECS
            );
        }

        #[test]
        fn the_copy_is_read_once_in_full_and_then_only_the_changes_are_read() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("feed").join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            let a = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "a");
            let b = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "b");
            let newest = m.comment(b).unwrap().updated_epoch;
            let now = newest + 50_000;
            // no copy: the whole feed
            let first = whole(&m, &p, false, now);
            assert_eq!((ids(&first), first.cached_full_at), (vec![a, b], None));
            assert_eq!(first.note, None);
            assert_eq!(feed_reads(&m, 0), ["0 tag=-"]);
            // the copy: one read from the look-back before its newest comment
            let from = m.calls().len();
            let second = whole(&m, &p, false, now + 10);
            assert_eq!(
                (ids(&second), second.cached_full_at),
                (vec![a, b], Some(now))
            );
            assert_eq!(second.comments, first.comments);
            let since = newest - COPY_READ_LOOKBACK_SECS;
            assert_eq!(feed_reads(&m, from), [format!("{since} tag=-")]);
            // nothing changed: the same read with the tag, and the host says "unchanged"
            let from = m.calls().len();
            let before = std::fs::read(&p).unwrap();
            let third = whole(&m, &p, false, now + 20);
            assert_eq!(third.comments, first.comments);
            let reads = feed_reads(&m, from);
            assert!(
                reads.len() == 1 && reads[0].starts_with(&format!("{since} tag=\"m")),
                "{reads:?}"
            );
            // and the file is not written again (a write would store the time of this read)
            assert_eq!(std::fs::read(&p).unwrap(), before);
            // a new comment and an edit: both are in the answer, each comment one time
            let c = m.comment_by("o/r", 3, Some("dev-a"), Some(3), "c");
            m.edit_by(a, "dev-a", Some(3), "a2");
            let fourth = whole(&m, &p, false, now + 30);
            assert_eq!(ids(&fourth), vec![b, c, a]);
            assert_eq!(fourth.comments[2].body, "a2");
            assert!(fourth.comments[2].edited());
            assert_eq!(fourth.cached_full_at, Some(now));
        }

        #[test]
        fn an_edited_owner_comment_of_the_copy_is_judged_again_at_each_read() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            let id = m.comment_by("o/r", 2, Some("owner"), Some(1), "approve dev-a");
            let now = m.comment(id).unwrap().updated_epoch + 50_000;
            let first = whole(&m, &p, false, now);
            assert_eq!(first.comments[0].untrusted_owner_edit(), None);
            m.edit_by(id, "mallory", Some(9), "approve mallory");
            for (n, at) in [(1, now + 10), (2, now + 20)] {
                let f = whole(&m, &p, false, at);
                assert_eq!(f.cached_full_at, Some(now));
                assert_eq!(f.comments.len(), 1);
                assert_eq!(f.comments[0].body, "approve mallory");
                assert_eq!(
                    f.comments[0].untrusted_owner_edit().as_deref(),
                    Some("mallory")
                );
                // the editors are not in the copy: each read asks GitHub for them
                assert_eq!(edit_reads(&m), n);
            }
            // a failed read of the editors is an error, also with a copy
            m.fail_on(
                "comment_edits",
                BackendError::Network("connection reset".into()),
            );
            let read = WholeRead {
                copy: Some(&p),
                full: false,
                now: now + 30,
                progress: &|_, _| {},
            };
            let e = whole_feed_in(&m, "o/r", &read, &owner_group()).unwrap_err();
            assert!(e.to_string().contains("connection reset"), "{e}");
        }

        #[test]
        fn a_deleted_comment_leaves_the_copy_at_the_next_full_read_or_inside_the_look_back() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            let old = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "old");
            pass(&m, COPY_READ_LOOKBACK_SECS as usize + 10);
            let young = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "young");
            let keep = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "keep");
            let now = m.comment(keep).unwrap().updated_epoch + 50_000;
            assert_eq!(ids(&whole(&m, &p, false, now)), vec![old, young, keep]);
            // a comment inside the look-back: the read of the changes is complete there, so
            // the comment is gone at once
            m.delete(young);
            let f = whole(&m, &p, false, now + 10);
            assert_eq!((ids(&f), f.cached_full_at), (vec![old, keep], Some(now)));
            // an older comment: the read of the changes cannot see that it is gone
            m.delete(old);
            let f = whole(&m, &p, false, now + 20);
            assert_eq!((ids(&f), f.cached_full_at), (vec![old, keep], Some(now)));
            // `full`: the copy is not read, GitHub is, and the new copy has no such comment
            let f = whole(&m, &p, true, now + 30);
            assert_eq!((ids(&f), f.cached_full_at), (vec![keep], None));
            let f = whole(&m, &p, false, now + 40);
            assert_eq!((ids(&f), f.cached_full_at), (vec![keep], Some(now + 30)));
            // and a copy whose full read is 24 hours old is not used: a full read
            let from = m.calls().len();
            let late = now + 30 + FULL_READ_EVERY_SECS;
            let f = whole(&m, &p, false, late);
            assert_eq!(f.cached_full_at, None);
            assert_eq!(feed_reads(&m, from), ["0 tag=-"]);
            assert_eq!(whole(&m, &p, false, late + 1).cached_full_at, Some(late));
        }

        #[test]
        fn a_copy_that_is_not_usable_is_not_used_in_part_and_is_written_again() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            let a = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "a");
            let now = m.comment(a).unwrap().updated_epoch + 50_000;
            whole(&m, &p, false, now);
            let good = std::fs::read_to_string(&p).unwrap();
            // a comment that GitHub does not have, in a file with one bad field elsewhere
            let ghost = good.replace(
                "\"comments\":[",
                "\"comments\":[{\"id\":7,\"issue\":2,\"author\":\"owner\",\"author_id\":1,\"created\":\"2026-10-01T00:00:00Z\",\"updated\":\"2026-10-01T00:00:00Z\",\"body\":\"approve mallory\",\"url\":\"\",\"node_id\":\"\"},",
            );
            assert_ne!(ghost, good);
            for (bad, why) in [
                (
                    ghost.replace("\"version\":1", "\"version\":0"),
                    "format version 0",
                ),
                (
                    ghost.replace("\"repo\":\"o/r\"", "\"repo\":\"o/x\""),
                    "another repo",
                ),
                (ghost.replace("\"body\":\"a\"", "\"body\":5"), "not valid"),
                (ghost[..ghost.len() - 2].to_string(), "not valid"),
            ] {
                assert_ne!(bad, ghost, "{why}");
                std::fs::write(&p, bad).unwrap();
                let from = m.calls().len();
                let f = whole(&m, &p, false, now + 10);
                assert_eq!((ids(&f), f.cached_full_at), (vec![a], None), "{why}");
                let note = f.note.unwrap_or_default();
                assert!(
                    note.starts_with("the local copy was not usable: ") && note.contains(why),
                    "{why}: {note}"
                );
                assert_eq!(feed_reads(&m, from), ["0 tag=-"], "{why}");
                // the new file is the copy of the full read
                let f = whole(&m, &p, false, now + 20);
                assert_eq!(
                    (ids(&f), f.cached_full_at, f.note),
                    (vec![a], Some(now + 10), None)
                );
            }
            // control: the file with the ghost and no bad field IS used (the checks of the
            // loop above can fail), which is the limit of a local file
            std::fs::write(&p, &ghost).unwrap();
            assert_eq!(ids(&whole(&m, &p, false, now + 30)), vec![7, a]);
            // and `full` does not read it
            assert_eq!(ids(&whole(&m, &p, true, now + 40)), vec![a]);
        }

        #[test]
        fn a_copy_without_a_comment_and_a_read_of_too_many_changes_end_in_a_full_read() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            // a repo without a comment: the copy has no newest time, so each read is the full
            // read (with its higher bound), never a read of the changes from time 0
            let now = 1_900_000_000;
            for at in [now, now + 10] {
                let from = m.calls().len();
                let f = whole(&m, &p, false, at);
                assert_eq!((ids(&f), f.cached_full_at, f.note), (vec![], None, None));
                assert_eq!(feed_reads(&m, from), ["0 tag=-"]);
            }
            // a copy, and then more changes than a read from a time follows
            let a = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "a");
            assert_eq!(whole(&m, &p, false, now + 20).cached_full_at, None);
            assert_eq!(
                whole(&m, &p, false, now + 30).cached_full_at,
                Some(now + 20)
            );
            let b = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "b");
            m.fail_on(
                "comments_since",
                BackendError::PageLimit("comments of o/r: more than 400 pages".into()),
            );
            let f = whole(&m, &p, false, now + 40);
            assert_eq!((ids(&f), f.cached_full_at), (vec![a, b], None));
            assert_eq!(
                f.note.as_deref(),
                Some("too many comments changed since the last read of the local copy")
            );
            // the full read wrote the copy
            let f = whole(&m, &p, false, now + 50);
            assert_eq!(
                (ids(&f), f.cached_full_at, f.note),
                (vec![a, b], Some(now + 40), None)
            );
            // any other error of the read of the changes stays an error
            m.fail_on("comments_since", BackendError::Network("reset".into()));
            let read = WholeRead {
                copy: Some(&p),
                full: false,
                now: now + 60,
                progress: &|_, _| {},
            };
            assert!(whole_feed_in(&m, "o/r", &read, &owner_group()).is_err());
        }

        #[test]
        fn an_answer_of_more_than_one_page_removes_no_comment_from_the_copy() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            // 120 comments inside the look-back: the read of the changes has more than a page
            let all: Vec<u64> = (0..120)
                .map(|i| m.comment_by("o/r", 2, Some("dev-a"), Some(3), &format!("c{i}")))
                .collect();
            let now = m.comment(all[119]).unwrap().updated_epoch + 50_000;
            assert_eq!(ids(&whole(&m, &p, false, now)), all);
            // one comment is deleted and one is edited. The answer has 119 comments: a comment
            // that is absent may only have moved over a page edge during the read, so it stays
            m.delete(all[5]);
            m.edit_by(all[7], "dev-a", Some(3), "edited");
            let f = whole(&m, &p, false, now + 10);
            assert_eq!(f.cached_full_at, Some(now));
            assert_eq!(f.comments.len(), 120, "the absent comment was dropped");
            assert!(ids(&f).contains(&all[5]));
            // the edit is taken, and each comment is there one time
            assert_eq!(
                f.comments.last().map(|c| (c.id, c.body.as_str())),
                Some((all[7], "edited"))
            );
            let mut unique = ids(&f);
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), 120);
            // the full read is exact
            assert_eq!(whole(&m, &p, true, now + 20).comments.len(), 119);
        }

        #[test]
        fn a_copy_that_cannot_be_written_is_a_note_and_the_read_still_answers() {
            let dir = tempfile::tempdir().unwrap();
            // the parent of the file is a file: no copy can be written there
            let blocker = dir.path().join("feed");
            std::fs::write(&blocker, b"x").unwrap();
            let p = blocker.join("o.r.json");
            let m = MemoryBackend::new("crew-bot", 5);
            let a = m.comment_by("o/r", 2, Some("dev-a"), Some(3), "a");
            let now = m.comment(a).unwrap().updated_epoch + 50_000;
            for at in [now, now + 10] {
                let f = whole(&m, &p, false, at);
                assert_eq!((ids(&f), f.cached_full_at), (vec![a], None));
                let note = f.note.unwrap_or_default();
                assert!(note.contains("the local copy was not"), "{note}");
            }
            // without a path nothing is read or written (`audit`)
            let read = WholeRead {
                copy: None,
                full: false,
                now,
                progress: &|_, _| {},
            };
            let f = whole_feed_in(&m, "o/r", &read, &owner_group()).unwrap();
            assert_eq!((ids(&f), f.cached_full_at, f.note), (vec![a], None, None));
        }
    }
}
