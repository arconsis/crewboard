//! `retro` (spec/retro), end to end against the fake GitHub: a small crew runs two tickets, and
//! the report counts what the signed log shows. `retro` writes nothing, and a comment that only
//! looks like a verify result counts nowhere.

use crate::support::Req;
use crate::support::board::{Agent, FakeBoard, INITIATIVE, OWNER, Out, REPO};

/// The clause after the count of the reverted tickets.
const KNOWN: &str = "(the merged tickets with a known PR or merge commit)";
use crate::support::cli::{GATE, crew, no_unhandled, run_ok, writes};
use crewboard::protocol::names::Kind;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// AUTHORITY.md that lets the coordinator merge.
const MERGE_AUTHORITY: &str = "---\ninitiative: fake\nowner: fake-owner\ncoordinator_may_create_tickets: true\ncoordinator_may_split_tickets: true\ncoordinator_may_merge: true\ndev_may_open_prs: true\ndev_branch_prefix: crew/\nprotected: [main]\nneeds_owner: [release, ci-config, credentials, delete, new-scope, new-repo]\n---\n\nTest authority: the coordinator may merge.\n";

const NOTE: &str = "Gate part 2 (the migration test) is missing";

fn is_read(r: &Req) -> bool {
    r.method == "GET" || (r.path == "/graphql" && !r.body.contains("mutation"))
}

