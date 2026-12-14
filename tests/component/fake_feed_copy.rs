//! The local copy of the comment feed (spec/events#the-local-copy-of-the-feed): `status` reads
//! the whole feed of a repo one time, keeps the raw comments in the config dir, and then reads
//! only the changes. These tests pin what that costs, that the comments are judged again at
//! each call, that a comment that was deleted leaves at the next full read, that a file that is
//! not usable is written again, that `--full`, `--check` and `audit` read GitHub, and that the
//! commands that decide never read the file.

use crate::fake_feed_windows::{cost, feed_reads, ghost_message, ids_of, noise};
use crate::support::authority::AUTHORITY;
use crate::support::board::{Agent, FakeBoard, INITIATIVE, OWNER, REGISTRY, REPO, THREAD, sign_ts};
use crate::support::cli::{GATE, crew, no_unhandled, run_ok};
use crewboard::clock::{format_ts, now_epoch, parse_ts};
use crewboard::protocol::names::Kind;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const DAY: i64 = 86_400;

/// The file of the copy of the fake repo in the config dir of `who`.
fn copy_file(who: &Agent) -> PathBuf {
    copy_file_in(&who.dir)
}

/// The file of the copy of the fake repo in the config dir `dir`.
fn copy_file_in(dir: &Path) -> PathBuf {
    dir.join("state")
        .join("feed")
        .join("fake-owner.fake-repo.json")
}

fn copy_json(who: &Agent) -> Value {
    serde_json::from_slice(&std::fs::read(copy_file(who)).expect("the copy")).expect("JSON")
}

fn status_json(fake: &FakeBoard, who: &Agent, more: &[&str]) -> Value {
    let args: Vec<&str> = ["status", "--json"].iter().chain(more).copied().collect();
    serde_json::from_str(&run_ok(fake, who, &args).stdout).expect("status --json")
}

/// The `feed:` line of the text of `status`.
fn feed_line(fake: &FakeBoard, who: &Agent, more: &[&str]) -> String {
    let args: Vec<&str> = ["status"].iter().chain(more).copied().collect();
    let o = run_ok(fake, who, &args);
    let lines: Vec<&str> = o
        .stdout
        .lines()
        .filter(|l| l.starts_with("feed: "))
        .collect();
    assert_eq!(lines.len(), 1, "one feed line: {}", o.all());
    lines[0].to_string()
}

/// A comment of a foreign account in the copy of `who` that GitHub does not have: `at` is its
/// time. The entry has the fields of the file format.
fn plant(who: &Agent, id: u64, issue: u64, author: &str, body: &str, at: i64) {
    let mut v = copy_json(who);
    v["comments"].as_array_mut().expect("comments").push(json!({
        "id": id, "issue": issue, "author": author, "author_id": 4242,
        "created": format_ts(at), "updated": format_ts(at), "body": body,
        "url": "", "node_id": ""}));
    std::fs::write(copy_file(who), v.to_string()).expect("write the copy");
}

