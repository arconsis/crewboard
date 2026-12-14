//! `audit --since <t> --recent-only`, the limited read (spec/security-details), end to end
//! against the fake GitHub. It reads less than the full audit, it finds what is in the part
//! that it reads, and for each fact that needs older comments it either reads them (the copy
//! rule, the wrong writer) or names in its output what it did not judge (a board ticket
//! without a new comment, a headerless owner comment outside the sessions that it sees). The
//! flag needs `--since`, and the audit without the flag is as it was.

use crate::fake_feed_windows::{feed_reads, ghost_message, noise};
use crate::support::board::{Agent, FakeBoard, INITIATIVE, OWNER, THREAD, sign_ts};
use crate::support::cli::{GATE, crew, item_in, no_unhandled, run_ok};
use crewboard::clock::{format_ts, now_epoch};
use crewboard::protocol::names::Kind;
use crewboard::protocol::replay::COPY_LOOKBACK_SECS;
use crewboard::rules::Role;
use serde_json::Value;

const DAY: i64 = 86_400;

/// `audit --json` with `more` arguments.
fn audit(fake: &FakeBoard, who: &Agent, more: &[&str]) -> Value {
    let args: Vec<&str> = ["audit", "--json", "--initiative", INITIATIVE]
        .iter()
        .chain(more)
        .copied()
        .collect();
    serde_json::from_str(run_ok(fake, who, &args).stdout.trim()).expect("audit --json")
}

/// The text of `audit` with `more` arguments.
fn audit_text(fake: &FakeBoard, who: &Agent, more: &[&str]) -> String {
    let args: Vec<&str> = ["audit", "--initiative", INITIATIVE]
        .iter()
        .chain(more)
        .copied()
        .collect();
    run_ok(fake, who, &args).stdout
}

/// The comment ids of the findings of `kind`, sorted.
fn found(v: &Value, kind: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = v["report"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["kind"] == kind)
        .map(|f| f["comment_id"].as_u64().expect("comment_id"))
        .collect();
    ids.sort_unstable();
    ids
}

/// The details of the findings of `kind`.
fn details(v: &Value, kind: &str) -> Vec<String> {
    v["report"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["kind"] == kind)
        .map(|f| f["detail"].as_str().expect("detail").to_string())
        .collect()
}

/// The words of the class `class` in the list `limited.not_judged`.
fn not_judged(v: &Value, class: &str) -> String {
    v["limited"]["not_judged"]
        .as_array()
        .expect("not_judged")
        .iter()
        .find(|n| n["class"] == class)
        .unwrap_or_else(|| panic!("class {class} is not named: {v}"))["what"]
        .as_str()
        .expect("what")
        .to_string()
}

/// A message of `who` on `issue`, signed and created at `at`. Returns the id.
fn post(
    fake: &FakeBoard,
    who: &Agent,
    issue: u64,
    to: &str,
    kind: Kind,
    body: &str,
    at: i64,
) -> u64 {
    let text = sign_ts(&who.key, issue, &who.name, to, kind, body, at);
    fake.comment_at(issue, OWNER, &text, at, at)
}

const DONE: &str = "Done. Evidence follows.\npr: https://github.com/fake-owner/fake-repo/pull/1\nsha: abc\nci: none\n";

#[test]
fn the_limited_read_costs_one_feed_request_on_a_long_feed_and_finds_the_event_in_its_part() {
    let (fake, c, _b) = crew();
    let now = now_epoch();
    // 1000 comments that are 60 days old, a security event of two days ago and one of ten
    // minutes ago
    noise(&fake, 1000, now - 60 * DAY, 1);
    let old = ghost_message(&fake, &c, now - 2 * DAY);
    let recent = ghost_message(&fake, &c, now - 600);

    let from = fake.requests().len();
    let full = audit(&fake, &c, &["--since", "1h"]);
    let full_feed = feed_reads(&fake, from);
    let from = fake.requests().len();
    let limited = audit(&fake, &c, &["--since", "1h", "--recent-only"]);
    let limited_feed = feed_reads(&fake, from);

    assert!(full_feed >= 10, "{full_feed} feed reads of the full audit");
    assert_eq!(limited_feed, 1, "feed reads of the limited read");
    assert!(limited_feed < full_feed);
    // the event in the part is found, as in the full audit; the old one is before --since in both
    assert_eq!(found(&full, "unknown_sender"), [recent]);
    assert_eq!(found(&limited, "unknown_sender"), [recent]);
    assert!(!found(&limited, "unknown_sender").contains(&old));
    // the output says that it is a limited read, and the count is of the read part
    assert_eq!(limited["limited"]["full_audit"], false);
    assert!(full.get("limited").is_none(), "{full}");
    assert!(full["report"]["scanned"].as_u64().unwrap() > 1000);
    assert!(
        limited["report"]["scanned"].as_u64().unwrap() < 100,
        "{limited}"
    );
    assert!(not_judged(&limited, "session windows and counts").contains("of the read part only"));
    no_unhandled(&fake);
}

