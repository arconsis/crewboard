//! Comments on GitHub: the calls behind the comment methods of [`crate::backend::record::Record`].
//! The comments of one issue and the comment feed of a repo (both conditional on an ETag), the
//! editors of comments (GraphQL), and post, edit and delete of a comment.

use super::paging::{MAX_PAGES, paged_from};
use super::{BackendError, Client, Conditional, Rest};
use crate::backend::record::{CommentData, CommentsRead, EditHistory, EditorData, PostedComment};
use crate::base::{FEED_BUDGET_RESERVE, FEED_FULL_MAX_PAGES, FEED_MAX_PAGES};
use crate::clock::{format_ts, parse_ts};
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

/// The path of the comment feed of `repo` from `since_epoch`, in `direction` (`asc`, `desc`).
fn feed_path(repo: &str, since_epoch: i64, direction: &str) -> String {
    format!(
        "repos/{repo}/issues/comments?since={}&sort=updated&direction={direction}&per_page=100",
        format_ts(since_epoch)
    )
}

/// `GET /repos/{r}/issues/comments?since=&sort=updated` for one repo
/// (spec/events#polling-and-rate-limits).
///
/// The list is read newest first, so a new comment always lands on page 1 and the ETag of
/// page 1 changes (an ascending list would put it on the last page, behind an unchanged
/// page 1).
///
/// A feed of more than [`MAX_PAGES`] pages is not an error: the pages that were read hold the
/// newest comments, and the older ones are read oldest first in windows ([`older_comments`]).
/// So a repo that is old does not stop a reader. The answer has each comment one time.
pub(crate) fn comments_since(
    client: &Client,
    repo: &str,
    since_epoch: i64,
    tag: Option<&str>,
) -> Result<CommentsRead, BackendError> {
    feed_read(client, repo, since_epoch, tag, FEED_MAX_PAGES, &|_| Ok(()))
}

/// Every comment of `repo`, newest change first, each comment one time: the read of
/// [`comments_since`] from time 0 with the bound [`FEED_FULL_MAX_PAGES`]. `progress` gets the
/// number of pages read so far and the REST requests that the account has left (as the last
/// answer said; no request is made for it), one call for each [`MAX_PAGES`] pages. At each such
/// step the read stops with [`BackendError::BudgetReserve`] when fewer than
/// [`FEED_BUDGET_RESERVE`] requests are left.
pub(crate) fn comments_all(
    client: &Client,
    repo: &str,
    progress: &dyn Fn(usize, Option<u64>),
) -> Result<Vec<CommentData>, BackendError> {
    let step = |pages: usize| {
        let seen = client.rest_budget_seen();
        progress(pages, seen.map(|(left, _)| left));
        budget_stop(repo, pages, seen)
    };
    match feed_read(client, repo, 0, None, FEED_FULL_MAX_PAGES, &step)? {
        CommentsRead::Changed { comments, .. } => Ok(comments),
        CommentsRead::Unchanged => Err(BackendError::Shape(format!(
            "comments feed of {repo}: `not modified` for a read without a tag"
        ))),
    }
}

/// The stop of the read of the whole feed of `repo` after `pages` pages: an error when the
/// account has fewer than [`FEED_BUDGET_RESERVE`] REST requests left (`seen`: the requests left
/// and the reset time of the last answer). A host that names no budget stops nothing.
fn budget_stop(repo: &str, pages: usize, seen: Option<(u64, i64)>) -> Result<(), BackendError> {
    match seen {
        Some((left, reset)) if left < FEED_BUDGET_RESERVE => {
            Err(BackendError::BudgetReserve(format!(
                "the read of the comment feed of {repo} stopped after {pages} pages: the account has {left} REST requests left until {}, and this read keeps {FEED_BUDGET_RESERVE} for the other commands of the crew (`watch`, `tick`, `verify`). Nothing was changed. Run the command again after that time",
                format_ts(reset)
            )))
        }
        _ => Ok(()),
    }
}

/// What a long feed read calls after each [`MAX_PAGES`] pages, with the pages read so far. An
/// error stops the read.
type Step<'a> = &'a dyn Fn(usize) -> Result<(), BackendError>;