#[test]
fn a_warm_status_on_6000_comments_costs_one_feed_request() {
    let (fake, c, b) = crew();
    fake.feed_etags();
    let _ = fake.poll_json(&b);
    let poll_before = cost(&fake, &b, &["poll"]);
    let start = now_epoch() - 60 * DAY;
    let first = ghost_message(&fake, &c, start - 10);
    let talk = fake.ticket_issue("old talk", "Talk.\n", &[]);
    for i in 0..6000 {
        fake.comment_at(talk, "mallory", "x", start + 10 * i, start + 10 * i);
    }
    let last = ghost_message(&fake, &c, now_epoch() - 2 * DAY);

    // cold: the windowed read of the whole feed, and the copy is written
    let from = fake.requests().len();
    let cold = status_json(&fake, &c, &[]);
    let (cold_all, cold_feed) = (fake.requests().len() - from, feed_reads(&fake, from));
    assert!((60..=62).contains(&cold_feed), "{cold_feed} feed reads");
    assert_eq!(cold["feed"]["cached"], false);
    assert_eq!(cold["feed"]["last_full_read"], Value::Null);
    assert_eq!(
        cold["comments_scanned"],
        copy_json(&c)["comments"].as_array().unwrap().len()
    );

    // warm, nothing changed: one request for the changes; the second time it is conditional
    // and GitHub answers 304
    let mut warm = Vec::new();
    for round in 0..2 {
        let from = fake.requests().len();
        let v = status_json(&fake, &c, &[]);
        let (all, feed) = (fake.requests().len() - from, feed_reads(&fake, from));
        assert_eq!(feed, 1, "round {round}: {feed} feed reads");
        assert!(
            all <= cold_all - cold_feed + 1,
            "round {round}: {all} requests"
        );
        let read = fake.requests()[from..]
            .iter()
            .find(|r| r.path.contains("/issues/comments?"))
            .cloned()
            .expect("the feed read");
        assert_eq!(read.if_none_match.is_some(), round == 1, "round {round}");
        assert!(!read.path.contains("since=1970"), "{}", read.path);
        assert_eq!(v["feed"]["cached"], true);
        assert!(v["feed"]["last_full_read"].is_string(), "{}", v["feed"]);
        // the same comments, judged the same
        for key in ["security_event_list", "foreign_comment_list"] {
            assert_eq!(ids_of(&v, key), ids_of(&cold, key), "{key}");
        }
        for key in [
            "comments_scanned",
            "security_event_count",
            "foreign_comments",
        ] {
            assert_eq!(v[key], cold[key], "{key}");
        }
        assert!(ids_of(&v, "security_event_list").contains(&first));
        assert!(ids_of(&v, "security_event_list").contains(&last));
        warm.push(all);
    }

    // `poll` costs what it cost before the copy was there, and it wrote no copy
    assert_eq!(cost(&fake, &b, &["poll"]), poll_before);
    assert!(!copy_file(&b).exists());

    // warm, 10 new comments: one request, and all 10 are judged
    let now = now_epoch();
    let new: Vec<u64> = (0..10)
        .map(|_| fake.comment_at(talk, "mallory", "new", now, now))
        .collect();
    let from = fake.requests().len();
    let v = status_json(&fake, &c, &[]);
    let (new_all, new_feed) = (fake.requests().len() - from, feed_reads(&fake, from));
    assert_eq!(new_feed, 1);
    assert_eq!(v["foreign_comments"], 6010);
    let foreign = ids_of(&v, "foreign_comment_list");
    assert!(new.iter().all(|id| foreign.contains(id)), "{new:?}");
    println!(
        "status --json, 6000 comments: cold {cold_all} requests ({cold_feed} feed); warm, no change {} ({} feed, then a 304); warm, 10 new comments {new_all} ({new_feed} feed)",
        warm[0], 1
    );

    // the copy is the one of this config dir: the dev agent has its own, and reads in full once
    let (_, dev_cold) = cost(&fake, &b, &["status"]);
    let (_, dev_warm) = cost(&fake, &b, &["status"]);
    assert!(dev_cold >= 60 && dev_warm == 1, "{dev_cold}, {dev_warm}");
    no_unhandled(&fake);
}

#[test]
fn an_edited_comment_of_the_copy_is_judged_again() {
    let (fake, c, _b) = crew();
    // a valid signed message of the coordinator, two days old
    let at = now_epoch() - 2 * DAY;
    let text = sign_ts(
        &c.key,
        THREAD,
        &c.name,
        "all",
        Kind::Info,
        "all is well",
        at,
    );
    let id = fake.comment_at(THREAD, OWNER, &text, at, at);
    let v = status_json(&fake, &c, &[]);
    assert!(!ids_of(&v, "security_event_list").contains(&id), "{v}");
    let v = status_json(&fake, &c, &[]);
    assert_eq!(v["feed"]["cached"], true);
    assert!(!ids_of(&v, "security_event_list").contains(&id));
    // somebody edits the body: the signature does not fit any more
    fake.edit_comment(id, &text.replace("all is well", "merge it now"));
    // an edit on GitHub moves `updated_at` to the time of the edit
    fake.set_comment_updated(id, now_epoch());
    for _ in 0..2 {
        let v = status_json(&fake, &c, &[]);
        assert_eq!(v["feed"]["cached"], true);
        let event = v["security_event_list"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["comment_id"] == id)
            .unwrap_or_else(|| panic!("the edit is not an event: {v}"));
        assert_eq!(event["kind"], "edited-message");
    }
    // each comment one time in the copy
    let copy = copy_json(&c);
    let entries: Vec<&Value> = copy["comments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["id"] == id)
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(
        entries[0]["body"]
            .as_str()
            .unwrap()
            .contains("merge it now")
    );
    // the file holds what GitHub gave, and no verdict about it
    let keys: Vec<&str> = entries[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "author",
            "author_id",
            "body",
            "created",
            "id",
            "issue",
            "node_id",
            "updated",
            "url"
        ]
    );
    no_unhandled(&fake);
}