/// Every file under `dir` with its content: the config, the key and the state of an agent.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                todo.push(p);
            } else {
                out.insert(p.display().to_string(), std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Run `retro` in `dir` and prove that it wrote nothing: no request that writes, and no file
/// of the config dir changed (no cursor, no state file).
fn retro(fake: &FakeBoard, dir: &Path, args: &[&str]) -> Out {
    let (before, files_before) = (writes(fake), files(dir));
    let mut argv = vec!["retro", "--initiative", INITIATIVE];
    argv.extend_from_slice(args);
    let o = fake.run(dir, &argv);
    assert_eq!(writes(fake), before, "retro wrote: {}", o.all());
    assert_eq!(files(dir), files_before, "retro changed a file");
    o
}

fn report(o: &Out) -> Value {
    let v: Value = serde_json::from_str(o.stdout.trim()).unwrap();
    assert_eq!(v["initiative"], INITIATIVE);
    v["report"].clone()
}

/// Assign, take, PR and `done`: the ticket is in Review.
fn delivered(
    fake: &FakeBoard,
    c: &Agent,
    b: &Agent,
    title: &str,
) -> (u64, crate::support::board::Pull) {
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue(title, &body, &["crew:work"]);
    let ts = t.to_string();
    run_ok(fake, c, &["assign", &ts, "--to", &b.name]);
    run_ok(fake, b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(b);
    run_ok(fake, b, &["done", &ts, "--pr", &pr.url, "--sha", &pr.head]);
    (t, pr)
}

/// Ticket 1: a failed Gate check, a second `done`, a pass and the merge. Ticket 2: the head
/// moves before the verify, then the owner merges and the coordinator closes.
fn two_tickets(fake: &FakeBoard, c: &Agent, b: &Agent) -> (u64, u64) {
    fake.file("AUTHORITY.md", MERGE_AUTHORITY);
    let (t1, pr1) = delivered(fake, c, b, "IT retro rework");
    let ts1 = t1.to_string();
    let o = run_ok(fake, c, &["verify", &ts1, "--fail", "--body", NOTE]);
    assert!(o.stdout.contains("verify FAIL"), "{}", o.all());
    let _ = fake.poll_json(b);
    run_ok(
        fake,
        b,
        &["done", &ts1, "--pr", &pr1.url, "--sha", &pr1.head],
    );
    let o = run_ok(fake, c, &["verify", &ts1]);
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    run_ok(fake, c, &["merge", &ts1]);

    let (t2, pr2) = delivered(fake, c, b, "IT retro head moved");
    let ts2 = t2.to_string();
    fake.push(&pr2.branch);
    let o = run_ok(fake, c, &["verify", &ts2]);
    assert!(o.stdout.contains("failed: PR head moved"), "{}", o.all());
    fake.merge_pr(pr2.number);
    fake.close_issue(t2);
    run_ok(fake, c, &["close", &ts2]);
    (t1, t2)
}

#[test]
fn a_board_without_an_assigned_ticket_gives_exit_1_and_a_bad_since_exit_64() {
    let (fake, c, _b) = crew();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 1, "{}", o.all());
    assert!(
        o.stdout
            .contains("retro of initiative fake: no ticket with a signed assignment"),
        "{}",
        o.all()
    );
    let o = retro(&fake, &c.dir, &["--json"]);
    assert_eq!(o.code, 1, "{}", o.all());
    assert_eq!(report(&o)["tickets"], 0);
    // a usage error, before any request
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &["--since", "yesterday"]);
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(o.stderr.contains("bad --since"), "{}", o.all());
    assert_eq!(fake.requests().len(), from);
    no_unhandled(&fake);
}

#[test]
fn the_report_counts_the_signed_log_of_two_tickets_and_writes_nothing() {
    let (fake, c, b) = crew();
    let (t1, t2) = two_tickets(&fake, &c, &b);

    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    let text = &o.stdout;
    for want in [
        "retro of initiative fake: 2 ticket(s), ".to_string(),
        "  tickets with an assignment: 2\n  delivered tickets (at least one done): 2\n".to_string(),
        "  tickets verified: 2\n  first verify passed: 0 of 2 (0%); 1 of 2 (50%) when a fail that is accepted-after-head-moved counts as a pass\n".to_string(),
        "  tickets with a verify fail: 2 (1 without accepted-after-head-moved)\n".to_string(),
        "  verify fails: 2 (1 without accepted-after-head-moved)\n".to_string(),
        format!("  review: 1\n    #{t1} http://"),
        format!("  accepted-after-head-moved: 1\n    #{t2} http://"),
        format!("  #{t1}: 1 fail(s) http://"),
        "  questions to the owner: 0\n".to_string(),
        "  reassigned tickets: 0\n  dropped tickets: 0\n  dropped with a merged PR: 0\n  closes: merged 1, owner-merged 1\n"
            .to_string(),
        "  assignment to first done: median 0.0 h, p90 0.0 h (2 ticket(s))\n".to_string(),
        "  first done to close: median 0.0 h, p90 0.0 h (2 ticket(s))\n".to_string(),
    ] {
        assert!(text.contains(&want), "missing {want:?} in:\n{text}");
    }
    // the accepted fail is no head-moved rework, and the text names no agent
    assert!(!text.contains("  head-moved:"), "{text}");
    assert!(!text.contains(&b.name) && !text.contains(&c.name), "{text}");

    // the JSON has the same numbers, and the URL and the agents of each event
    let r = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(
        (&r["tickets"], &r["delivered"]),
        (&Value::from(2), &Value::from(2))
    );
    assert_eq!(
        r["verify"],
        serde_json::json!({"verified": 2, "first_pass": 0, "first_pass_or_accepted": 1,
                           "tickets_with_fail": 2, "fails": 2,
                           "rework_tickets": 1, "rework_fails": 1,
                           "repeat_rework_tickets": 0,
                           "passes": 1, "tool_run_passes": 0})
    );
    let classes: Vec<(&str, u64)> = r["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["class"].as_str().unwrap(), c["count"].as_u64().unwrap()))
        .collect();
    assert_eq!(classes, [("review", 1), ("accepted-after-head-moved", 1)]);
    let fail = &r["classes"][0]["events"][0];
    assert_eq!(fail["issue"], t1);
    assert_eq!(
        (&fail["from"], &fail["to"]),
        (&Value::from(c.name.as_str()), &Value::from(b.name.as_str()))
    );
    // the URL is the comment of the failed verify
    let fail_comment = fake
        .comments_of(t1)
        .into_iter()
        .find(|(_, _, body)| body.contains("verify: fail"))
        .map(|(id, _, _)| id)
        .unwrap();
    assert!(
        fail["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("#issuecomment-{fail_comment}")),
        "{fail}"
    );
    assert_eq!(r["rounds"].as_array().unwrap().len(), 1);
    assert_eq!(r["rounds"][0]["issue"], t1);
    assert_eq!(
        r["flow"]["closes"],
        serde_json::json!({"merged": 1, "owner-merged": 1})
    );
    assert_eq!(r["flow"]["assign_to_done"]["tickets"], 2);
    assert_eq!(r["period"]["outside_window"], 0);

    // the owner reads the same report from a config dir without an agent
    let owner = fake.owner_dir();
    let o2 = retro(&fake, owner.path(), &["--json"]);
    assert_eq!(o2.code, 0, "{}", o2.all());
    assert_eq!(report(&o2), r);
    // and a dev agent may read it too: the comments are open to every reader of the board
    assert_eq!(report(&retro(&fake, &b.dir, &["--json"])), r);
    no_unhandled(&fake);
}

#[test]
fn a_comment_that_only_looks_like_a_signed_message_counts_nowhere() {
    let (fake, c, b) = crew();
    let (t1, t2) = two_tickets(&fake, &c, &b);
    let before = report(&retro(&fake, &c.dir, &["--json"]));

    let now = crewboard::clock::now_epoch();
    let fail = "verify: fail\nfailed: CI of abc is not green: build\n";
    // a foreign account, without and with a crew header
    fake.comment_at(t1, "mallory", fail, now, now);
    let forged = format!(
        "<!-- crew v=1 from={} to={} kind=report re=none ts={} sig=AAAA -->\n**{} -> {}** · report\n\n{fail}",
        c.name,
        b.name,
        crewboard::clock::format_ts(now),
        c.name,
        b.name
    );
    fake.comment_at(t1, "mallory", &forged, now, now);
    // the account of the crew with a header that no key signed
    fake.comment_at(t2, OWNER, &forged, now, now);
    // a copy of a real signed message of ticket 1 on ticket 2: the signature names ticket 1
    let real = fake
        .comments_of(t1)
        .into_iter()
        .find(|(_, _, body)| body.contains("verify: fail") && body.contains(NOTE))
        .map(|(_, _, body)| body)
        .unwrap();
    fake.comment_at(t2, OWNER, &real, now, now);
    // a plain comment of the owner account is the owner's word, not a verify result
    fake.comment_at(t2, OWNER, fail, now, now);
    // a question without a signature on an issue that is no ticket
    let other = fake.ticket_issue("IT retro no ticket", "Goal: none.\n", &["crew:work"]);
    fake.comment_at(other, "mallory", "which API? done-needs-pr", now, now);

    let mut after = report(&retro(&fake, &c.dir, &["--json"]));
    // the plain comment of the owner account is an owner comment, and nothing else
    assert_eq!(before["outcome"]["owner"]["touched"], 0);
    assert_eq!(after["outcome"]["owner"]["touched"], 1);
    after["outcome"]["owner"] = before["outcome"]["owner"].clone();
    assert_eq!(after, before);
    assert_eq!(after["verify"]["fails"], 2);
    assert!(
        !after.to_string().contains("ci-red"),
        "the look-alike made a class: {after}"
    );
}

#[test]
fn a_signed_message_with_a_time_outside_the_replay_window_counts_once() {
    // GitHub may stamp a comment late, or the clock of a host is wrong: the message is the
    // sender's own, so the retro counts it. A copy of it does not count again.
    let (fake, c, b) = crew();
    let (t1, _t2) = two_tickets(&fake, &c, &b);
    let before = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(before["andon"]["questions_coordinator"]["count"], 0);

    let old = crewboard::clock::now_epoch() - 2 * 3600;
    let q = "which base branch?";
    let id = fake.signed_with_ts(&b.key, &b.name, "coordinator", Kind::Question, t1, q, old);
    // the same signed text again: a copy
    let now = crewboard::clock::now_epoch();
    fake.comment_at(t1, OWNER, &fake.comment_body(id), now, now);
    // a signature of a key that the crew does not trust, with the same wrong time
    let stranger = crewboard::protocol::signature::generate_key().unwrap();
    fake.signed_with_ts(
        &stranger,
        &b.name,
        "coordinator",
        Kind::Question,
        t1,
        q,
        old - 1,
    );

    let o = retro(&fake, &c.dir, &[]);
    assert!(
        o.stdout
            .contains("1 message(s) with a signed time outside the replay window count too"),
        "{}",
        o.all()
    );
    let after = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(after["period"]["outside_window"], 1);
    assert_eq!(after["andon"]["questions_coordinator"]["count"], 1);
    assert!(
        after["andon"]["questions_coordinator"]["events"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("#issuecomment-{id}"))
    );
    assert_eq!(
        after["period"]["messages"].as_u64().unwrap(),
        before["period"]["messages"].as_u64().unwrap() + 1
    );
}

#[test]
fn since_reads_the_changed_comments_and_then_the_whole_log_of_each_ticket() {
    let (fake, c, b) = crew();
    let (t1, t2) = two_tickets(&fake, &c, &b);
    let full = retro(&fake, &c.dir, &["--json"]);

    // without --since: the feed of the repo, no read of a single issue
    let from = fake.requests().len();
    retro(&fake, &c.dir, &["--json"]);
    let all: Vec<Req> = fake.requests()[from..].to_vec();
    assert!(all.iter().all(is_read));
    let feed = |r: &&Req| r.path.contains("/issues/comments");
    let of_issue = |r: &&Req, n: u64| r.path.contains(&format!("/issues/{n}/comments"));
    assert_eq!(all.iter().filter(feed).count(), 1, "one page of the feed");
    assert!(!all.iter().any(|r| of_issue(&r, t1) || of_issue(&r, t2)));
    // the count of this board: a change of it needs a reason (docs/design/spec/retro.md#cost).
    // Both tickets are merged, so the commits of the default branch are read: one page
    assert_eq!(all.iter().filter(|r| commits(r)).count(), 1);
    assert_eq!(
        all.len(),
        READS + 1,
        "{:#?}",
        all.iter().map(|r| &r.path).collect::<Vec<_>>()
    );

    // --since: the feed since then, and each touched ticket in full
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &["--json", "--since", "1h"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let since: Vec<Req> = fake.requests()[from..].to_vec();
    assert_eq!(since.iter().filter(feed).count(), 1);
    assert_eq!(since.iter().filter(|r| of_issue(r, t1)).count(), 1);
    assert_eq!(since.iter().filter(|r| of_issue(r, t2)).count(), 1);
    assert_eq!(since.iter().filter(|r| commits(r)).count(), 1);
    assert_eq!(since.len(), READS + 1 + 2);
    let (a, b_) = (report(&o), report(&full));
    assert_eq!(a, b_, "the same tickets give the same report");
    let v: Value = serde_json::from_str(o.stdout.trim()).unwrap();
    assert!(v["since"].is_string(), "{v}");

    // a time after every message: no ticket, exit 1
    let later = crewboard::clock::format_ts(crewboard::clock::now_epoch() + 3600);
    let o = retro(&fake, &c.dir, &["--since", &later]);
    assert_eq!(o.code, 1, "{}", o.all());
    assert!(o.stdout.contains(&format!("Since {later}:")), "{}", o.all());
    no_unhandled(&fake);
}

/// A ticket whose signed messages are all `ago` seconds old: an assignment, a `done` and a
/// failed Gate check. Returns the issue.
fn old_ticket(fake: &FakeBoard, c: &Agent, b: &Agent, title: &str, ago: i64) -> u64 {
    let t = fake.ticket_issue(title, "Goal: an old ticket.\n", &["crew:work"]);
    let at = crewboard::clock::now_epoch() - ago;
    let post = |who: &Agent, to: &str, kind: Kind, body: &str, at: i64| {
        let text = crate::support::board::sign_ts(&who.key, t, &who.name, to, kind, body, at);
        fake.comment_at(t, OWNER, &text, at, at);
    };
    post(
        c,
        &b.name,
        Kind::Request,
        "Assigned to you: old\ngate: g\n",
        at,
    );
    post(
        b,
        "coordinator",
        Kind::Done,
        "Done. Evidence follows.\npr: https://github.com/fake-owner/fake-repo/pull/1\nsha: abc\nci: none\n",
        at + 1,
    );
    post(
        c,
        &b.name,
        Kind::Report,
        "verify: fail\nfailed: Gate check by the coordinator: an old finding\n",
        at + 2,
    );
    t
}

fn ticket_numbers(r: &Value) -> Vec<u64> {
    let mut n: Vec<u64> = r["classes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["events"].as_array().unwrap())
        .map(|e| e["issue"].as_u64().unwrap())
        .collect();
    n.sort_unstable();
    n.dedup();
    n
}

#[test]
fn since_leaves_an_untouched_old_ticket_out_and_brings_the_whole_log_of_a_touched_one() {
    let (fake, c, b) = crew();
    let (t1, t2) = two_tickets(&fake, &c, &b);
    let day = 86400;
    // two tickets whose messages are three days old; one of them gets a new message now
    let untouched = old_ticket(&fake, &c, &b, "IT retro old untouched", 3 * day);
    let touched = old_ticket(&fake, &c, &b, "IT retro old touched", 3 * day);
    fake.signed_now(
        &b.key,
        &b.name,
        "coordinator",
        Kind::Question,
        touched,
        "still open?",
    );

    // control: without --since all four tickets are in the report, each with a fail
    let all = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(all["tickets"], 4);
    assert_eq!(ticket_numbers(&all), [t1, t2, untouched, touched]);

    // --since 1d: the untouched old ticket is absent; the touched one is there with its WHOLE
    // log: the assignment and the fail of three days ago count
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &["--json", "--since", "1d"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let r = report(&o);
    assert_eq!(r["tickets"], 3);
    assert_eq!(ticket_numbers(&r), [t1, t2, touched]);
    assert_eq!(r["verify"]["fails"], 3);
    assert_eq!(r["delivered"], 3);
    assert_eq!(r["andon"]["questions_coordinator"]["count"], 1);
    let first = r["period"]["first"].as_str().unwrap();
    let first = crewboard::clock::parse_ts(first).unwrap();
    assert!(
        first < crewboard::clock::now_epoch() - 2 * day,
        "the old messages of the touched ticket count: {r}"
    );
    // the untouched ticket was not read at all
    let reqs: Vec<Req> = fake.requests()[from..].to_vec();
    let read = |n: u64| {
        reqs.iter()
            .any(|r| r.path.contains(&format!("/issues/{n}/comments")))
    };
    assert!(read(touched) && !read(untouched));
    no_unhandled(&fake);
}

#[test]
fn a_feed_of_more_than_one_page_is_read_whole_and_a_feed_over_the_limit_names_since() {
    let (fake, c, b) = crew();
    two_tickets(&fake, &c, &b);
    let one_page = report(&retro(&fake, &c.dir, &["--json"]));

    // pages of 5 comments: the same report from several pages
    fake.page_comment_feed(5);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &["--json"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(report(&o), one_page);
    let pages = fake.requests()[from..]
        .iter()
        .filter(|r| r.path.contains("/issues/comments"))
        .count();
    assert!(pages > 1, "{pages} page(s)");

    // pages of 1 comment and more than 50 comments: more than one list read, so the feed is
    // read in windows, and the report is the same (the comments are on no ticket of the crew)
    fake.page_comment_feed(1);
    let now = crewboard::clock::now_epoch();
    let old = now - 3 * 86400;
    let other = fake.ticket_issue("IT retro flood", "Goal: none.\n", &[]);
    for n in 0..60 {
        fake.comment_at(other, "mallory", &format!("noise {n}"), old + n, old + n);
    }
    let o = retro(&fake, &c.dir, &["--json"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(report(&o), one_page);

    // more than 400 pages: over the upper bound of one feed read. No partial report: a usage
    // error that names --since
    for n in 60..460 {
        fake.comment_at(other, "mallory", &format!("noise {n}"), old + n, old + n);
    }
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 64, "{}", o.all());
    assert!(o.stdout.is_empty(), "{}", o.all());
    assert!(
        o.stderr.contains("has more than 40000 comments") && o.stderr.contains("--since"),
        "{}",
        o.all()
    );
    // with --since the old comments are not read, and the report is the same
    let o = retro(&fake, &c.dir, &["--json", "--since", "1d"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(report(&o), one_page);
}

/// The reads of `retro` without `--since` on a board whose feed fits one page and that has no
/// merged ticket: the login of the token, the board, AUTHORITY.md, the registry issue, the
/// agent items and the feed.
const READS: usize = 6;

/// A read of the commit list of a repo.
fn commits(r: &Req) -> bool {
    r.path.contains("/commits?since=")
}

/// The value of the line `key: value` of the close note of ticket `t`.
fn close_note_value(fake: &FakeBoard, t: u64, key: &str) -> String {
    fake.comments_of(t)
        .into_iter()
        .filter(|(_, _, body)| body.contains("\nmerge-commit: "))
        .find_map(|(_, _, body)| {
            body.lines()
                .find_map(|l| l.strip_prefix(&format!("{key}: ")).map(str::to_string))
        })
        .unwrap()
}

/// Ticket 1 is merged by the coordinator, ticket 2 by the owner. A commit of the default
/// branch reverts the merge commit of ticket 1, a second one the PR of ticket 2. The owner
/// moves ticket 1 back.
#[test]
fn the_outcome_counts_a_reverted_merge_and_a_ticket_that_came_back() {
    let (fake, c, b) = crew();
    let (t1, t2) = two_tickets(&fake, &c, &b);
    let now = crewboard::clock::now_epoch();

    // control: no revert, nothing came back, no owner comment; the section "Review modes"
    // follows
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("\nOutcome\n  merged tickets: 2\n  came back after the merge: 0 of 2 (0%)\n  reverted on the default branch: 0 of 2 (0%) (the merged tickets with a known PR or merge commit)\n  tickets with an owner comment: 0 of 2 (0%)\n  wait for the answer to a question to the owner: no answered question\n  tickets that repair another ticket: 0 of 2 (0%); 0 repair a merged ticket\n  tickets found during other work: 0 of 2 (0%)\n\nReview modes ("),
        "{}",
        o.all()
    );

    let merge_commit = close_note_value(&fake, t1, "merge-commit");
    assert_eq!(merge_commit.len(), 40, "{merge_commit}");
    let pr2 = close_note_value(&fake, t2, "pr");
    let pr2 = pr2.rsplit('/').next().unwrap();
    fake.commit("1111111", "A change that reverts nothing", now + 50);
    fake.commit(
        "2222222",
        &format!("Revert \"IT\"\n\nThis reverts commit {merge_commit}.\n"),
        now + 60,
    );
    fake.commit(
        "3333333",
        &format!("Revert \"IT\"\n\nReverts #{pr2}"),
        now + 70,
    );
    // a commit that is older than the merges is not in the list that retro asks for
    fake.commit("4444444", &format!("Reverts #{pr2}"), now - 86400);
    fake.comment_at(t1, OWNER, "/crew move Ready", now, now);

    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    let text = &o.stdout;
    for want in [
        format!("  came back after the merge: 1 of 2 (50%)\n    #{t1} http://"),
        format!("  reverted on the default branch: 2 of 2 (100%) (the merged tickets with a known PR or merge commit)\n    #{t2} http://"),
        "  tickets with an owner comment: 1 of 2 (50%); comments on such a ticket: median 1, p90 1\n"
            .to_string(),
    ] {
        assert!(text.contains(&want), "missing {want:?} in:\n{text}");
    }
    assert!(!text.contains(&b.name) && !text.contains(&c.name), "{text}");
    // one read of the commits, and it starts at the earliest close note of a merge
    let reads: Vec<Req> = fake.requests()[from..].to_vec();
    assert_eq!(reads.iter().filter(|r| commits(r)).count(), 1);
    assert_eq!(reads.len(), READS + 1);

    let r = report(&retro(&fake, &c.dir, &["--json"]));
    let out = &r["outcome"];
    assert_eq!(out["merged"], 2);
    assert_eq!(out["came_back"]["count"], 1);
    assert_eq!(out["came_back"]["events"][0]["issue"], t1);
    assert_eq!(out["came_back"]["events"][0]["from"], "owner");
    assert_eq!(
        (
            &out["reverted"]["read"],
            &out["reverted"]["known"],
            &out["reverted"]["outside"],
            &out["reverted"]["count"]
        ),
        (
            &Value::from(true),
            &Value::from(2),
            &Value::from(0),
            &Value::from(2)
        )
    );
    assert_eq!(out["reverted"]["unread"], serde_json::json!([]));
    let reverts: Vec<(u64, &str)> = out["reverted"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["issue"].as_u64().unwrap(),
                e["revert"]["sha"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(reverts, [(t1, "2222222"), (t2, "3333333")]);
    // the event is the close note of the merge
    let close = fake
        .comments_of(t1)
        .into_iter()
        .find(|(_, _, body)| body.contains("\nmerge-commit: "))
        .map(|(id, _, _)| id)
        .unwrap();
    assert!(
        out["reverted"]["events"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("#issuecomment-{close}")),
        "{out}"
    );
    assert_eq!(out["owner"]["touched"], 1);
    no_unhandled(&fake);
}

/// The read of the commits is soft. When it fails, or when the list has more than 10 pages,
/// the report prints as before, with the exit code 0, and names the repo with the cause.
#[test]
fn a_commit_read_that_fails_or_is_too_long_leaves_the_report_and_names_since() {
    let (fake, c, b) = crew();
    two_tickets(&fake, &c, &b);
    let mut full = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(full["outcome"]["reverted"]["read"], true);
    // the tickets of a repo that was not read are in no number of the line
    let none =
        format!("  reverted on the default branch: 0 of 0 {KNOWN}\n  reverts not read in {REPO}: ");

    // ten pages are read whole
    let now = crewboard::clock::now_epoch();
    fake.page_commits(1);
    for n in 0..10 {
        fake.commit(&format!("{n:07}"), "a change", now + 60 + n);
    }
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!o.stdout.contains("not read"), "{}", o.all());
    let pages = |from: usize| {
        fake.requests()[from..]
            .iter()
            .filter(|r| r.path.contains("/commits?"))
            .count()
    };
    assert_eq!(pages(from), 10);

    // an eleventh page exists: ten requests and no more, and no count of reverts
    fake.commit("abcdef0", "one more", now + 100);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout
            .contains(&format!("{none}more than 1000 commits since 2"))
            && o.stdout.contains("Z; a later --since may shorten it\n"),
        "{}",
        o.all()
    );
    assert_eq!(pages(from), 10);

    // the read fails: the cause without a hint to --since, the same exit code, nothing on
    // stderr, and every other number as before
    fake.page_commits(100);
    fake.fail_commits(404);
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains(&format!(
            "{none}the read failed (HTTP 404); the commits since 2"
        )),
        "{}",
        o.all()
    );
    assert!(!o.stdout.contains("--since"), "{}", o.all());
    assert!(o.stderr.is_empty(), "{}", o.all());
    // a failure that other reads repeat: this read is sent one time, with no line on stderr
    fake.fail_commits(503);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("the read failed (HTTP 503)"),
        "{}",
        o.all()
    );
    assert!(o.stderr.is_empty(), "{}", o.all());
    assert_eq!(pages(from), 1);
    fake.fail_commits(404);
    let soft = report(&retro(&fake, &c.dir, &["--json"]));
    let y = &soft["outcome"]["reverted"];
    assert_eq!(
        (&y["read"], &y["known"], &y["outside"], &y["count"]),
        (
            &Value::from(false),
            &Value::from(0),
            &Value::from(0),
            &Value::from(0)
        )
    );
    assert_eq!(y["unread"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&y["unread"][0]["repo"], &y["unread"][0]["reason"]),
        (
            &Value::from(REPO),
            &Value::from("the read failed (HTTP 404)")
        )
    );
    // the window starts at the delivery, which is before the close note
    let since = crewboard::clock::parse_ts(y["unread"][0]["since"].as_str().unwrap()).unwrap();
    assert!(since <= now && since > now - 3600, "{y}");
    full["outcome"]["reverted"] = soft["outcome"]["reverted"].clone();
    assert_eq!(soft, full);
    no_unhandled(&fake);
}

/// Without a merged ticket there is nothing to revert: `retro` does not ask for the commits.
#[test]
fn a_report_without_a_merged_ticket_reads_no_commit() {
    let (fake, c, b) = crew();
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue("IT retro plain drop", &body, &["crew:work"]);
    run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &b.name]);
    run_ok(&fake, &c, &["close", &t.to_string(), "--why", "not needed"]);
    // a commit read would fail
    fake.fail_commits(500);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &["--json"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let reads: Vec<Req> = fake.requests()[from..].to_vec();
    assert!(
        !reads.iter().any(|r| r.path.contains("/commits")),
        "{reads:#?}"
    );
    assert_eq!(reads.len(), READS);
    let out = &report(&o)["outcome"];
    assert_eq!(out["merged"], 0);
    // nothing had to be read, so the count 0 is a fact
    assert_eq!(
        out["reverted"],
        serde_json::json!({"read": true, "known": 0, "outside": 0, "unread": [], "count": 0,
                           "events": []})
    );
    no_unhandled(&fake);
}

const OTHER: &str = "fake-owner/other-repo";

/// An assigned ticket with a hand-signed merge note for PR `pr` of `repo`. Returns the issue.
fn merged_in(fake: &FakeBoard, c: &Agent, b: &Agent, repo: &str, pr: u64) -> u64 {
    let t = fake.ticket_issue(
        "IT retro merged",
        "Goal: a merged ticket.\n",
        &["crew:work"],
    );
    let note = crewboard::protocol::acts::merged_body(
        &format!("https://github.com/{repo}/pull/{pr}"),
        "abc",
        "squash",
        &fake.merge_commit_of(pr),
        "crew/x",
        None,
    );
    let assign = "Assigned to you: merged\ngate: g\n";
    fake.signed_now(&c.key, &c.name, &b.name, Kind::Request, t, assign);
    fake.signed_now(&c.key, &c.name, &b.name, Kind::Info, t, &note);
    t
}

/// Two repos, and in each a merged PR with the same number. A commit of the second repo
/// reverts its PR: the ticket of the first repo is not hit. When the read of the first repo
/// fails, the second repo still counts. A PR of a repo outside the crew is not looked up.
#[test]
fn each_repo_has_its_own_commits_and_its_own_read() {
    let (fake, c, b) = crew();
    fake.add_agent_repo(&c, OTHER);
    let here = merged_in(&fake, &c, &b, REPO, 7);
    let there = merged_in(&fake, &c, &b, OTHER, 7);
    let outside = merged_in(&fake, &c, &b, "elsewhere/repo", 7);
    let now = crewboard::clock::now_epoch();
    fake.commit_in(OTHER, "5555555", "Revert \"IT\"\n\nReverts #7", now + 60);

    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains(&format!(
            "  reverted on the default branch: 1 of 2 (50%) {KNOWN}; 1 in a repo outside the crew, not looked up\n    #{there} http://"
        )),
        "{}",
        o.all()
    );
    assert!(!o.stdout.contains("reverts not read"), "{}", o.all());
    // one read for each repo of the crew with a merge, none for the repo outside
    let reads: Vec<Req> = fake.requests()[from..].to_vec();
    let read_of = |repo: &str| {
        reads
            .iter()
            .filter(|r| r.path.contains(&format!("/repos/{repo}/commits?since=")))
            .count()
    };
    assert_eq!(
        (read_of(REPO), read_of(OTHER), read_of("elsewhere/repo")),
        (1, 1, 0)
    );
    let y = report(&retro(&fake, &c.dir, &["--json"]))["outcome"]["reverted"].clone();
    assert_eq!(y["events"].as_array().unwrap().len(), 1);
    assert_eq!(y["events"][0]["issue"], there);

    // the first repo cannot be read: its ticket leaves both numbers, the second repo counts
    fake.fail_commits_in(REPO, 404);
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stderr.is_empty(), "{}", o.all());
    assert!(
        o.stdout.contains(&format!(
            "  reverted on the default branch: 1 of 1 (100%) {KNOWN}; 1 in a repo outside the crew, not looked up\n    #{there} http://"
        )) && o.stdout.contains(&format!(
            "\n  reverts not read in {REPO}: the read failed (HTTP 404); the commits since 2"
        )),
        "{}",
        o.all()
    );
    let y = report(&retro(&fake, &c.dir, &["--json"]))["outcome"]["reverted"].clone();
    assert_eq!(
        (&y["read"], &y["known"], &y["outside"], &y["count"]),
        (
            &Value::from(false),
            &Value::from(1),
            &Value::from(1),
            &Value::from(1)
        )
    );
    assert_eq!(y["unread"][0]["repo"], REPO);
    assert_eq!(y["events"][0]["issue"], there);
    assert!(here != there && outside != there);
    no_unhandled(&fake);
}

/// The repo moved. The close notes of the time before name their PR under the former name.
/// With that name in `former_repos`, a revert in the repo of today is found.
#[test]
fn a_close_note_under_a_former_repo_name_is_looked_up_in_the_current_repo() {
    const NEW: &str = "new-owner/new-repo";
    let (fake, c, b) = crew();
    let (t1, _t2) = two_tickets(&fake, &c, &b);
    let pr = close_note_value(&fake, t1, "pr");
    assert!(pr.contains(REPO), "{pr}");
    let merge_commit = close_note_value(&fake, t1, "merge-commit");
    let now = crewboard::clock::now_epoch();

    fake.rename_repo(NEW);
    fake.retarget_agent(&c, NEW);
    let listed = format!(
        "\nformer_repos:\n  - {{ name: {REPO}, until: {} }}\n---\n\n",
        crewboard::clock::format_ts(now + 3600)
    );
    assert!(MERGE_AUTHORITY.contains("\n---\n\n"));
    fake.file_in(
        NEW,
        "AUTHORITY.md",
        &MERGE_AUTHORITY.replace("\n---\n\n", &listed),
    );
    fake.commit_in(
        NEW,
        "6666666",
        &format!("Revert \"IT\"\n\nThis reverts commit {merge_commit}.\n"),
        now + 60,
    );

    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains(&format!(
            "  reverted on the default branch: 1 of 2 (50%) {KNOWN}\n    #{t1} http://"
        )),
        "{}",
        o.all()
    );
    assert!(!o.stdout.contains("outside the crew"), "{}", o.all());
    // the commits are asked for under the name of today
    let reads: Vec<Req> = fake.requests()[from..].to_vec();
    let asked: Vec<&str> = reads
        .iter()
        .filter(|r| commits(r))
        .map(|r| r.path.as_str())
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(
        asked[0].starts_with(&format!("/repos/{NEW}/commits?since=")),
        "{asked:?}"
    );
    no_unhandled(&fake);
}

/// Three drops. Ticket 1 has a PR that the crew account merged without a verify: the drop note
/// records the PR, and the report counts the ticket as dropped with a merged PR. Ticket 2 is a
/// plain drop. Issue 3 was never assigned, and its drop note records a merged PR too: it is
/// merged work without an assignment, and it is in no other number.
#[test]
fn the_report_counts_a_drop_with_a_merged_pr_on_its_own() {
    let (fake, c, b) = crew();
    let merged_by_crew = |t: u64, pr: &crate::support::board::Pull| {
        fake.merge_pr_by(pr.number, "fake-crew");
        fake.close_issue(t);
        run_ok(
            &fake,
            &c,
            &["close", &t.to_string(), "--why", "merged without verify"],
        );
    };
    let (t1, pr1) = delivered(&fake, &c, &b, "IT retro merged by the crew");
    merged_by_crew(t1, &pr1);

    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    let t2 = fake.ticket_issue("IT retro plain drop", &body, &["crew:work"]);
    run_ok(&fake, &c, &["assign", &t2.to_string(), "--to", &b.name]);
    run_ok(
        &fake,
        &c,
        &["close", &t2.to_string(), "--why", "not needed"],
    );

    let t3 = fake.ticket_issue("IT retro no assignment", &body, &["crew:work"]);
    run_ok(&fake, &c, &["ticket", "adopt", &t3.to_string()]);
    let pr3 = fake.pr_for(t3, &c.name);
    fake.cross_reference(t3, pr3.number);
    merged_by_crew(t3, &pr3);

    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    let text = &o.stdout;
    for want in [
        "retro of initiative fake: 2 ticket(s), ",
        "  tickets with an assignment: 2\n  delivered tickets (at least one done): 1\n  merged work without an assignment (a drop note with a merged PR): 1\n",
        "  reassigned tickets: 0\n  dropped tickets: 2\n  dropped with a merged PR: 1\n  closes: dropped 2\n",
        "  first done to close: no ticket\n",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }

    let r = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(r["tickets"], 2);
    let issues = |v: &Value| -> Vec<u64> {
        assert_eq!(v["count"], v["events"].as_array().unwrap().len());
        v["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["issue"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(issues(&r["flow"]["dropped"]), [t1, t2]);
    assert_eq!(issues(&r["flow"]["dropped_merged"]), [t1]);
    assert_eq!(issues(&r["merged_unassigned"]), [t3]);
    assert_eq!(r["flow"]["closes"], serde_json::json!({"dropped": 2}));
    // the event is the drop note, with the lines of the PR
    let note = fake
        .comments_of(t1)
        .into_iter()
        .find(|(_, _, body)| body.contains("dropped: merged without verify"))
        .unwrap();
    assert!(
        note.2
            .contains(&format!("\npr: {}\nmerge-commit: ", pr1.url)),
        "{}",
        note.2
    );
    assert!(
        r["flow"]["dropped_merged"]["events"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("#issuecomment-{}", note.0)),
        "{r}"
    );
    no_unhandled(&fake);
}

/// A verify pass of the coordinator with this local-run line of the tool.
fn tool_pass_body(line: &str) -> String {
    format!(
        "verify: pass\npr: https://github.com/{REPO}/pull/1\nsha: abc\nhead_now: abc\nci: none\ncoordinator-local-gate: {line}\n"
    )
}

#[test]
fn a_check_with_five_signed_passes_and_no_red_result_is_listed_and_costs_no_request() {
    let (fake, c, b) = crew();
    let (t1, t2) = two_tickets(&fake, &c, &b);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    let plain_reads = fake.requests().len() - from;
    // no line of the tool: no section
    assert!(
        !o.stdout.contains("Checks that never failed"),
        "{}",
        o.all()
    );

    // a pass of `name` on the tested commit number `n`; each run has its own time in the line,
    // because the same signed text again is a copy
    let line = |name: &str, n: u64, secs: u64, red: &str| {
        tool_pass_body(&format!(
            "tool-run host-a: {name} rc=0 {secs}s{red}; clean checkout of {:012x}",
            0xabc000 + n
        ))
    };
    let run = |name: &str, n: u64| line(name, n, n, "");
    let pass = |t: u64, body: &str| {
        fake.signed_now(&c.key, &c.name, &b.name, Kind::Report, t, body);
    };
    for n in 0..5 {
        pass(t1, &run("tests", n));
    }
    // a second run on a commit that ran already: still five commits
    pass(t1, &line("tests", 0, 99, ""));
    // five commits of lint, one with a red proof
    for n in 0..4 {
        pass(t2, &run("lint", n));
    }
    pass(t2, &line("lint", 4, 2, "; red at 0123456789ab"));
    // the same text without a valid signature, five times: it counts nowhere
    let now = crewboard::clock::now_epoch();
    for n in 0..5 {
        fake.comment_at(t1, "mallory", &run("e2e", n), now, now);
        fake.comment_at(t1, OWNER, &run("e2e", n), now, now);
    }
    // a dev agent that signs the text of a pass: no verify result, so no run
    for n in 0..5 {
        let body = run("e2e", n);
        fake.signed_now(&b.key, &b.name, "coordinator", Kind::Report, t1, &body);
    }

    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    // the lines are in the comments that retro reads anyway
    assert_eq!(fake.requests().len() - from, plain_reads);
    let text = &o.stdout;
    assert!(
        text.contains("\nChecks that never failed (checks of the tool with runs on 5 or more commits, no failed run and no red proof; --must-fail-at proves that a check can fail)\n  tests: 5 commit(s) http"),
        "{text}"
    );
    assert!(!text.contains("  lint") && !text.contains("e2e"), "{text}");

    let r = report(&retro(&fake, &c.dir, &["--json"]));
    let rows: Vec<(String, u64, u64, u64, bool)> = r["checks"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["check"].as_str().unwrap().to_string(),
                x["commits"].as_u64().unwrap(),
                x["failed"].as_u64().unwrap(),
                x["red"].as_u64().unwrap(),
                x["never_failed"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("lint".to_string(), 5, 0, 1, false),
            ("tests".to_string(), 5, 0, 0, true),
        ]
    );
    assert_eq!(r["checks"]["rows"][1]["repo"], REPO);
    assert_eq!(r["checks"]["rows"][1]["latest"]["issue"], t1);
    assert_eq!(r["checks"]["never_failed_from"], 5);
    no_unhandled(&fake);
}

/// A verify pass of the coordinator for `pr`, with these lines after the evidence.
fn pass_body(pr: &crate::support::board::Pull, tail: &str) -> String {
    format!(
        "verify: pass\npr: {}\nsha: {}\nhead_now: {}\nci: none\n{tail}",
        pr.url, pr.head, pr.head
    )
}

/// Tickets 1 and 2 as in [`two_tickets`]: an attended fail and pass, then a head-moved fail and
/// an owner merge. Ticket 3 has a pass with the stamp of the unattended coordinator, ticket 4 a
/// pass with the line of the tool; the owner merges both, and moves ticket 4 back.
#[test]
fn the_review_modes_count_a_stamped_pass_and_a_tool_pass_and_cost_no_request() {
    let (fake, c, b) = crew();
    let (_t1, _t2) = two_tickets(&fake, &c, &b);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    let plain_reads = fake.requests().len() - from;
    assert!(o.stdout.contains("\nReview modes ("), "{}", o.all());

    let owner_merges = |t: u64, pr: &crate::support::board::Pull| {
        fake.merge_pr(pr.number);
        fake.close_issue(t);
        run_ok(&fake, &c, &["close", &t.to_string()]);
    };
    let (t3, pr3) = delivered(&fake, &c, &b, "IT retro stamped pass");
    let stamped = pass_body(
        &pr3,
        "note: read the diff and the tests\nunattended: 1/10\n",
    );
    fake.signed_now(&c.key, &c.name, &b.name, Kind::Report, t3, &stamped);
    owner_merges(t3, &pr3);
    let (t4, pr4) = delivered(&fake, &c, &b, "IT retro tool pass");
    let tool = pass_body(
        &pr4,
        "coordinator-local-gate: tool-run host-a: tests rc=0 5s; clean checkout of abc000000001\n",
    );
    fake.signed_now(&c.key, &c.name, &b.name, Kind::Report, t4, &tool);
    owner_merges(t4, &pr4);
    let now = crewboard::clock::now_epoch();
    fake.comment_at(t4, OWNER, "/crew move Ready", now, now);
    // the same stamped text from a dev agent is no verify result
    let copy = pass_body(&pr4, "note: a copy\nunattended: 2/10\n");
    fake.signed_now(&b.key, &b.name, "coordinator", Kind::Report, t4, &copy);

    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    // the verify results are in the comments that retro reads anyway
    assert_eq!(fake.requests().len() - from, plain_reads);
    let text = &o.stdout;
    assert!(
        text.contains("\nReview modes (verify results by how they were judged; a merged ticket under the mode of its pass)\n  tool (the tool ran the checks): 1 pass(es), 0 fail(s); merged 1, came back 1 of 1 (100%), reverted 0\n  ci (the tick, Gate `ci`: CI alone decided): 0 pass(es), 0 fail(s); merged 0, came back 0 of 0, reverted 0\n  model (the unattended coordinator, stamped): 1 pass(es), 0 fail(s); merged 1, came back 0 of 1 (0%), reverted 0\n  attended (an attended coordinator: a person or an interactive model session): 1 pass(es), 2 fail(s); merged 1, came back 0 of 1 (0%), reverted 0\n  merged without a pass: merged 1, came back 0 of 1 (0%), reverted 0\n"),
        "{text}"
    );
    assert!(!text.contains(&b.name) && !text.contains(&c.name), "{text}");

    let r = report(&retro(&fake, &c.dir, &["--json"]));
    let m = &r["review_modes"];
    let rows: Vec<(&str, u64, u64, u64, u64)> = m["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            let n = |k: &str| x[k].as_u64().unwrap();
            (
                x["mode"].as_str().unwrap(),
                n("passes"),
                n("fails"),
                n("merged"),
                n("came_back"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("tool", 1, 0, 1, 1),
            ("ci", 0, 0, 0, 0),
            ("model", 1, 0, 1, 0),
            ("attended", 1, 2, 1, 0),
        ]
    );
    assert_eq!(
        m["without_pass"],
        serde_json::json!({"merged": 1, "came_back": 0, "reverted": 0})
    );
    // the merged numbers are those of the outcome
    assert_eq!(r["outcome"]["merged"], 4);
    assert_eq!(r["outcome"]["came_back"]["count"], 1);
    no_unhandled(&fake);
}

/// A typed note that reads as a note of the tool is refused in an interactive config dir: it
/// would count as a judgment of the tool in "Review modes". Nothing is written.
#[test]
fn a_typed_note_of_the_tool_is_refused_and_writes_nothing() {
    let (fake, c, b) = crew();
    let (t, _) = delivered(&fake, &c, &b, "IT retro typed tool note");
    let ts = t.to_string();
    let check_note = format!(
        "{}tests exited 1",
        crewboard::protocol::acts::TOOL_CHECK_NOTE
    );
    let before = writes(&fake);
    for argv in [
        vec![
            "verify",
            ts.as_str(),
            "--fail",
            "--body",
            check_note.as_str(),
        ],
        vec![
            "verify",
            ts.as_str(),
            "--body",
            "tick: Gate is CI only; evidence and CI checked by verify",
        ],
    ] {
        let o = fake.run(&c.dir, &argv);
        assert_eq!(o.code, 2, "{argv:?}: {}", o.all());
        assert!(
            o.stderr.contains("[rule=text-reads-as-act]")
                && o.stderr.contains("only the tool writes"),
            "{argv:?}: {}",
            o.all()
        );
    }
    assert_eq!(writes(&fake), before);
    // a note in other words passes
    let o = run_ok(&fake, &c, &["verify", &ts, "--fail", "--body", NOTE]);
    assert!(o.stdout.contains("verify FAIL"), "{}", o.all());
    no_unhandled(&fake);
}

/// A ticket whose signed messages are at the time `at`: an assignment, a `done` and a review
/// fail whose note is `note`. Returns the issue.
fn ticket_with_fail(
    fake: &FakeBoard,
    c: &Agent,
    b: &Agent,
    title: &str,
    at: i64,
    note: &str,
) -> u64 {
    let t = fake.ticket_issue(
        title,
        "Goal: a ticket with a review fail.\n",
        &["crew:work"],
    );
    let post = |who: &Agent, to: &str, kind: Kind, body: &str, at: i64| {
        let text = crate::support::board::sign_ts(&who.key, t, &who.name, to, kind, body, at);
        fake.comment_at(t, OWNER, &text, at, at);
    };
    post(
        c,
        &b.name,
        Kind::Request,
        "Assigned to you: t\ngate: g\n",
        at,
    );
    post(
        b,
        "coordinator",
        Kind::Done,
        "Done. Evidence follows.\npr: https://github.com/fake-owner/fake-repo/pull/1\nsha: abc\nci: none\n",
        at + 1,
    );
    post(
        c,
        &b.name,
        Kind::Report,
        &format!("verify: fail\nfailed: Gate check by the coordinator: {note}\n"),
        at + 2,
    );
    t
}

/// MERGE_AUTHORITY with these lines of front matter before its closing `---`.
fn authority_with(lines: &str) -> String {
    assert!(MERGE_AUTHORITY.contains("\n---\n\n"));
    MERGE_AUTHORITY.replace("\n---\n\n", &format!("\n{lines}---\n\n"))
}

/// The day of a time, `YYYY-MM-DD`.
fn day(t: i64) -> String {
    crewboard::clock::format_ts(t)[..10].to_string()
}

/// (fails, verified tickets) of the windows before and after of a JSON row of `rules`.
fn rule_numbers(row: &Value) -> ((u64, u64), (u64, u64)) {
    let n = |w: &str| {
        (
            row[w]["fails"]["count"].as_u64().unwrap(),
            row[w]["verified_tickets"].as_u64().unwrap(),
        )
    };
    (n("before"), n("after"))
}

#[test]
fn the_rules_show_a_tag_before_and_after_its_rule_and_cost_no_request() {
    let (fake, c, b) = crew();
    let d = 86_400;
    let now = crewboard::clock::now_epoch();
    // the rule took effect two days ago, at 00:00 UTC: the windows are 2 to 3 days long
    let since_day = day(now - 2 * d);
    let since = crewboard::clock::parse_ts(&format!("{since_day}T00:00:00Z")).unwrap();
    let far = ticket_with_fail(
        &fake,
        &c,
        &b,
        "IT rule far",
        since - 10 * d,
        "[formatter] far",
    );
    let before = ticket_with_fail(
        &fake,
        &c,
        &b,
        "IT rule before",
        since - d,
        "[formatter] not run",
    );
    let after = ticket_with_fail(
        &fake,
        &c,
        &b,
        "IT rule after",
        now - 600,
        "[formatter] again",
    );
    let other = ticket_with_fail(
        &fake,
        &c,
        &b,
        "IT rule other",
        now - 300,
        "[scope] too large",
    );

    // control: AUTHORITY.md without rules: no section, and the cost of a plain retro
    fake.file("AUTHORITY.md", MERGE_AUTHORITY);
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    let plain_reads = fake.requests().len() - from;
    assert!(!o.stdout.contains("\nRules ("), "{}", o.all());
    assert_eq!(
        report(&retro(&fake, &c.dir, &["--json"]))["rules"]["rows"],
        serde_json::json!([])
    );

    let review_day = day(now - d);
    fake.file(
        "AUTHORITY.md",
        &authority_with(&format!(
            "rules:\n  - tag: formatter   # the fault\n    since: {since_day}\n    review: {review_day}\n    evidence: \"#41, #44, #47\"\n    retire_when: \"no formatter fail in 30 days\"\n    rule: \"checks: fmt in every Gate\"\n  - tag: evidence\n    since: {since_day}\n    review: 2099-01-01\n    evidence: one old ticket\n    retire_when: never\n    rule: the done names the Gate part\n"
        )),
    );
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    // the rules come from the AUTHORITY.md text that retro reads anyway
    assert_eq!(fake.requests().len() - from, plain_reads);
    let text = &o.stdout;
    for want in [
        "\nRules (rules: of AUTHORITY.md, information only: crewboard enforces nothing from it; "
            .to_string(),
        format!(
            "  formatter: since {since_day}, review {review_day}, review due\n    before: 1 fail(s) in 1 verified ticket(s), "
        ),
        format!(
            "    after: 1 fail(s) in 2 verified ticket(s), {since_day}T00:00:00Z to now\n    | rule: checks: fmt in every Gate\n    | retire when: no formatter fail in 30 days\n    | evidence: #41, #44, #47\n"
        ),
        // a rule without a fail of its tag still shows; its review is not due
        format!(
            "  evidence: since {since_day}, review 2099-01-01\n    before: 0 fail(s) in 1 verified ticket(s), "
        ),
    ] {
        assert!(text.contains(&want), "missing {want:?} in:\n{text}");
    }
    assert!(!text.contains(&b.name) && !text.contains(&c.name), "{text}");

    let r = report(&retro(&fake, &c.dir, &["--json"]));
    let rows = &r["rules"]["rows"];
    assert_eq!(r["rules"]["read"], true);
    assert_eq!(rule_numbers(&rows[0]), ((1, 1), (1, 2)));
    assert_eq!(rule_numbers(&rows[1]), ((0, 1), (0, 2)));
    assert_eq!(rows[0]["before"]["fails"]["events"][0]["issue"], before);
    assert_eq!(rows[0]["after"]["fails"]["events"][0]["issue"], after);
    assert_eq!(
        (&rows[0]["review_due"], &rows[1]["review_due"]),
        (&Value::from(true), &Value::from(false))
    );
    assert_eq!(rows[0]["before"]["to"], format!("{since_day}T00:00:00Z"));
    // the far fail is in Repeated faults, not in a window of the rule
    let tags = &r["tags"]["rows"];
    // (the rows of `tags` name their tag under the key `class`)
    assert_eq!(
        (&tags[0]["class"], &tags[0]["count"]),
        (&Value::from("formatter"), &Value::from(3))
    );
    let _ = (far, other);

    // --since 1d reads from a day ago: nothing before the rule is read, and the window after
    // starts at the read; no request more than a plain retro with --since
    fake.file("AUTHORITY.md", MERGE_AUTHORITY);
    let from = fake.requests().len();
    let _ = retro(&fake, &c.dir, &["--since", "1d"]);
    let since_reads = fake.requests().len() - from;
    fake.file(
        "AUTHORITY.md",
        &authority_with(&format!(
            "rules:\n  - tag: formatter\n    since: {since_day}\n    review: {review_day}\n    evidence: e\n    retire_when: r\n    rule: x\n"
        )),
    );
    let from = fake.requests().len();
    let o = retro(&fake, &c.dir, &["--since", "1d"]);
    assert_eq!(fake.requests().len() - from, since_reads);
    assert!(
        o.stdout.contains("review due\n    before: no time in the read\n    after: 1 fail(s) in 2 verified ticket(s), "),
        "{}",
        o.all()
    );
    assert!(
        o.stdout
            .contains("; cut at the start of the read (--since)\n"),
        "{}",
        o.all()
    );
    no_unhandled(&fake);
}

#[test]
fn a_bad_rules_entry_leaves_the_report_and_names_the_refusal() {
    let (fake, c, b) = crew();
    let now = crewboard::clock::now_epoch();
    let _ = ticket_with_fail(&fake, &c, &b, "IT rule bad", now - 600, "[formatter] x");
    // the review is before the start: the front matter is refused
    fake.file(
        "AUTHORITY.md",
        &authority_with(
            "rules:\n  - tag: formatter\n    since: 2026-11-20\n    review: 2026-11-01\n    evidence: e\n    retire_when: r\n    rule: x\n",
        ),
    );
    let o = retro(&fake, &c.dir, &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("the day of the rule)\n  not read: the front matter of AUTHORITY.md is refused (authority-bad-front-matter); `crewboard start` names the cause\n"),
        "{}",
        o.all()
    );
    let r = report(&retro(&fake, &c.dir, &["--json"]));
    assert_eq!(r["rules"]["read"], false);
    assert_eq!(r["tickets"], 1);
    no_unhandled(&fake);
}
