//! `audit --since <t> --recent-only`, the limited read (spec/security-details), end to end
//! against the fake GitHub. It reads less than the full audit, it finds what is in the part
//! that it reads, and for each fact that needs older comments it either reads them (the copy
//! rule, the wrong writer) or names in its output what it did not judge (a board ticket
//! without a new comment, a headerless owner comment outside the sessions that it sees). The
//! flag needs `--since`, and the audit without the flag is as it was.

use crate::fake_feed_windows::{feed_reads, ghost_message, noise};
use crate::support::board::{
    Agent, FakeBoard, INITIATIVE, OWNER, Out, REGISTRY, REPO, THREAD, sign_ts,
};
use crate::support::cli::{GATE, crew, item_in, no_unhandled, run_ok};
use crewboard::clock::{format_ts, now_epoch};
use crewboard::protocol::names::Kind;
use crewboard::protocol::replay::COPY_LOOKBACK_SECS;
use crewboard::rules::Role;
use serde_json::Value;
use std::path::Path;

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

/// The report of `audit --json`: `report` of the full audit, `limited_report` of the limited read
/// (another key, so that a reader of `.report` does not take a limited read for a full one).
fn report(v: &Value) -> &Value {
    match v.get("limited_report") {
        Some(r) => {
            assert!(
                v.get("report").is_none(),
                "a limited read with `report`: {v}"
            );
            assert_eq!(v["limited"]["full_audit"], false, "{v}");
            r
        }
        None => {
            assert!(v.get("limited").is_none(), "{v}");
            &v["report"]
        }
    }
}

/// `audit` with `more` arguments in the config dir `dir` of the owner.
fn audit_in(fake: &FakeBoard, dir: &Path, more: &[&str]) -> Out {
    let args: Vec<&str> = ["audit", "--initiative", INITIATIVE]
        .iter()
        .chain(more)
        .copied()
        .collect();
    fake.run(dir, &args)
}