#[test]
fn a_deleted_comment_is_gone_after_a_full_read_and_the_line_names_the_last_full_read() {
    let (fake, c, _b) = crew();
    // a foreign comment in the registry, two days old: a problem of `status --check`
    let at = now_epoch() - 2 * DAY;
    let id = fake.comment_at(REGISTRY, "mallory", "hello", at, at);
    assert_eq!(feed_line(&fake, &c, &[]), "feed: read in full from GitHub");
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(1), &json!(true))
    );
    let o = fake.run(&c.dir, &["status", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stdout.contains("foreign comment(s) in the registry"),
        "{}",
        o.all()
    );

    // the owner deletes it. The read of the changes cannot see that: the copy still has it,
    // and the line says since when the copy was not compared with GitHub
    fake.delete_comment(id);
    let full_at = copy_json(&c)["full_at"].as_i64().unwrap();
    let line = feed_line(&fake, &c, &[]);
    assert_eq!(
        line,
        format!(
            "feed: cached; last full read {}. A comment that was deleted after that time can still count; `crewboard status --full` reads all comments again",
            format_ts(full_at)
        )
    );
    let v = status_json(&fake, &c, &[]);
    assert_eq!(v["foreign_comments"], 1);
    assert_eq!(v["feed"]["last_full_read"], format_ts(full_at));
    // `--check` decides with its exit code: it reads GitHub in full, and is right at once
    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["status", "--check"]);
    assert!(o.stdout.starts_with("ok: no problem"), "{}", o.all());
    assert!(
        fake.requests()[from..]
            .iter()
            .any(|r| r.path.contains("since=1970-01-01T00:00:00Z"))
    );
    // and its read is the new copy
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(0), &json!(true))
    );

    // the same with `--full` (the comment is a day old: a full read is how the copy got it)
    let at = now_epoch() - DAY;
    let id = fake.comment_at(THREAD, "mallory", "hello again", at, at);
    assert_eq!(status_json(&fake, &c, &["--full"])["foreign_comments"], 1);
    fake.delete_comment(id);
    assert_eq!(status_json(&fake, &c, &[])["foreign_comments"], 1);
    let v = status_json(&fake, &c, &["--full"]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(0), &json!(false))
    );
    assert_eq!(
        feed_line(&fake, &c, &["--full"]),
        "feed: read in full from GitHub"
    );
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(0), &json!(true))
    );

    // a comment of the last minutes that is deleted is gone at the next read: the read of the
    // changes is complete from its start time on
    let now = now_epoch();
    let id = fake.comment_at(THREAD, "mallory", "young", now, now);
    assert_eq!(status_json(&fake, &c, &[])["foreign_comments"], 1);
    fake.delete_comment(id);
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(0), &json!(true))
    );

    // a copy whose full read is 24 hours old is not used: the next `status` reads in full
    let at = now_epoch() - DAY;
    let id = fake.comment_at(THREAD, "mallory", "old", at, at);
    assert_eq!(status_json(&fake, &c, &["--full"])["foreign_comments"], 1);
    fake.delete_comment(id);
    assert_eq!(status_json(&fake, &c, &[])["foreign_comments"], 1);
    let mut copy = copy_json(&c);
    let old = now_epoch() - 24 * 3600 - 5;
    (copy["full_at"], copy["read_at"]) = (json!(old), json!(old));
    std::fs::write(copy_file(&c), copy.to_string()).unwrap();
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(0), &json!(false))
    );
    assert!(copy_json(&c)["full_at"].as_i64().unwrap() > old);
    no_unhandled(&fake);
}