#[test]
fn a_copy_whose_original_is_before_since_is_found() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    let since = now - 300;
    // the original is 10 minutes older than --since, the copy is after it
    let text = sign_ts(
        &b.key,
        THREAD,
        &b.name,
        "coordinator",
        Kind::Info,
        "hello",
        now - 900,
    );
    let original = fake.comment_at(THREAD, OWNER, &text, now - 900, now - 900);
    let copy = fake.comment_at(THREAD, OWNER, &text, now - 290, now - 290);
    let t = format_ts(since);

    let full = audit(&fake, &c, &["--since", &t]);
    let limited = audit(&fake, &c, &["--since", &t, "--recent-only"]);
    assert_eq!(found(&full, "replayed"), [copy]);
    assert_eq!(found(&limited, "replayed"), [copy]);
    assert!(details(&limited, "replayed")[0].contains(&original.to_string()));
    // the feed is read from the look-back for copies before --since
    assert_eq!(
        limited["limited"]["read_from"],
        format_ts(since - COPY_LOOKBACK_SECS)
    );
    no_unhandled(&fake);
}

#[test]
fn the_assignment_of_a_ticket_is_read_whatever_its_age_so_the_wrong_writer_is_judged() {
    let (fake, c, b) = crew();
    let d = fake.agent("claude@fake-d", Role::Dev);
    let now = now_epoch();
    let old = now - 3 * DAY;
    // two tickets that were assigned to the dev three days ago
    let ticket = |title: &str| {
        let t = fake.ticket_issue(title, "Goal: an old ticket.\n", &["crew:work"]);
        post(
            &fake,
            &c,
            t,
            &b.name,
            Kind::Request,
            "Assigned to you: old\ngate: g\n",
            old,
        );
        t
    };
    let (right, wrong) = (
        ticket("IT audit recent right"),
        ticket("IT audit recent wrong"),
    );
    // now: the assignee delivers the first, and another agent "delivers" the second
    let by_assignee = post(&fake, &b, right, "coordinator", Kind::Done, DONE, now - 60);
    let by_other = post(&fake, &d, wrong, "coordinator", Kind::Done, DONE, now - 50);

    let full = audit(&fake, &c, &["--since", "1h"]);
    let from = fake.requests().len();
    let limited = audit(&fake, &c, &["--since", "1h", "--recent-only"]);
    // the full audit: one wrong writer. The limited read: the same one, and not the `done` of
    // the assignee (without the old assignment that ticket is "not assigned to anybody")
    assert_eq!(found(&full, "wrong_writer"), [by_other]);
    assert_eq!(found(&limited, "wrong_writer"), [by_other]);
    assert!(!found(&limited, "wrong_writer").contains(&by_assignee));
    assert_eq!(
        details(&limited, "wrong_writer"),
        details(&full, "wrong_writer")
    );
    assert!(
        details(&limited, "wrong_writer")[0].contains(&format!("assigned to {}", b.name)),
        "{limited}"
    );
    // it read the whole comment list of the two tickets
    let reqs = fake.requests()[from..].to_vec();
    for t in [right, wrong] {
        assert!(
            reqs.iter()
                .any(|r| r.path.contains(&format!("/issues/{t}/comments"))),
            "ticket {t} was not read in full"
        );
    }
    assert_eq!(limited["limited"]["issues_read_in_full"], 2);
    no_unhandled(&fake);
}

#[test]
fn an_owner_comment_in_a_session_that_started_before_the_read_is_counted_as_not_judged() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    // the dev spoke three days ago, so its session started then. The owner account posted a
    // plain comment two hours ago (an agent with the owner's token may have written it), and
    // one a minute ago
    post(
        &fake,
        &b,
        THREAD,
        "coordinator",
        Kind::Info,
        "hello",
        now - 3 * DAY,
    );
    let early = fake.comment_at(
        THREAD,
        OWNER,
        "plain text, early",
        now - 2 * 3600,
        now - 2 * 3600,
    );
    let late = fake.comment_at(THREAD, OWNER, "plain text, late", now - 60, now - 60);

    let full = audit(&fake, &c, &["--since", "3h"]);
    let both = found(&full, "headerless_owner");
    assert!(both.contains(&early) && both.contains(&late), "{full}");

    // the limited read sees the session of the dev from its join an hour ago (the registry
    // issue), not from three days ago. The comment of a minute ago is a finding. The comment of
    // two hours ago is no finding, and the output says that one such comment is not judged
    let limited = audit(&fake, &c, &["--since", "3h", "--recent-only"]);
    let listed = found(&limited, "headerless_owner");
    assert!(listed.contains(&late), "{limited}");
    assert!(!listed.contains(&early), "{limited}");
    assert_eq!(
        limited["limited"]["headerless_owner_not_judged"], 1,
        "{limited}"
    );
    let what = not_judged(&limited, "headerless-owner-comment");
    assert!(
        what.starts_with("1 headerless owner-account comment(s) since --since NOT judged"),
        "{what}"
    );
    assert!(
        what.contains("a session can have started before that part"),
        "{what}"
    );

    let text = audit_text(&fake, &c, &["--since", "3h", "--recent-only"]);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0]
            .starts_with("LIMITED audit of initiative fake (--recent-only: NOT a full audit): "),
        "{text}"
    );
    assert!(
        lines
            .last()
            .unwrap()
            .contains("limited read, NOT a full audit"),
        "{text}"
    );
    assert!(
        text.contains("  [headerless-owner-comment] 1 headerless"),
        "{text}"
    );
    assert!(text.contains(": 1 (NOT judged, not listed)"), "{text}");
    assert!(text.contains("Session windows of the read part"), "{text}");
    // no line that reads as the judgement of the full audit
    assert!(!text.contains("outside every agent session"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("findings: ")), "{text}");
    no_unhandled(&fake);
}

