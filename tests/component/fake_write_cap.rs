//! The write cap of a wake, `max_writes_per_wake` of AUTHORITY.md
//! (spec/agents#write-cap-per-wake), against the fake GitHub of `tests/support/board.rs`.
//!
//! A command of a wake child (`CREWBOARD_WAKE=1`, the count file in `CREWBOARD_WAKE_WRITES`)
//! counts its board writes into the file. At the cap the next command is refused with
//! `wake-write-cap` before its first write, its own `State` included. One `ask` per wake on a
//! ticket assigned to the agent still goes out. Outside a wake nothing is counted, and a
//! coordinator is never counted.

use crate::support::authority::{NEEDS_OWNER_ALL, authority_with};
use crate::support::board::{Agent, FakeBoard, Out};
use crate::support::cli::{GATE, crew, run_ok, writes};
use crate::support::headless::{Hub, Scenario, TICKET};
use std::path::{Path, PathBuf};

/// A crew whose AUTHORITY.md has `max_writes_per_wake: <cap>`, and a ticket of the dev that
/// the coordinator assigned (outside a wake). Returns the ticket number and its board item.
fn crew_with_cap(cap: u32) -> (FakeBoard, Agent, Agent, String, String) {
    let (fake, c, b) = crew();
    fake.file(
        "AUTHORITY.md",
        &authority_with(
            "fake-owner",
            NEEDS_OWNER_ALL,
            &format!("max_writes_per_wake: {cap}\n"),
        ),
    );
    let body = format!("{GATE}CI: none\n");
    let t = fake.ticket_issue("IT write cap", &body, &["crew:work"]);
    let ts = t.to_string();
    run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]);
    let item = fake.item_of_issue(t).expect("ticket item");
    (fake, c, b, ts, item)
}

/// The count file of a wake in a fresh dir, as the wake leaves it: empty, or with `text`.
fn count_file(text: &str) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("wake-writes");
    std::fs::write(&f, text).unwrap();
    (d, f)
}

/// The lines of the count file: the writes and the escape marker.
fn lines(f: &Path) -> Vec<String> {
    std::fs::read_to_string(f)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The counted writes in the count file (every line but the escape marker).
fn counted(f: &Path) -> usize {
    lines(f)
        .iter()
        .filter(|l| !l.starts_with("escape "))
        .count()
}

fn escapes(f: &Path) -> usize {
    lines(f).iter().filter(|l| l.starts_with("escape ")).count()
}

/// Run `args` as `who` in a wake child with the count file `f`.
fn in_wake(fake: &FakeBoard, who: &Agent, f: &Path, args: &[&str]) -> Out {
    fake.run_env(
        &who.dir,
        &who.dir,
        args,
        &[
            ("CREWBOARD_WAKE", "1"),
            ("CREWBOARD_WAKE_WRITES", f.to_str().unwrap()),
        ],
    )
}

fn assert_cap_refused(o: &Out) {
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("[rule=wake-write-cap]"), "{}", o.all());
}

fn status(fake: &FakeBoard, item: &str) -> Option<String> {
    fake.item_field(item, "Status")
}