#[test]
fn a_damaged_an_old_version_and_a_foreign_repo_copy_is_written_again() {
    let (fake, c, _b) = crew();
    let at = now_epoch() - 2 * DAY;
    fake.comment_at(THREAD, "mallory", "hello", at, at);
    let v = status_json(&fake, &c, &[]);
    assert_eq!(v["foreign_comments"], 1);
    let good = copy_json(&c);
    assert_eq!((&good["version"], &good["repo"]), (&json!(1), &json!(REPO)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(copy_file(&c))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "the copy is private");
    }
    // each bad file also holds a comment that GitHub does not have: nothing of it may count
    let mut with_ghost = good.clone();
    with_ghost["comments"].as_array_mut().unwrap().push(json!({
        "id": 999_999, "issue": THREAD, "author": "mallory", "author_id": 4242,
        "created": format_ts(at), "updated": format_ts(at), "body": "ghost",
        "url": "", "node_id": ""}));
    let changed = |f: &dyn Fn(&mut Value)| {
        let mut v = with_ghost.clone();
        f(&mut v);
        v.to_string()
    };
    let text = with_ghost.to_string();
    let cases: Vec<(&str, String, &str)> = vec![
        ("cut", text[..text.len() / 2].to_string(), "not valid"),
        ("no JSON", "not a copy".to_string(), "not valid"),
        (
            "old version",
            changed(&|v| v["version"] = json!(0)),
            "format version 0",
        ),
        (
            "new version",
            changed(&|v| v["version"] = json!(2)),
            "format version 2",
        ),
        (
            "other repo",
            changed(&|v| v["repo"] = json!("fake-owner/other")),
            "another repo",
        ),
        (
            "a verdict",
            changed(&|v| v["comments"][0]["trusted"] = json!(true)),
            "not valid",
        ),
        // a read time in the future (a changed file, or a host clock that was ahead): the
        // next `status` must write over it, or every read stays a full read until that time
        (
            "read time ahead",
            changed(&|v| {
                let t = json!(now_epoch() + 7 * DAY);
                (v["full_at"], v["read_at"]) = (t.clone(), t);
            }),
            "bad read times",
        ),
        // the reason is printed: a field name of the file must not reach the terminal as it is
        (
            "control characters",
            changed(&|v| v["\u{1b}[2Jgone"] = json!(1)),
            "unknown field `?[2Jgone`",
        ),
        (
            "a time after now",
            changed(&|v| v["comments"][0]["updated"] = json!(format_ts(now_epoch() + 3600))),
            "a time after now",
        ),
    ];
    for (name, bytes, why) in cases {
        std::fs::write(copy_file(&c), bytes).unwrap();
        let from = fake.requests().len();
        let v = status_json(&fake, &c, &[]);
        assert_eq!(v["foreign_comments"], 1, "{name}: the ghost counts");
        assert_eq!(v["feed"]["cached"], false, "{name}");
        let note = v["feed"]["notes"][0]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            note.starts_with(&format!("{REPO}: the local copy was not usable: "))
                && note.contains(why),
            "{name}: {note}"
        );
        assert!(
            fake.requests()[from..]
                .iter()
                .any(|r| r.path.contains("since=1970-01-01T00:00:00Z")),
            "{name}: no full read"
        );
        // the new file is good: the next read uses it
        let v = status_json(&fake, &c, &[]);
        assert_eq!(
            (&v["feed"]["cached"], &v["feed"]["notes"]),
            (&json!(true), &json!([])),
            "{name}"
        );
        assert_eq!(v["foreign_comments"], 1, "{name}");
        assert_eq!(copy_json(&c)["comments"], good["comments"], "{name}");
    }
    // control: the ghost in a file without a fault DOES count, so the loop above can fail.
    // This is the limit of a local file; `--full` and `audit` do not read it
    std::fs::write(copy_file(&c), with_ghost.to_string()).unwrap();
    assert_eq!(status_json(&fake, &c, &[])["foreign_comments"], 2);
    let line = feed_line(&fake, &c, &[]);
    assert!(line.starts_with("feed: cached; last full read "), "{line}");
    no_unhandled(&fake);
}

#[test]
fn full_check_and_audit_read_github_and_not_the_copy() {
    let (fake, c, _b) = crew();
    let at = now_epoch() - 2 * DAY;
    fake.comment_at(THREAD, "mallory", "hello", at, at);
    assert_eq!(status_json(&fake, &c, &[])["foreign_comments"], 1);
    let scanned = |v: &Value| v["comments_scanned"].as_u64().unwrap();
    let real = scanned(&status_json(&fake, &c, &[]));

    // a comment in the copy that GitHub does not have, in the registry: plain `status` counts it
    plant(&c, 999_999, REGISTRY, "mallory", "ghost", at);
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (v["foreign_comments"].as_u64(), scanned(&v)),
        (Some(2), real + 1)
    );

    // `audit` reads GitHub and leaves the file as it is
    let before = std::fs::read(copy_file(&c)).unwrap();
    let o = run_ok(&fake, &c, &["audit", "--json", "--initiative", INITIATIVE]);
    let report: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(report["report"]["scanned"].as_u64(), Some(real), "{report}");
    assert_eq!(
        std::fs::read(copy_file(&c)).unwrap(),
        before,
        "audit wrote the copy"
    );

    // `--check`: the ghost in the registry is no problem, because it is not on GitHub
    plant(&c, 999_998, REGISTRY, "mallory", "ghost 2", at);
    let o = run_ok(&fake, &c, &["status", "--check"]);
    assert!(o.stdout.starts_with("ok: no problem"), "{}", o.all());
    // its read replaced the copy: the ghosts are gone
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (v["foreign_comments"].as_u64(), scanned(&v)),
        (Some(1), real)
    );

    // `--full`
    plant(&c, 999_997, THREAD, "mallory", "ghost 3", at);
    assert_eq!(status_json(&fake, &c, &[])["foreign_comments"], 2);
    plant(&c, 999_996, THREAD, "mallory", "ghost 4", at);
    let v = status_json(&fake, &c, &["--full"]);
    assert_eq!(
        (v["foreign_comments"].as_u64(), scanned(&v)),
        (Some(1), real)
    );
    assert_eq!(
        v["feed"],
        json!({"cached": false, "last_full_read": null, "notes": []})
    );
    no_unhandled(&fake);
}

