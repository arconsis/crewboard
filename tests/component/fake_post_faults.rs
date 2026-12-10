//! Two faults around the signed post of a command, against the fake GitHub.
//!
//! 1. The clock of the host is wrong. Every reader refuses a message whose signed time is
//!    outside the replay window (more than 5 min after or 15 min before the creation time that
//!    GitHub gives the comment), and the sender saw a success. Now the sender compares the two
//!    times: a warning over half of a limit, a failure (exit 4) outside the window.
//! 2. A write fails after the post. The error says that the message is posted and what
//!    finishes the command, and it keeps its exit code.

use crate::support::board::{Agent, FakeBoard};
use crate::support::cli::{GATE, crew, item_in, run_ok};

fn assigned(fake: &FakeBoard, c: &Agent, b: &Agent, title: &str) -> (u64, String) {
    assigned_at(fake, c, b, title, "10")
}

/// [`assigned`] with the queue position `order`.
fn assigned_at(fake: &FakeBoard, c: &Agent, b: &Agent, title: &str, order: &str) -> (u64, String) {
    let t = fake.ticket_issue(
        title,
        &format!("Goal: test ticket.\n\n{GATE}CI: none\n"),
        &["crew:work"],
    );
    let item = item_in(&run_ok(
        fake,
        c,
        &["assign", &t.to_string(), "--to", &b.name, "--order", order],
    ));
    // the agent reads its events before it acts on the ticket
    let _ = fake.poll_json(b);
    (t, item)
}

/// GitHub stamps every new comment `secs` before the clock of this host: the host is ahead.
fn host_ahead(fake: &FakeBoard, secs: i64) {
    fake.post_late(-secs);
}

#[test]
fn say_and_take_fail_when_the_host_clock_is_outside_the_replay_window() {
    let (fake, c, b) = crew();
    let (t, item) = assigned(&fake, &c, &b, "IT clock ahead");
    let ts = t.to_string();
    host_ahead(&fake, 400);
    let before = fake.comments_of(t).len();
    let o = fake.run(
        &b.dir,
        &[
            "say",
            &ts,
            "--to",
            "coordinator",
            "--kind",
            "info",
            "--body",
            "hello",
        ],
    );
    assert_eq!(o.code, 4, "{}", o.all());
    assert!(
        o.stderr.contains("is posted in")
            && o.stderr
                .contains("every reader will refuse it (replayed-message)")
            && o.stderr.contains("the message was signed 6 min")
            && o.stderr
                .contains("after the time that GitHub gave the comment (limit 5 min)")
            && o.stderr
                .contains("Compare the clock of this host with a time server")
            && o.stderr.contains("do not run the command again now")
            && !o.stderr.contains("Set the clock"),
        "{}",
        o.all()
    );
    // the message is posted, as the text says
    assert_eq!(fake.comments_of(t).len(), before + 1);
    // `take` goes through the same check, and it stops before the Status write
    let o = fake.run(&b.dir, &["take", &ts]);
    assert_eq!(o.code, 4, "{}", o.all());
    assert!(
        o.stderr.contains("every reader will refuse it"),
        "{}",
        o.all()
    );
    assert_eq!(fake.item_field(&item, "Status").as_deref(), Some("Ready"));
    // the clock is right again: the same command passes
    host_ahead(&fake, 0);
    let o = run_ok(&fake, &b, &["take", &ts]);
    assert!(!o.stderr.contains("clock"), "{}", o.all());
    assert_eq!(
        fake.item_field(&item, "Status").as_deref(),
        Some("In Progress")
    );
}

#[test]
fn after_a_park_a_failed_status_write_names_the_take_without_interrupt() {
    let (fake, c, b) = crew();
    let (first, first_item) = assigned_at(&fake, &c, &b, "IT the ticket in hand", "20");
    run_ok(&fake, &b, &["take", &first.to_string()]);
    let (second, second_item) = assigned_at(&fake, &c, &b, "IT the urgent ticket", "1");
    let ss = second.to_string();
    let interrupt = ["take", ss.as_str(), "--interrupt", "--why", "urgent"];
    // the park is done (Blocked), then the Status write of the take fails
    fake.fail_select_write(Some("In Progress"));
    let o = fake.run(&b.dir, &interrupt);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "To finish, run `crewboard take {second}` again without --interrupt (it posts the message again)"
        )),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.item_field(&first_item, "Status").as_deref(),
        Some("Blocked")
    );
    fake.fail_select_write(None);
    // the same command is refused now, and the command that the text names finishes
    let o = fake.run(&b.dir, &interrupt);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("interrupt-nothing-to-park"),
        "{}",
        o.all()
    );
    run_ok(&fake, &b, &["take", &ss]);
    assert_eq!(
        fake.item_field(&second_item, "Status").as_deref(),
        Some("In Progress")
    );
}