#[test]
fn a_write_at_the_cap_is_refused_and_one_ask_per_wake_ends_in_blocked() {
    let (fake, _c, b, ts, item) = crew_with_cap(2);
    let (_d, f) = count_file("");
    // take: the signed ack and the Status move count; the own item (Doing) does not
    let o = in_wake(&fake, &b, &f, &["take", &ts]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(counted(&f), 2, "{:?}", lines(&f));
    assert_eq!(status(&fake, &item).as_deref(), Some("In Progress"));
    // at the cap: block is refused before its first write
    let _ = fake.poll_json(&b);
    let before = writes(&fake);
    let o = in_wake(
        &fake,
        &b,
        &f,
        &["block", &ts, "--why", "stuck on the layout"],
    );
    assert_cap_refused(&o);
    for part in [
        "this wake made 2 board writes",
        "max_writes_per_wake of AUTHORITY.md is 2",
        "once per wake",
        "crewboard ask <n>",
        "on a ticket in another status the question goes out and the status stays",
        "The next wake starts at 0",
    ] {
        assert!(o.stderr.contains(part), "{part}: {}", o.all());
    }
    assert_eq!(writes(&fake), before, "the refused block wrote something");
    assert_eq!(lines(&f).len(), 2);
    assert_eq!(status(&fake, &item).as_deref(), Some("In Progress"));
    // the escape: a question to the owner on the own ticket goes out and moves it to Blocked
    let o = in_wake(&fake, &b, &f, &["ask", &ts, "--body", "Which layout?"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(status(&fake, &item).as_deref(), Some("Blocked"));
    assert!(
        fake.comments_of(ts.parse().unwrap())
            .iter()
            .any(|(_, _, body)| body.contains("kind=question") && body.contains("to=owner")),
        "a question to the owner"
    );
    assert!(counted(&f) > 2, "the writes of the escape count too");
    assert_eq!(escapes(&f), 1, "{:?}", lines(&f));
    // a second ask at the cap in the same wake is refused: the escape is used
    let _ = fake.poll_json(&b);
    let before = writes(&fake);
    let n = lines(&f).len();
    let o = in_wake(&fake, &b, &f, &["ask", &ts, "--body", "And the colors?"]);
    assert_cap_refused(&o);
    assert!(o.stderr.contains("used already"), "{}", o.all());
    assert_eq!(writes(&fake), before);
    assert_eq!(lines(&f).len(), n);
    // a message is refused too; after the wake emptied the count file (a new wake) it goes out
    let say = [
        "say",
        ts.as_str(),
        "--to",
        "coordinator",
        "--kind",
        "info",
        "--body",
        "waiting for the owner",
    ];
    assert_cap_refused(&in_wake(&fake, &b, &f, &say));
    std::fs::write(&f, "").unwrap();
    let o = in_wake(&fake, &b, &f, &say);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(lines(&f).len(), 1);
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}

#[test]
fn the_escape_ask_goes_out_on_an_own_ticket_in_review_and_keeps_its_status() {
    let (fake, _c, b, ts, item) = crew_with_cap(1);
    run_ok(&fake, &b, &["take", &ts]);
    let pr = fake.pr_for(ts.parse().unwrap(), &b.name);
    let _ = fake.poll_json(&b);
    run_ok(
        &fake,
        &b,
        &["done", &ts, "--pr", &pr.url, "--sha", &pr.head],
    );
    assert_eq!(status(&fake, &item).as_deref(), Some("Review"));
    let _ = fake.poll_json(&b);
    let (_d, f) = count_file("1 POST a\n2 POST b\n");
    let o = in_wake(&fake, &b, &f, &["ask", &ts, "--body", "Release go?"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(status(&fake, &item).as_deref(), Some("Review"));
    assert!(
        fake.comments_of(ts.parse().unwrap())
            .iter()
            .any(|(_, _, body)| body.contains("kind=question") && body.contains("Release go?")),
        "the question to the owner"
    );
    assert_eq!(escapes(&f), 1, "{:?}", lines(&f));
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}

#[test]
fn stop_pause_and_resume_at_the_cap_leave_no_write_at_all() {
    let (fake, _c, b, _ts, _item) = crew_with_cap(1);
    let (_d, f) = count_file("1 POST a\n");
    let state = |fake: &FakeBoard| fake.item_field(&b.item_id, "State");
    let _ = fake.poll_json(&b);
    for cmd in ["pause", "stop"] {
        let before = writes(&fake);
        let o = in_wake(&fake, &b, &f, &[cmd]);
        assert_cap_refused(&o);
        assert_eq!(writes(&fake), before, "{cmd} wrote something");
        assert_eq!(state(&fake).as_deref(), Some("active"), "{cmd}");
    }
    // resume: the agent is paused outside the wake, and its resume in the wake is refused
    run_ok(&fake, &b, &["pause"]);
    assert_eq!(state(&fake).as_deref(), Some("paused"));
    let _ = fake.poll_json(&b);
    let before = writes(&fake);
    assert_cap_refused(&in_wake(&fake, &b, &f, &["resume"]));
    assert_eq!(writes(&fake), before, "resume wrote something");
    assert_eq!(state(&fake).as_deref(), Some("paused"));
    // control: below the cap the same resume goes out and its writes count
    std::fs::write(&f, "").unwrap();
    let o = in_wake(&fake, &b, &f, &["resume"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(state(&fake).as_deref(), Some("active"));
    assert!(counted(&f) >= 1, "{:?}", lines(&f));
    assert_eq!(escapes(&f), 0);
}

#[test]
fn outside_a_wake_nothing_is_counted_and_a_cap_that_cannot_start_says_so() {
    let (fake, _c, b, ts, item) = crew_with_cap(1);
    let (_d, f) = count_file("1 POST a\n2 POST b\n3 POST c\n");
    // the count file alone, without CREWBOARD_WAKE: no count, no cap
    let o = fake.run_env(
        &b.dir,
        &b.dir,
        &["take", &ts],
        &[("CREWBOARD_WAKE_WRITES", f.to_str().unwrap())],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(lines(&f).len(), 3);
    assert!(!o.stderr.contains("write cap"), "{}", o.all());
    assert_eq!(status(&fake, &item).as_deref(), Some("In Progress"));
    // twin: the same count file in a wake refuses the next write
    let _ = fake.poll_json(&b);
    assert_cap_refused(&in_wake(&fake, &b, &f, &["block", &ts, "--why", "stuck"]));
    assert_eq!(lines(&f).len(), 3);
    // a count file that is missing: the cap is off for the command, and stderr says so
    let gone = f.with_file_name("gone");
    let say = [
        "say",
        ts.as_str(),
        "--to",
        "coordinator",
        "--kind",
        "info",
        "--body",
        "still on it",
    ];
    let o = in_wake(&fake, &b, &gone, &say);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains("write cap off: the count file") && o.stderr.contains("is missing"),
        "{}",
        o.all()
    );
    assert!(!gone.exists());
}

#[test]
fn a_coordinator_is_never_counted_and_a_dev_is() {
    const CI_ONLY: &str = "Goal: fix it\nGate: ci\n";
    let h = Hub::new(Scenario {
        body: CI_ONLY,
        may_merge: true,
        ci_green: true,
    });
    h.set_authority_extra("max_writes_per_wake: 1\n");
    let (_d, f) = count_file("1 POST a\n2 POST b\n");
    let env = [
        ("CREWBOARD_WAKE", std::ffi::OsStr::new("1")),
        ("CREWBOARD_WAKE_WRITES", f.as_os_str()),
    ];
    // control: the dev in a wake child with that count file is refused
    let _ = h.run(&h.dev.dir, &["poll"]);
    let before = h.writes().len();
    let o = h.run_env(
        &h.dev.dir,
        &[
            "say",
            &TICKET.to_string(),
            "--to",
            "coordinator",
            "--kind",
            "info",
            "--body",
            "waiting",
        ],
        &env,
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("[rule=wake-write-cap]"), "{}", o.all());
    assert_eq!(h.writes().len(), before);
    // a coordinator keeps its own daily caps: the gate is its Role, not a headless key, so the
    // interactive config dir (no headless key) in the same wake child is not counted either
    let o = h.run_env(&h.coord.dir, &["verify", &TICKET.to_string()], &env);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    assert!(h.writes().len() > before);
    assert_eq!(lines(&f).len(), 2);
}