/// A copy in the config dir of `who` that would change what a reader of it sees: an old foreign
/// comment, and a fresh valid message of the coordinator `c` to all agents. GitHub has neither.
fn poison(fake: &FakeBoard, who: &Agent, c: &Agent) -> Vec<u8> {
    run_ok(fake, who, &["status"]);
    let now = now_epoch();
    plant(who, 999_999, THREAD, "mallory", "ghost", now - 2 * DAY);
    let order = sign_ts(
        &c.key,
        THREAD,
        &c.name,
        "all",
        Kind::Info,
        "stop all work",
        now - 5,
    );
    plant(who, 999_998, THREAD, OWNER, &order, now - 5);
    std::fs::read(copy_file(who)).unwrap()
}

#[test]
fn the_commands_that_decide_never_read_the_copy() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let body = format!("Goal: test the readers.\n\n{GATE}CI: none\n");
    let t1 = fake
        .ticket_issue("IT copy merge", &body, &["crew:work"])
        .to_string();
    let t2 = fake.ticket_issue("IT copy close", &body, &["crew:work"]);
    let t3 = fake
        .ticket_issue("IT copy refusal", &body, &["crew:work"])
        .to_string();
    let _ = fake.poll_json(&b);
    let _ = fake.poll_json(&c);

    // control: a reader of the copy sees the planted comments
    let planted_b = poison(&fake, &b, &c);
    let v = status_json(&fake, &b, &[]);
    assert_eq!(
        v["foreign_comments"], 1,
        "the planted comment does not count: {v}"
    );
    assert_ne!(
        std::fs::read(copy_file(&b)).unwrap(),
        planted_b,
        "`status` writes the copy"
    );
    let planted_b = poison(&fake, &b, &c);
    let planted_c = poison(&fake, &c, &c);

    // the dev agent: `poll` and `watch` show no message that is only in the copy. Control: a
    // message of the same kind that IS on GitHub is shown
    let now = now_epoch();
    let real = sign_ts(
        &c.key,
        THREAD,
        &c.name,
        "all",
        Kind::Info,
        "a real note",
        now,
    );
    fake.comment_at(THREAD, OWNER, &real, now, now);
    let (events, _) = fake.poll_json(&b);
    assert!(events.to_string().contains("a real note"), "{events}");
    assert!(!events.to_string().contains("stop all work"), "{events}");
    let o = fake.run(
        &b.dir,
        &["watch", "--timeout", "1s", "--interval", "1s", "--json"],
    );
    assert!(
        o.code <= 1 && !o.stdout.contains("stop all work"),
        "{}",
        o.all()
    );

    // the flow of one ticket to Done: assign, take, done, verify, merge
    run_ok(&fake, &c, &["assign", &t1, "--to", &b.name]);
    let _ = fake.poll_json(&b);
    run_ok(&fake, &b, &["take", &t1]);
    let pr = fake.pr_for(t1.parse().unwrap(), &b.name);
    run_ok(
        &fake,
        &b,
        &["done", &t1, "--pr", &pr.url, "--sha", &pr.head],
    );
    let o = run_ok(&fake, &c, &["verify", &t1]);
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    let o = run_ok(&fake, &c, &["merge", &t1]);
    assert!(o.stdout.contains("merged"), "{}", o.all());
    // a close after a merge by the owner
    run_ok(&fake, &c, &["assign", &t2.to_string(), "--to", &b.name]);
    let _ = fake.poll_json(&b);
    run_ok(&fake, &b, &["take", &t2.to_string()]);
    let pr2 = fake.pr_for(t2, &b.name);
    fake.cross_reference(t2, pr2.number);
    fake.merge_pr(pr2.number);
    fake.close_issue(t2);
    let _ = fake.poll_json(&c);
    run_ok(&fake, &c, &["close", &t2.to_string()]);
    // refusals: a ticket that is not assigned to the agent, and a verify without a `done`
    let o = fake.run(&b.dir, &["take", &t3]);
    assert_eq!(o.code, 2, "{}", o.all());
    let o = fake.run(&c.dir, &["verify", &t3]);
    assert_eq!(o.code, 2, "{}", o.all());
    let _ = fake.poll_json(&c);
    run_ok(&fake, &c, &["status", "--agents"]);
    assert!(fake.run(&b.dir, &["mine"]).code <= 1);

    // nobody wrote the files, and no planted message reached a comment or the board
    assert_eq!(
        std::fs::read(copy_file(&b)).unwrap(),
        planted_b,
        "the copy of the dev changed"
    );
    assert_eq!(
        std::fs::read(copy_file(&c)).unwrap(),
        planted_c,
        "the copy of the coordinator changed"
    );
    no_unhandled(&fake);
}