#[test]
fn a_board_ticket_without_a_comment_in_the_read_part_is_named_as_not_compared() {
    let (fake, c, b) = crew();
    let t = fake.ticket_issue(
        "IT audit recent fields",
        &format!("Goal: audit test.\n\n{GATE}CI: none\n"),
        &["crew:work"],
    );
    let ts = t.to_string();
    let item = item_in(&run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]));
    run_ok(&fake, &b, &["take", &ts]);
    // a raw field write that no signed message supports
    fake.set_item(&item, "Status", "Done");
    let full = audit(&fake, &c, &[]);
    assert_eq!(details(&full, "field_mismatch").len(), 1, "{full}");

    // a --since after every comment of the ticket: the read part has no comment of it
    let since = now_epoch() + COPY_LOOKBACK_SECS + 60;
    let t_since = format_ts(since);
    let args = ["--since", t_since.as_str(), "--recent-only"];
    let limited = audit(&fake, &c, &args);
    assert_eq!(details(&limited, "field_mismatch"), Vec::<String>::new());
    assert_eq!(limited["limited"]["board_tickets"], 1);
    assert_eq!(limited["limited"]["board_tickets_compared"], 0);
    assert!(
        not_judged(&limited, "field-mismatch")
            .starts_with("1 of 1 board ticket(s) NOT compared with the signed log"),
        "{limited}"
    );
    let text = audit_text(&fake, &c, &args);
    assert!(
        text.contains("  [field-mismatch] 1 of 1 board ticket(s) NOT compared"),
        "{text}"
    );
    // the full audit with the same --since still has the mismatch: --since never hides it
    assert_eq!(
        details(&audit(&fake, &c, &["--since", &t_since]), "field_mismatch"),
        details(&full, "field_mismatch")
    );

    // a comment on the ticket in the read part: the ticket is read in full and compared
    fake.comment_at(t, "mallory", "a note", since + 10, since + 10);
    let limited = audit(&fake, &c, &args);
    assert_eq!(
        details(&limited, "field_mismatch"),
        details(&full, "field_mismatch")
    );
    assert_eq!(limited["limited"]["board_tickets_compared"], 1);
    assert!(
        not_judged(&limited, "field-mismatch").starts_with("0 of 1 board ticket(s) NOT compared"),
        "{limited}"
    );
    no_unhandled(&fake);
}

#[test]
fn recent_only_without_since_is_a_usage_error() {
    let (fake, c, _b) = crew();
    let from = fake.requests().len();
    let o = fake.run(
        &c.dir,
        &["audit", "--recent-only", "--initiative", INITIATIVE],
    );
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(o.stderr.contains("--since"), "{}", o.all());
    assert_eq!(fake.requests().len(), from, "a usage error reads nothing");
}

#[test]
fn the_audit_without_the_flag_reads_the_whole_feed_and_has_the_output_of_before() {
    let (fake, c, _b) = crew();
    let now = now_epoch();
    noise(&fake, 250, now - 60 * DAY, 1);
    let recent = ghost_message(&fake, &c, now - 600);
    let from = fake.requests().len();
    let v = audit(&fake, &c, &["--since", "1h"]);
    // the whole feed: three pages, and no read of one issue but the registry
    assert!(feed_reads(&fake, from) >= 3);
    assert!(
        !fake.requests()[from..]
            .iter()
            .any(|r| r.path.contains(&format!("/issues/{THREAD}/comments"))),
        "the full audit read one issue"
    );
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["initiative", "report", "since"]);
    assert!(v["report"]["scanned"].as_u64().unwrap() > 250);
    assert_eq!(found(&v, "unknown_sender"), [recent]);
    let text = audit_text(&fake, &c, &["--since", "1h"]);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("audit of initiative fake: "), "{text}");
    assert!(
        lines[0].contains(" comment(s) scanned, findings since "),
        "{text}"
    );
    assert!(lines[1].starts_with("Source: signed comments"), "{text}");
    assert!(
        lines[2].starts_with("Session windows (first to last"),
        "{text}"
    );
    assert!(text.contains("\nheaderless owner-account comments outside every agent session: "));
    assert!(lines.last().unwrap().starts_with("findings: "), "{text}");
    for word in ["LIMITED", "limited", "recent-only", "read part", "NOT"] {
        assert!(!text.contains(word), "{word}: {text}");
    }
    no_unhandled(&fake);
}