/// The read of [`comments_since`], over at most `max_pages` pages in all.
fn feed_read(
    client: &Client,
    repo: &str,
    since_epoch: i64,
    tag: Option<&str>,
    max_pages: usize,
    progress: Step<'_>,
) -> Result<CommentsRead, BackendError> {
    let first = match client.get_conditional(&feed_path(repo, since_epoch, "desc"), tag)? {
        Conditional::NotModified => return Ok(CommentsRead::Unchanged),
        Conditional::Modified(first) => first,
    };
    let tag = first.etag.clone();
    let newest = paged_from(client, first, MAX_PAGES)?;
    let mut comments = Vec::new();
    for page in &newest.pages {
        comments.extend(comments_of(page, repo)?);
    }
    if newest.truncated {
        progress(newest.pages.len())?;
        let older = older_comments(
            &|path| client.get(path),
            repo,
            since_epoch,
            &comments,
            Window {
                pages_read: newest.pages.len(),
                max_pages,
                progress,
            },
        )?;
        comments = merged(comments, older);
    }
    Ok(CommentsRead::Changed { comments, tag })
}

/// The error of a feed that is longer than `max_pages` pages.
fn feed_too_long(repo: &str, since_epoch: i64, max_pages: usize) -> BackendError {
    BackendError::PageLimit(format!(
        "comments of {repo}: more than {max_pages} pages ({} comments) changed since {}, and one feed read stops there. A command that reads from a cursor or a time reads less (`poll`, `watch`, `retro --since`)",
        max_pages * 100,
        format_ts(since_epoch)
    ))
}

/// What [`older_comments`] knows of the read so far: the pages that the newest-first read took,
/// the bound of the whole read, and who hears of each full window.
struct Window<'a> {
    pages_read: usize,
    max_pages: usize,
    progress: Step<'a>,
}

/// The comments of the feed of `repo` that the newest-first read did not reach, for a feed that
/// was cut after `pages_read` pages with the comments `newest`.
///
/// The cut read has every comment that changed after `low`, the oldest change time in it, and
/// possibly not all that changed in second `low` itself. So this reads the feed oldest first
/// from `since_epoch` until a page has a comment that changed after `low`, or the list ends:
/// then every comment up to and with `low` was read. The answer can repeat comments of
/// `newest` ([`merged`] drops them).
///
/// The oldest-first read goes in windows of at most [`MAX_PAGES`] pages, so no request asks for
/// a page deep in a long list. The next window starts one second before the newest change
/// time of the window before it: `since` then includes that whole second, whether the host
/// reads `since` as "at or after" or as "after". A window that cannot move its start forward
/// (more than a window of comments in two seconds) is an error, never an endless read. All
/// windows together, with the pages read before, stay below the bound of the read
/// ([`FEED_MAX_PAGES`]; [`FEED_FULL_MAX_PAGES`] for the read of the whole feed).
fn older_comments(
    get: &dyn Fn(&str) -> Result<Rest, BackendError>,
    repo: &str,
    since_epoch: i64,
    newest: &[CommentData],
    window: Window<'_>,
) -> Result<Vec<CommentData>, BackendError> {
    let Window {
        pages_read,
        max_pages,
        progress,
    } = window;
    let Some(low) = newest.iter().map(|c| c.updated_epoch).min() else {
        return Err(BackendError::Shape(format!(
            "comments feed of {repo}: {pages_read} pages without a comment, and more pages"
        )));
    };
    let mut out = Vec::new();
    let mut pages = pages_read;
    let mut from = since_epoch;
    loop {
        let mut next = Some(feed_path(repo, from, "asc"));
        let mut in_window = 0;
        let mut high = from;
        while let Some(url) = next.take().filter(|_| in_window < MAX_PAGES) {
            if pages >= max_pages {
                return Err(feed_too_long(repo, since_epoch, max_pages));
            }
            let page = get(&url)?;
            (pages, in_window) = (pages + 1, in_window + 1);
            let list = comments_of(&page, repo)?;
            let newest_of_page = list.iter().map(|c| c.updated_epoch).max();
            out.extend(list);
            if newest_of_page.is_some_and(|t| t > low) || page.link_next.is_none() {
                return Ok(out);
            }
            high = high.max(newest_of_page.unwrap_or(high));
            next = page.link_next;
        }
        // the window is full: the next one starts in the second before its newest change
        progress(pages)?;
        if high - 1 <= from {
            return Err(BackendError::PageLimit(format!(
                "comments of {repo}: more than {MAX_PAGES} pages of comments changed in the two seconds up to {}, so the feed cannot be read in windows",
                format_ts(high)
            )));
        }
        from = high - 1;
    }
}