#[test]
fn two_status_runs_at_once_leave_a_good_copy() {
    let (fake, c, _b) = crew();
    let start = now_epoch() - 30 * DAY;
    let ids = noise(&fake, 300, start, 1);
    for round in 0..3 {
        // a new comment before each round: every run has a change to merge
        let now = now_epoch();
        fake.comment_at(THREAD, "mallory", &format!("round {round}"), now, now);
        std::thread::scope(|s| {
            let (fake, c) = (&fake, &c);
            let runs: Vec<_> = [
                &["status"][..],
                &["status", "--json"],
                &["status", "--full"],
                &["status"],
            ]
            .into_iter()
            .map(|args| s.spawn(move || fake.run(&c.dir, args)))
            .collect();
            for r in runs {
                let o = r.join().expect("a status run");
                assert_eq!(o.code, 0, "round {round}: {}", o.all());
            }
        });
        // the file is one whole copy: it parses, and the next read uses it without a note
        let copy = copy_json(&c);
        assert_eq!(copy["version"], 1);
        let v = status_json(&fake, &c, &[]);
        assert_eq!(
            (&v["feed"]["cached"], &v["feed"]["notes"]),
            (&json!(true), &json!([]))
        );
        assert_eq!(v["foreign_comments"], 300 + round + 1);
        let have = copy_json(&c);
        let have: Vec<u64> = have["comments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_u64().unwrap())
            .collect();
        assert!(ids.iter().all(|id| have.contains(id)), "round {round}");
        let mut unique = have.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            have.len(),
            "round {round}: a comment two times"
        );
    }
    // no temp file and no other file is left next to the copy
    let mut names: Vec<String> = std::fs::read_dir(copy_file(&c).parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "fake-owner.fake-repo.json",
            "fake-owner.fake-repo.json.lock"
        ]
    );
    // a time of the file is a time: the read times parse
    let copy = copy_json(&c);
    assert!(copy["full_at"].as_i64().unwrap() <= copy["read_at"].as_i64().unwrap());
    assert!(parse_ts(copy["comments"][0]["updated"].as_str().unwrap()).is_some());
    no_unhandled(&fake);
}

#[test]
fn a_feed_of_more_than_400_pages_is_read_with_progress_lines_and_then_from_the_copy() {
    let (fake, c, _b) = crew();
    // 1 comment per page: 450 comments are 450 pages, past the bound of a read from a cursor
    noise(&fake, 450, now_epoch() - 30 * DAY, 1);
    fake.page_comment_feed(1);
    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["foreign_comments"], 450);
    assert!(feed_reads(&fake, from) > 450);
    // one line for each 50 pages (the count takes pages of 100 comments)
    let lines: Vec<&str> = o
        .stderr
        .lines()
        .filter(|l| l.starts_with(&format!("reading the comment feed of {REPO}: ")))
        .collect();
    assert!(lines.len() >= 8, "{}", o.all());
    assert_eq!(
        lines[0],
        format!("reading the comment feed of {REPO}: 5000 comments so far")
    );
    // warm: the copy, and one page of changes
    let from = fake.requests().len();
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(450), &json!(true))
    );
    // (the comments that the crew made in the last minutes, one on each page)
    let warm = feed_reads(&fake, from);
    assert!(warm < 40, "{warm} feed reads");
    // `audit` reads in full and passes 400 pages too
    let o = run_ok(&fake, &c, &["audit", "--json", "--initiative", INITIATIVE]);
    let report: Value = serde_json::from_str(&o.stdout).unwrap();
    assert!(
        report["report"]["scanned"].as_u64().unwrap() >= 450,
        "{report}"
    );
    no_unhandled(&fake);
}