#[test]
fn a_skew_over_half_a_limit_is_a_warning_and_the_command_passes() {
    let (fake, c, b) = crew();
    let (t, _) = assigned(&fake, &c, &b, "IT clock near");
    let ts = t.to_string();
    let say = |body: &str| {
        fake.run(
            &b.dir,
            &[
                "say",
                &ts,
                "--to",
                "coordinator",
                "--kind",
                "info",
                "--body",
                body,
            ],
        )
    };
    // 200 s ahead: over half of 5 min, inside the window
    host_ahead(&fake, 200);
    let o = say("one");
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains("warning: the message was signed 3 min")
            && o.stderr
                .contains("If it is right, the fault is at GitHub: do not change the clock"),
        "{}",
        o.all()
    );
    // 600 s behind: over half of 15 min, inside the window
    host_ahead(&fake, -600);
    let o = say("two");
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains("warning: the message was signed 10 min")
            && o.stderr.contains("(limit 15 min)"),
        "{}",
        o.all()
    );
    // a small skew: no word about the clock
    host_ahead(&fake, 60);
    let o = say("three");
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!o.stderr.contains("clock"), "{}", o.all());
}

#[test]
fn a_failed_status_write_after_the_post_says_that_the_message_is_posted_and_how_to_finish() {
    let (fake, c, b) = crew();
    let (t, item) = assigned(&fake, &c, &b, "IT write fails after the post");
    let ts = t.to_string();
    let posted = |o: &crate::support::board::Out, finish: &str| {
        assert_eq!(o.code, 3, "{}", o.all());
        assert!(
            o.stderr.contains("is posted in")
                && o.stderr.contains("but a later step failed: ")
                && o.stderr.contains(finish),
            "{}",
            o.all()
        );
    };
    // take: the ack is posted, the Status write fails
    fake.fail_select_write(Some("In Progress"));
    let n = fake.comments_of(t).len();
    let o = fake.run(&b.dir, &["take", &ts]);
    posted(
        &o,
        "To finish, run the same `crewboard take` command again (it posts the message again)",
    );
    assert_eq!(fake.comments_of(t).len(), n + 1, "the ack is posted");
    assert_eq!(fake.item_field(&item, "Status").as_deref(), Some("Ready"));
    // the command that the text names finishes
    fake.fail_select_write(None);
    let _ = fake.poll_json(&b);
    run_ok(&fake, &b, &["take", &ts]);

    // block: the message is posted, the Status write fails
    fake.fail_select_write(Some("Blocked"));
    let o = fake.run(&b.dir, &["block", &ts, "--why", "need a decision"]);
    posted(
        &o,
        "To finish, run the same `crewboard block` command again (it posts the message again)",
    );
    // ask: the question is posted, the move to Blocked fails
    let o = fake.run(&b.dir, &["ask", &ts, "--body", "Which layout?"]);
    posted(
        &o,
        "To finish, run the same `crewboard ask` command again (it posts the question again)",
    );
    assert_eq!(
        fake.item_field(&item, "Status").as_deref(),
        Some("In Progress")
    );
    fake.fail_select_write(None);
    run_ok(&fake, &b, &["block", &ts, "--why", "need a decision"]);
    assert_eq!(fake.item_field(&item, "Status").as_deref(), Some("Blocked"));
}

#[test]
fn a_failed_status_write_after_the_done_message_names_the_same_done_command() {
    let (fake, c, b) = crew();
    let (t, item) = assigned(&fake, &c, &b, "IT done write fails");
    let ts = t.to_string();
    run_ok(&fake, &b, &["take", &ts]);
    let pr = fake.pr_for(t, &b.name);
    let _ = fake.poll_json(&b);
    fake.fail_select_write(Some("Review"));
    let o = fake.run(&b.dir, &["done", &ts, "--pr", &pr.url]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(
        o.stderr.contains("is posted in")
            && o.stderr.contains(
                "The delivery is not complete. To finish, run the same `crewboard done` command again (it posts the message again)"
            ),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.item_field(&item, "Status").as_deref(),
        Some("In Progress")
    );
    fake.fail_select_write(None);
    run_ok(&fake, &b, &["done", &ts, "--pr", &pr.url]);
    assert_eq!(fake.item_field(&item, "Status").as_deref(), Some("Review"));
}