/// The comment ids of the findings of `kind`, sorted.
fn found(v: &Value, kind: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = report(v)["findings"]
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
    report(v)["findings"]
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
    assert!(report(&full)["scanned"].as_u64().unwrap() > 1000);
    assert!(
        report(&limited)["scanned"].as_u64().unwrap() < 100,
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
    assert!(
        text.contains("confirm each) (only the sessions of the read part): "),
        "{text}"
    );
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
    assert!(
        text.contains("(only the 0 compared tickets of 1): 0\n"),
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

#[test]
fn the_look_back_finds_the_original_of_a_copy_on_a_registry_issue_after_its_move() {
    let (fake, _c, b) = crew();
    let dir = fake.owner_dir();
    let d = dir.path();
    // the registry moves: the comments of the old issue after the move do not count, so the
    // registry read does not give them, and no registry issue is read in full for the audit
    let o = fake.run_env(
        d,
        d,
        &["registry-move", "--initiative", INITIATIVE],
        &[("CREWBOARD_TEST_REGISTRY_LIMITS", "3,8,9")],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    let now = now_epoch();
    let since = now - 300;
    // on the old issue: a signed message 10 minutes before --since, and its copy after it
    let text = sign_ts(
        &b.key,
        REGISTRY,
        &b.name,
        "coordinator",
        Kind::Info,
        "hello",
        now - 900,
    );
    let original = fake.comment_at(REGISTRY, OWNER, &text, now - 900, now - 900);
    let copy = fake.comment_at(REGISTRY, OWNER, &text, now - 290, now - 290);
    let t = format_ts(since);

    let json = |more: &[&str]| -> Value {
        let o = audit_in(&fake, d, more);
        assert_eq!(o.code, 0, "{}", o.all());
        serde_json::from_str(o.stdout.trim()).expect("audit --json")
    };
    let full = json(&["--json", "--since", &t]);
    assert_eq!(found(&full, "replayed"), [copy], "{full}");
    // the limited read has the original only from the 20 minutes before --since
    let limited = json(&["--json", "--since", &t, "--recent-only"]);
    assert_eq!(limited["limited"]["issues_read_in_full"], 0, "{limited}");
    assert_eq!(found(&limited, "replayed"), [copy], "{limited}");
    assert!(details(&limited, "replayed")[0].contains(&original.to_string()));
}

#[test]
fn a_field_of_an_agent_that_the_registry_does_not_support_is_found() {
    let (fake, c, _b) = crew();
    let d = fake.agent("claude@fake-d", Role::Dev);
    run_ok(&fake, &d, &["stop"]);
    fake.set_item(&d.item_id, "State", "active");
    let full = audit(&fake, &c, &["--since", "1h"]);
    let limited = audit(&fake, &c, &["--since", "1h", "--recent-only"]);
    let got = details(&limited, "field_mismatch");
    assert_eq!(got.len(), 1, "{limited}");
    assert!(
        got[0].contains("claude@fake-d") && got[0].contains("left marker"),
        "{got:?}"
    );
    assert_eq!(got, details(&full, "field_mismatch"));
    no_unhandled(&fake);
}

#[test]
fn an_edited_message_since_the_time_is_found_and_the_exit_code_is_the_one_of_the_full_audit() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    let id = post(
        &fake,
        &b,
        THREAD,
        "coordinator",
        Kind::Info,
        "hello",
        now - 600,
    );
    fake.edit_comment(id, &format!("{} changed", fake.comment_body(id)));
    let full = audit(&fake, &c, &["--since", "1h"]);
    let limited = audit(&fake, &c, &["--since", "1h", "--recent-only"]);
    assert_eq!(found(&full, "edited"), [id]);
    assert_eq!(found(&limited, "edited"), [id]);
    // with findings both exit as `audit` always does
    let codes: Vec<i32> = [&["--since", "1h"][..], &["--since", "1h", "--recent-only"]]
        .iter()
        .map(|more| audit_in(&fake, &c.dir, more).code)
        .collect();
    assert_eq!(codes, [0, 0]);
    no_unhandled(&fake);
}

#[test]
fn a_since_near_1970_reads_from_1970_and_not_from_a_time_before_it() {
    let (fake, c, _b) = crew();
    let recent = ghost_message(&fake, &c, now_epoch() - 600);
    let limited = audit(
        &fake,
        &c,
        &["--since", "1970-01-01T00:05:00Z", "--recent-only"],
    );
    assert_eq!(limited["limited"]["read_from"], "1970-01-01T00:00:00Z");
    assert_eq!(found(&limited, "unknown_sender"), [recent]);
    no_unhandled(&fake);
}

#[test]
fn an_issue_with_more_comments_than_one_list_read_follows_is_a_usage_error_with_audit_advice() {
    let (fake, c, _b) = crew();
    ghost_message(&fake, &c, now_epoch() - 600);
    fake.flood_comments(THREAD);
    let o = audit_in(&fake, &c.dir, &["--since", "1h", "--recent-only"]);
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(o.stdout.is_empty(), "no partial report: {}", o.all());
    assert!(
        o.stderr
            .contains("one issue of that part has more than 5000 comments")
            && o.stderr
                .contains("Pass a later --since, or run the audit without --recent-only"),
        "{}",
        o.all()
    );
    for other in ["`poll`", "`watch`", "retro"] {
        assert!(!o.stderr.contains(other), "{other}: {}", o.all());
    }
    // the full audit reads the feed, not the list of the issue
    assert_eq!(audit_in(&fake, &c.dir, &["--since", "1h"]).code, 0);
}

#[test]
fn the_read_of_the_issues_stops_before_it_uses_the_reserve_of_the_request_budget() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    let t = fake.ticket_issue(
        "IT audit recent budget",
        "Goal: a ticket.\n",
        &["crew:work"],
    );
    post(
        &fake,
        &c,
        t,
        &b.name,
        Kind::Request,
        "Assigned to you: new\ngate: g\n",
        now - 120,
    );
    let read_of_ticket = |from: usize| {
        fake.requests()[from..]
            .iter()
            .filter(|r| r.path.contains(&format!("/issues/{t}/comments")))
            .count()
    };
    // enough budget: the limited read and `retro --since` read the ticket in full, one request
    // more than the full audit, which reads the feed only
    fake.feed_budget(4000);
    let limited: &[&str] = &[
        "audit",
        "--since",
        "1h",
        "--recent-only",
        "--initiative",
        INITIATIVE,
    ];
    let reads = |args: &[&str]| {
        let from = fake.requests().len();
        let o = fake.run(&c.dir, args);
        (read_of_ticket(from), o)
    };
    let (base, o) = reads(&["audit", "--since", "1h", "--initiative", INITIATIVE]);
    assert_eq!(o.code, 0, "{}", o.all());
    let (with_budget, o) = reads(limited);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(with_budget, base + 1);
    let (retro_with_budget, o) = reads(&["retro", "--since", "1h"]);
    assert!(o.code <= 1, "{}", o.all());
    assert!(retro_with_budget >= 1);

    // below the reserve of 500: exit 3 before the first read of an issue, for both readers
    // from a time
    fake.feed_budget(499);
    for (args, before) in [
        (limited, with_budget),
        (&["retro", "--since", "1h"][..], retro_with_budget),
    ] {
        let (n, o) = reads(args);
        assert_eq!(o.code, 3, "{args:?}: {}", o.all());
        assert!(o.stdout.is_empty(), "{args:?}: {}", o.all());
        assert!(
            o.stderr.contains(&format!(
                "request budget: the read of the comment lists of {REPO} stopped after 0 of "
            )) && o.stderr.contains(
                " issues: the account has 499 REST requests left until 2030-01-01T00:00:00Z, and this read keeps 500 for the other commands of the crew"
            ) && o.stderr.contains("Nothing was changed."),
            "{args:?}: {}",
            o.all()
        );
        assert_eq!(n, before - 1, "{args:?}: the ticket was read in full");
    }
}