/// A valid signed `done` of the dev `b` for ticket `t` with the PR `pr`, as text.
fn done_text(b: &Agent, t: u64, pr: &crate::support::board::Pull, at: i64) -> String {
    let body = format!(
        "Done. PLANTED-EVIDENCE follows.\npr: {}\nsha: {}\nci: none\n",
        pr.url, pr.head
    );
    sign_ts(&b.key, t, &b.name, "coordinator", Kind::Done, &body, at)
}

#[test]
fn a_done_that_is_only_in_the_copy_changes_no_decision() {
    let (fake, c, b) = crew();
    fake.file("AUTHORITY.md", AUTHORITY);
    let body = format!("Goal: test the readers.\n\n{GATE}CI: none\n");
    let t = fake.ticket_issue("IT copy planted done", &body, &["crew:work"]);
    let ts = t.to_string();
    run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]);
    let _ = fake.poll_json(&b);
    run_ok(&fake, &b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    // the board says Review, and GitHub has no `done`: only the copy of the coordinator has one
    fake.set_item(&fake.item_of_issue(t).unwrap(), "Status", "Review");
    run_ok(&fake, &c, &["status"]);
    let at = now_epoch() - 2 * 3600;
    let done = done_text(&b, t, &pr, at);
    plant(&c, 999_999, t, OWNER, &done, at);
    let planted = std::fs::read(copy_file(&c)).unwrap();

    // control 1: the report of `status` reads the copy, and there the `done` counts
    let v = status_json(&fake, &c, &[]);
    let row = v["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ticket"] == format!("{REPO}#{t}"))
        .unwrap()
        .clone();
    assert!(
        row["review_done_at"].is_string(),
        "the planted done does not count in status: {row}"
    );
    std::fs::write(copy_file(&c), &planted).unwrap();

    // the commands that decide read GitHub: no `done`, so they refuse, and they write nothing
    let writes = crate::support::cli::writes_but_heartbeat(&fake);
    for args in [&["verify", &ts][..], &["merge", &ts], &["close", &ts]] {
        let o = fake.run(&c.dir, args);
        assert_eq!(o.code, 2, "{args:?}: {}", o.all());
        assert!(
            !o.all().contains("PLANTED-EVIDENCE"),
            "{args:?}: {}",
            o.all()
        );
    }
    assert_eq!(crate::support::cli::writes_but_heartbeat(&fake), writes);
    assert!(!fake.pr_now(pr.number).0, "the PR was merged");
    // `tick`, `retro` and the event readers do not show it
    for args in [
        &["tick"][..],
        &["retro"],
        &["retro", "--json"],
        &["poll", "--json"],
        &["mine"],
    ] {
        let o = fake.run(&c.dir, args);
        assert!(
            !o.all().contains("PLANTED-EVIDENCE"),
            "{args:?}: {}",
            o.all()
        );
        println!("{args:?} with a planted copy: exit {}", o.code);
    }
    assert_eq!(
        std::fs::read(copy_file(&c)).unwrap(),
        planted,
        "a command wrote the copy"
    );

    // control 2: the same `done` ON GitHub does change the decision
    fake.comment_at(t, OWNER, &done, at, at);
    let o = run_ok(&fake, &c, &["verify", &ts]);
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    no_unhandled(&fake);
}