/// `newest` and `older` as one list, newest change first, each comment one time. Two reads can
/// both have a comment (the windows overlap, and an edit between two reads moves a comment):
/// the copy with the newer change time stays.
fn merged(newest: Vec<CommentData>, older: Vec<CommentData>) -> Vec<CommentData> {
    let mut by_id: std::collections::HashMap<u64, CommentData> = std::collections::HashMap::new();
    for c in newest.into_iter().chain(older) {
        match by_id.get(&c.id) {
            Some(have) if have.updated_epoch >= c.updated_epoch => {}
            _ => {
                by_id.insert(c.id, c);
            }
        }
    }
    let mut all: Vec<CommentData> = by_id.into_values().collect();
    all.sort_by_key(|c| std::cmp::Reverse((c.updated_epoch, c.id)));
    all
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

    /// A feed for the reads of [`older_comments`]: comments as `(id, updated_epoch)`, served
    /// as GitHub serves `issues/comments?since=&sort=updated&direction=` in pages of `size`.
    /// `strict`: `since` means "after", not "at or after". It counts the requests.
    struct FeedList {
        comments: Vec<(u64, i64)>,
        size: usize,
        strict: bool,
        requests: std::cell::Cell<usize>,
        /// The bound of the read, and the page counts that the read reported.
        max_pages: usize,
        progress: std::cell::RefCell<Vec<usize>>,
        /// From this many pages on, the account has 499 requests left.
        stop_at: Option<usize>,
    }

    impl FeedList {
        fn new(comments: Vec<(u64, i64)>, size: usize) -> Self {
            FeedList {
                comments,
                size,
                strict: false,
                requests: std::cell::Cell::new(0),
                max_pages: FEED_MAX_PAGES,
                progress: std::cell::RefCell::new(Vec::new()),
                stop_at: None,
            }
        }

        fn get(&self, url: &str) -> Result<Rest, BackendError> {
            self.requests.set(self.requests.get() + 1);
            let (path, query) = url.split_once('?').unwrap();
            let arg = |k: &str| {
                query
                    .split('&')
                    .find_map(|p| p.strip_prefix(&format!("{k}=")))
            };
            let since = parse_ts(arg("since").unwrap()).unwrap();
            let page: usize = arg("page").map_or(1, |p| p.parse().unwrap());
            let mut list: Vec<(u64, i64)> = self
                .comments
                .iter()
                .copied()
                .filter(|(_, t)| *t > since || (*t == since && !self.strict))
                .collect();
            list.sort_by_key(|(id, t)| (*t, *id));
            if arg("direction") == Some("desc") {
                list.reverse();
            }
            let body: Vec<Value> = list
                .iter()
                .skip((page - 1) * self.size)
                .take(self.size)
                .map(|(id, t)| {
                    json!({"id": id, "issue_url": "https://x/repos/o/r/issues/1",
                           "created_at": "1970-01-01T00:00:00Z", "updated_at": format_ts(*t)})
                })
                .collect();
            let base: Vec<&str> = query
                .split('&')
                .filter(|p| !p.starts_with("page="))
                .collect();
            Ok(Rest {
                etag: None,
                link_next: (list.len() > page * self.size)
                    .then(|| format!("{path}?{}&page={}", base.join("&"), page + 1)),
                body: Value::Array(body),
            })
        }

        /// The whole read of `comments_since` from `since`, with the first pages read as
        /// `paged_from` reads them: the ids, newest change first.
        fn read(&self, since: i64) -> Result<Vec<u64>, BackendError> {
            let mut newest = Vec::new();
            let mut next = Some(feed_path("o/r", since, "desc"));
            let mut pages = 0;
            while let Some(url) = next.take().filter(|_| pages < MAX_PAGES) {
                let page = self.get(&url)?;
                pages += 1;
                newest.extend(comments_of(&page, "o/r")?);
                next = page.link_next;
                if next.is_none() {
                    return Ok(newest.iter().map(|c| c.id).collect());
                }
            }
            let older = older_comments(
                &|u| self.get(u),
                "o/r",
                since,
                &newest,
                Window {
                    pages_read: pages,
                    max_pages: self.max_pages,
                    progress: &|n| {
                        self.progress.borrow_mut().push(n);
                        match self.stop_at {
                            Some(at) if n >= at => {
                                budget_stop("o/r", n, Some((499, 1_800_000_000)))
                            }
                            _ => Ok(()),
                        }
                    },
                },
            )?;
            Ok(merged(newest, older).iter().map(|c| c.id).collect())
        }
    }

    /// Every id of `list` that changed at or after `since`, newest change first.
    fn all_ids(list: &[(u64, i64)], since: i64) -> Vec<u64> {
        let mut l: Vec<(u64, i64)> = list.iter().copied().filter(|(_, t)| *t >= since).collect();
        l.sort_by_key(|(id, t)| std::cmp::Reverse((*t, *id)));
        l.into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn a_feed_of_more_than_the_page_limit_is_read_in_windows_with_each_comment_one_time() {
        // 2 comments per page: the newest-first read has 100 comments, a window has 100.
        // 330 comments, 3 in each second, so every page edge and every window edge cuts a
        // second in two
        let comments: Vec<(u64, i64)> = (0..330).map(|i| (i + 1, 1000 + (i as i64) / 3)).collect();
        for strict in [false, true] {
            let mut feed = FeedList::new(comments.clone(), 2);
            feed.strict = strict;
            assert_eq!(
                feed.read(0).unwrap(),
                all_ids(&comments, 0),
                "strict={strict}"
            );
            // 50 pages newest first, then 230 older comments and the overlap of the windows
            let n = feed.requests.get();
            assert!((50 + 115..=50 + 125).contains(&n), "{n} requests");
            // from a time in the list: nothing before it, and the comments of that second
            feed.requests.set(0);
            let want = all_ids(&comments, 1020);
            let got = feed.read(1020).unwrap();
            if strict {
                // a host that reads `since` as "after" leaves out the second of the caller's
                // own `since`, as it did before; nothing else is lost
                assert_eq!(got, all_ids(&comments, 1021));
            } else {
                assert_eq!(got, want);
            }
        }
        // a feed that fits the page limit costs what it cost before: its pages, no window
        let small = FeedList::new(comments[..100].to_vec(), 2);
        assert_eq!(small.read(0).unwrap(), all_ids(&comments[..100], 0));
        assert_eq!(small.requests.get(), 50);
    }

    #[test]
    fn a_comment_that_changes_between_two_reads_stays_one_time_with_its_newer_copy() {
        let c = |id: u64, t: i64| CommentData {
            id,
            issue: 1,
            author: None,
            author_id: None,
            created: String::new(),
            updated: format_ts(t),
            created_epoch: 0,
            updated_epoch: t,
            body: String::new(),
            url: String::new(),
            node_id: String::new(),
        };
        let all = merged(vec![c(3, 30), c(2, 20)], vec![c(1, 10), c(2, 25), c(3, 30)]);
        let got: Vec<(u64, i64)> = all.iter().map(|c| (c.id, c.updated_epoch)).collect();
        assert_eq!(got, [(3, 30), (2, 25), (1, 10)]);
    }

    #[test]
    fn a_window_that_cannot_move_forward_is_an_error_and_not_an_endless_read() {
        // 100 newer comments, and 150 older ones that all changed in the same second: more
        // than one window (100 comments at 2 per page)
        let mut comments: Vec<(u64, i64)> = (0..150).map(|i| (i + 1, 500)).collect();
        comments.extend((0..100).map(|i| (i + 1000, 2000 + i as i64)));
        let feed = FeedList::new(comments, 2);
        let e = feed.read(0).unwrap_err();
        assert!(matches!(e, BackendError::PageLimit(_)), "{e}");
        let text = e.to_string();
        assert!(
            text.contains("changed in the two seconds up to 1970-01-01T00:08:20Z")
                && text.contains("cannot be read in windows"),
            "{text}"
        );
        // 50 pages newest first, one window from the start and one from the second before
        // that second, which ends where the first one ended: the stop
        assert_eq!(feed.requests.get(), 150);
    }

    #[test]
    fn a_feed_past_the_upper_bound_is_an_error_after_that_many_pages() {
        // 1 comment per page: 400 pages are 400 comments
        let comments: Vec<(u64, i64)> = (0..401).map(|i| (i + 1, 1000 + 10 * i as i64)).collect();
        let feed = FeedList::new(comments.clone(), 1);
        let e = feed.read(0).unwrap_err();
        assert!(matches!(e, BackendError::PageLimit(_)), "{e}");
        let text = e.to_string();
        assert!(
            text.contains("comments of o/r: more than 400 pages (40000 comments) changed since 1970-01-01T00:00:00Z")
                && text.contains("`retro --since`"),
            "{text}"
        );
        assert_eq!(feed.requests.get(), FEED_MAX_PAGES);
        // a feed just below the bound is read whole. One window re-reads the comments of the
        // second before its start, so the bound is some pages below 400 comments here
        let feed = FeedList::new(comments[..380].to_vec(), 1);
        assert_eq!(feed.read(0).unwrap(), all_ids(&comments[..380], 0));
        assert!(feed.requests.get() <= FEED_MAX_PAGES);
    }

    #[test]
    fn the_read_of_the_whole_feed_goes_past_400_pages_and_reports_each_window() {
        // 1 comment per page, 600 comments: past the bound of a read from a cursor
        let comments: Vec<(u64, i64)> = (0..600).map(|i| (i + 1, 1000 + 10 * i as i64)).collect();
        let mut feed = FeedList::new(comments.clone(), 1);
        feed.max_pages = FEED_FULL_MAX_PAGES;
        assert_eq!(feed.read(0).unwrap(), all_ids(&comments, 0));
        // one report for each full window of 50 pages, with the pages read so far
        let seen = feed.progress.borrow().clone();
        assert!(seen.len() >= 11, "{seen:?}");
        assert_eq!(seen[..3], [100, 150, 200]);
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
        // the bound of the whole feed is an error too, with its own number
        feed.max_pages = 500;
        feed.requests.set(0);
        let e = feed.read(0).unwrap_err().to_string();
        assert!(e.contains("more than 500 pages (50000 comments)"), "{e}");
        assert_eq!(feed.requests.get(), 500);
    }

    #[test]
    fn the_read_of_the_whole_feed_stops_when_the_account_has_less_than_the_reserve_left() {
        // the stop itself: below the reserve an error, at the reserve or without a budget none
        assert_eq!(budget_stop("o/r", 50, None), Ok(()));
        assert_eq!(
            budget_stop("o/r", 50, Some((FEED_BUDGET_RESERVE, 0))),
            Ok(())
        );
        let e =
            budget_stop("o/r", 150, Some((FEED_BUDGET_RESERVE - 1, 1_800_000_000))).unwrap_err();
        assert!(matches!(e, BackendError::BudgetReserve(_)), "{e}");
        assert_eq!(
            e.to_string(),
            "request budget: the read of the comment feed of o/r stopped after 150 pages: the account has 499 REST requests left until 2027-01-15T08:00:00Z, and this read keeps 500 for the other commands of the crew (`watch`, `tick`, `verify`). Nothing was changed. Run the command again after that time"
        );
        // in a read: the step after 150 pages stops it, and no page is read after that
        let comments: Vec<(u64, i64)> = (0..600).map(|i| (i + 1, 1000 + 10 * i as i64)).collect();
        let mut feed = FeedList::new(comments, 1);
        feed.max_pages = FEED_FULL_MAX_PAGES;
        feed.stop_at = Some(150);
        let e = feed.read(0).unwrap_err();
        assert!(matches!(e, BackendError::BudgetReserve(_)), "{e}");
        assert_eq!(*feed.progress.borrow(), [100, 150]);
        assert_eq!(feed.requests.get(), 150);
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
