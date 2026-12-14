//! The comment feed of a repo that has more comments than one list read follows (50 pages,
//! 5000 comments): the reader of the whole feed (`status`) reads it in windows and judges
//! every comment, a reader with a current cursor (`poll`, `watch`, `resume`) costs what it cost
//! before, and a feed past the upper bound of one feed read is an error with a clear text.

use crate::support::board::{Agent, FakeBoard, OWNER, THREAD, sign_ts};
use crate::support::cli::{crew, no_unhandled, run_ok};
use crewboard::clock::now_epoch;
use crewboard::protocol::names::Kind;
use serde_json::Value;

const DAY: i64 = 86_400;

/// A comment with a crew header of a sender that is in no registry, created at `at`: an
/// `unknown-sender` security event.
pub(crate) fn ghost_message(fake: &FakeBoard, key_of: &Agent, at: i64) -> u64 {
    let text = sign_ts(
        &key_of.key,
        THREAD,
        "ghost@nowhere",
        "all",
        Kind::Info,
        "hello",
        at,
    );
    fake.comment_at(THREAD, OWNER, &text, at, at)
}

/// `n` comments of a foreign account on an issue that is no ticket, from `start`, `per_second`
/// of them in each second: the ids.
pub(crate) fn noise(fake: &FakeBoard, n: usize, start: i64, per_second: usize) -> Vec<u64> {
    let talk = fake.ticket_issue("old talk", "Talk.\n", &[]);
    (0..n)
        .map(|i| {
            let at = start + (i / per_second) as i64;
            fake.comment_at(talk, "mallory", "x", at, at)
        })
        .collect()
}

/// The requests for a page of the comment feed of a repo since request `from`.
pub(crate) fn feed_reads(fake: &FakeBoard, from: usize) -> usize {
    fake.requests()[from..]
        .iter()
        .filter(|r| r.method == "GET" && r.path.contains("/issues/comments?"))
        .count()
}

/// Run `args` as `who` (exit 0 or 1) and count the requests: all, and those for the feed.
pub(crate) fn cost(fake: &FakeBoard, who: &Agent, args: &[&str]) -> (usize, usize) {
    let from = fake.requests().len();
    let o = fake.run(&who.dir, args);
    assert!(o.code <= 1, "{args:?}: {}", o.all());
    (fake.requests().len() - from, feed_reads(fake, from))
}