#[test]
fn tick_does_not_verify_or_merge_from_a_done_that_is_only_in_the_copy() {
    use crate::support::headless::{Hub, PR, SHA, Scenario, TICKET};
    // a CI-only ticket in Review with a green run, and AUTHORITY.md lets the coordinator merge:
    // with a signed `done` on GitHub, `tick` verifies and merges it
    let h = Hub::new(Scenario {
        body: "Goal: fix it\nGate: ci\n",
        may_merge: true,
        ci_green: true,
    });
    let dir = h.headless_dir.path();
    // GitHub has no `done`: the one of the scenario is deleted
    let on_github: Vec<u64> = h
        .board
        .comments_of(TICKET)
        .into_iter()
        .filter(|(_, _, body)| body.contains("Done. Evidence follows."))
        .map(|(id, _, _)| id)
        .collect();
    assert_eq!(on_github.len(), 1, "the `done` of the scenario");
    h.board.delete_comment(on_github[0]);
    // the copy of the headless coordinator has a valid one, with the evidence of the real PR.
    // It is two hours old, so a read of the changes does not drop it
    let o = h.headless(&["status"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let at = now_epoch() - 2 * 3600;
    let done = sign_ts(
        &h.dev.key,
        TICKET,
        &h.dev.name,
        &h.coord.name,
        Kind::Done,
        &format!(
            "Done. Evidence follows.\npr: https://github.com/{REPO}/pull/{PR}\nsha: {SHA}\nci: https://github.com/{REPO}/actions/runs/9002\n"
        ),
        at,
    );
    let file = copy_file_in(dir);
    let mut copy: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    copy["comments"].as_array_mut().unwrap().push(json!({
        "id": 999_999, "issue": TICKET, "author": OWNER, "author_id": 4242,
        "created": format_ts(at), "updated": format_ts(at), "body": done,
        "url": "", "node_id": ""}));
    std::fs::write(&file, copy.to_string()).unwrap();
    let planted = std::fs::read(&file).unwrap();

    // control 1: the report of `status` reads the copy, and there the `done` counts
    let o = h.headless(&["status", "--json"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["feed"]["cached"], true, "{}", v["feed"]);
    let row = v["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ticket"] == format!("{REPO}#{TICKET}"))
        .unwrap_or_else(|| panic!("no row of the ticket: {v}"))
        .clone();
    assert!(
        row["review_done_at"].is_string(),
        "the planted done does not count in status: {row}"
    );
    std::fs::write(&file, &planted).unwrap();

    // `tick` reads GitHub: there is no `done`, so it does not verify and does not merge, and
    // it writes nothing
    let writes = h.writes().len();
    for round in 0..2 {
        let o = h.headless(&["tick"]);
        assert_eq!(o.code, 0, "round {round}: {}", o.all());
        assert!(
            !o.stdout.contains("verify PASS") && !o.stdout.contains("merged"),
            "round {round}: {}",
            o.all()
        );
        assert!(!h.merged(), "round {round}: the PR was merged");
        assert_eq!(
            h.status_of_ticket().as_deref(),
            Some("Review"),
            "round {round}"
        );
        assert_eq!(h.writes().len(), writes, "round {round}: tick wrote");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            planted,
            "round {round}: tick wrote the copy"
        );
    }

    // control 2: the same `done` ON GitHub: `tick` verifies and merges
    h.board.comment_at(TICKET, OWNER, &done, at, at);
    let o = h.headless(&["tick"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("merged"), "{}", o.all());
    assert!(h.merged());
    assert_eq!(h.status_of_ticket().as_deref(), Some("Done"));
    assert!(h.board.unhandled().is_empty(), "{:?}", h.board.unhandled());
}

#[test]
fn the_read_of_the_whole_feed_stops_before_it_uses_up_the_request_budget() {
    let (fake, c, b) = crew();
    let _ = fake.poll_json(&b);
    // 1 comment per page: 130 comments are 130 pages; the first step is after 50 pages
    noise(&fake, 130, now_epoch() - 30 * DAY, 1);
    fake.page_comment_feed(1);

    // enough budget: the progress line names what is left
    fake.feed_budget(4000);
    let o = run_ok(&fake, &c, &["status", "--full"]);
    assert!(
        o.stderr.contains(&format!(
            "reading the comment feed of {REPO}: 5000 comments so far (4000 REST requests left)"
        )),
        "{}",
        o.all()
    );
    let copy = std::fs::read(copy_file(&c)).unwrap();

    // below the reserve of 500: the read stops at its first step, with exit 3
    fake.feed_budget(499);
    for args in [
        &["status", "--full"][..],
        &["status", "--check"],
        &["audit", "--initiative", INITIATIVE],
    ] {
        let from = fake.requests().len();
        let o = fake.run(&c.dir, args);
        assert_eq!(o.code, 3, "{args:?}: {}", o.all());
        assert!(o.stdout.is_empty(), "{args:?}: {}", o.all());
        assert!(
            o.stderr.contains(&format!(
                "request budget: the read of the comment feed of {REPO} stopped after 50 pages: the account has 499 REST requests left until 2030-01-01T00:00:00Z, and this read keeps 500 for the other commands of the crew"
            )) && o.stderr.contains("Nothing was changed."),
            "{args:?}: {}",
            o.all()
        );
        assert_eq!(feed_reads(&fake, from), 50, "{args:?}");
    }
    // the copy of the earlier read is as it was, and a read of the changes still works: it is
    // short, and it has no such stop
    assert_eq!(std::fs::read(copy_file(&c)).unwrap(), copy);
    let v = status_json(&fake, &c, &[]);
    assert_eq!(
        (&v["foreign_comments"], &v["feed"]["cached"]),
        (&json!(130), &json!(true))
    );
    // and so do the readers with a cursor
    assert_eq!(
        fake.run(&b.dir, &["poll"]).code.min(1),
        fake.poll_json(&b).1.min(1)
    );
    assert!(fake.poll_json(&b).1 <= 1);
    no_unhandled(&fake);
}