/// The comment ids of the list `key` of `status --json`, sorted.
pub(crate) fn ids_of(v: &Value, key: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = v[key]
        .as_array()
        .unwrap_or_else(|| panic!("no list {key}"))
        .iter()
        .map(|e| e["comment_id"].as_u64().expect("comment_id"))
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
fn status_reads_a_repo_of_more_than_5000_comments_and_judges_the_first_and_the_last() {
    let (fake, c, b) = crew();
    // the cost of the readers with a cursor on the young repo
    let _ = fake.poll_json(&b);
    let poll_before = cost(&fake, &b, &["poll"]);
    let watch_args = ["watch", "--timeout", "1s", "--interval", "1s"];
    let watch_before = cost(&fake, &b, &watch_args);

    // 6000 old comments, one every 10 seconds, between two security events: one is the oldest
    // comment of the repo, the other is two days old: on the first page of the newest-first
    // read, and before the cursor of the agents
    let start = now_epoch() - 60 * DAY;
    let first = ghost_message(&fake, &c, start - 10);
    let talk = fake.ticket_issue("old talk", "Talk.\n", &[]);
    let mut foreign: Vec<u64> = (0..6000)
        .map(|i| {
            let at = start + 10 * i;
            fake.comment_at(talk, "mallory", "x", at, at)
        })
        .collect();
    let last = ghost_message(&fake, &c, now_epoch() - 2 * DAY);

    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let (all, feed) = (fake.requests().len() - from, feed_reads(&fake, from));
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    let events = ids_of(&v, "security_event_list");
    assert!(events.contains(&first), "the oldest comment was not judged");
    assert!(
        events.contains(&last),
        "the newest old comment was not judged"
    );
    assert_eq!(v["security_event_count"], events.len(), "{events:?}");
    // every comment was read one time: the foreign comments are the 6000, each one time (the
    // two messages of the unknown sender are by the account of the owner)
    foreign.sort_unstable();
    assert_eq!(ids_of(&v, "foreign_comment_list"), foreign);
    assert_eq!(v["foreign_comments"], 6000);
    // 50 pages newest first, then the about 1000 older comments oldest first, up to the first
    // page with a comment that the newest-first read has
    assert!((60..=62).contains(&feed), "{feed} feed reads of {all}");
    println!("status --json, 6000 comments: {all} requests, {feed} of them for the feed");

    // the text of `status`, of the coordinator and of a dev agent: the same feed reads.
    // `resume` reads the feed from the cursor of the agent, not the old comments
    // (`--full`: the read of the whole feed; without it the second `status` reads the local
    // copy, `fake_feed_copy.rs`)
    let full = &["status", "--full"][..];
    for (who, args) in [(&c, full), (&b, full), (&b, &["resume"][..])] {
        let (all, feed_pages) = cost(&fake, who, args);
        println!(
            "{} ({}), 6000 comments: {all} requests, {feed_pages} of them for the feed",
            args[0], who.name
        );
        if args[0] == "status" {
            assert_eq!(feed_pages, feed, "{}", who.name);
        } else {
            assert!(feed_pages <= 2, "resume: {feed_pages} feed reads");
        }
    }

    // a reader with a current cursor reads the first page only, as on the young repo
    let poll = cost(&fake, &b, &["poll"]);
    let watch = cost(&fake, &b, &watch_args);
    println!("poll: {poll_before:?} before, {poll:?} with 6000 comments (all, feed)");
    println!("watch, one cycle: {watch_before:?} before, {watch:?} with 6000 comments");
    assert_eq!(poll, poll_before, "poll costs more");
    assert_eq!(watch, watch_before, "watch costs more");
    no_unhandled(&fake);
}

#[test]
fn comments_of_one_second_at_the_edge_of_a_window_are_each_judged_one_time() {
    let (fake, c, _b) = crew();
    // 2 comments per page: the newest-first read ends after 100 comments, and a window of the
    // oldest-first read has 100. 3 comments in each second: every page edge and every window
    // edge cuts a second in two
    let start = now_epoch() - 30 * DAY;
    let first = ghost_message(&fake, &c, start - 10);
    let mut foreign = noise(&fake, 330, start, 3);
    // a security event in the second that the first window ends in, and one in the next
    let edge = ghost_message(&fake, &c, start + 33);
    let after = ghost_message(&fake, &c, start + 34);
    fake.page_comment_feed(2);

    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let feed = feed_reads(&fake, from);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    let events = ids_of(&v, "security_event_list");
    for (name, id) in [("first", first), ("edge", edge), ("after", after)] {
        assert_eq!(
            events.iter().filter(|e| **e == id).count(),
            1,
            "the event `{name}` is not there one time: {events:?}"
        );
    }
    foreign.sort_unstable();
    assert_eq!(ids_of(&v, "foreign_comment_list"), foreign);
    // more than two windows after the 50 pages of the newest-first read
    assert!(feed > 150, "{feed} feed reads");
    no_unhandled(&fake);
}

#[test]
fn a_feed_past_the_upper_bound_of_one_read_is_an_error_and_a_reader_with_a_cursor_goes_on() {
    let (fake, c, b) = crew();
    let _ = fake.poll_json(&b);
    // 1 comment per page: the upper bound of the read of the whole feed, 2500 pages, is 2500
    // comments
    noise(&fake, 2600, now_epoch() - 30 * DAY, 1);
    fake.page_comment_feed(1);

    let from = fake.requests().len();
    let o = fake.run(&c.dir, &["status"]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(o.stdout.is_empty(), "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "list too long: comments of {}: more than 2500 pages (250000 comments) changed since 1970-01-01T00:00:00Z",
            crate::support::board::REPO
        )) && o.stderr.contains("`poll`, `watch`, `retro --since`"),
        "{}",
        o.all()
    );
    // the read stops at the bound: no request after page 2500
    assert_eq!(feed_reads(&fake, from), 2500);
    // no copy of a feed that was not read whole
    assert!(!c.dir.join("state").join("feed").exists());

    // `poll` reads from its cursor: the old comments cost it nothing
    let (_, feed) = cost(&fake, &b, &["poll"]);
    assert!(feed <= 50, "{feed} feed reads of poll");
    no_unhandled(&fake);
}
