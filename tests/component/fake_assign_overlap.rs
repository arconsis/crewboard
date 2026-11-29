//! The path check of `assign` (spec/tickets#assignment), against the fake GitHub: a ticket that
//! names a path of another open ticket in work gets a warning, the exit stays 0 and the signed
//! assignment does not change. A ticket without a shared path gets none, and a ticket without
//! paths reads no other body.

use crate::support::Req;
use crate::support::board::{Agent, FakeBoard, REPO};
use crate::support::cli::{GATE, no_unhandled, run_ok};
use crewboard::rules::Role;

/// The one request of the path check: the bodies of the other tickets in work.
fn body_reads(requests: &[Req]) -> usize {
    requests
        .iter()
        .filter(|r| r.path == "/graphql" && r.body.contains("on Issue{state body}"))
        .count()
}

#[test]
fn assign_warns_about_a_path_that_another_ticket_in_work_names_and_changes_nothing_else() {
    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let a = fake.agent("claude@fake-a", Role::Dev);
    let b = fake.agent("hermes@fake-b", Role::Dev);
    let ticket = |title: &str, lines: &str| {
        fake.ticket_issue(
            title,
            &format!("Goal: integration test ticket.\n\n{GATE}{lines}"),
            &["crew:work"],
        )
    };
    // the ticket in work: In Progress with claude
    let t1 = ticket(
        "IT first",
        "Scope: `src/ops/digest.rs` and src/ops/tickets/, not the docs\n",
    );
    run_ok(&fake, &c, &["assign", &t1.to_string(), "--to", &a.name]);
    run_ok(&fake, &a, &["take", &t1.to_string()]);

    // a file under the directory of t1: one warning line, exit 0
    let t2 = ticket(
        "IT second",
        "Pointers: src/ops/tickets/assign.rs, see #1\nGuard: tests/**\n",
    );
    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["assign", &t2.to_string(), "--to", &b.name]);
    let line = format!(
        "warning: {REPO}#{t1} also names src/ops/tickets/assign.rs (In Progress, {}); assign anyway, or order the tickets\n",
        a.name
    );
    assert!(o.stdout.contains(&line), "{}", o.all());
    assert_eq!(o.stdout.matches("also names").count(), 1, "{}", o.stdout);
    assert!(
        o.stdout
            .contains(&format!("{REPO}#{t2} assigned to {}", b.name))
    );
    assert_eq!(body_reads(&fake.requests()[from..]), 1);
    // the signed assignment holds no word of the warning
    let signed: Vec<String> = fake
        .comments_of(t2)
        .into_iter()
        .map(|(_, _, body)| body)
        .filter(|body| body.contains("Assigned to you"))
        .collect();
    assert_eq!(signed.len(), 1, "{signed:?}");
    assert!(!signed[0].contains("also names"), "{}", signed[0]);

    // paths that only start like a path of t1 or t2 (`src/ops/tickets.rs`, `src/opsx/`): no
    // warning; the other bodies are still read once
    let t3 = ticket("IT third", "Scope: src/ops/tickets.rs, `src/opsx/a.rs`\n");
    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["assign", &t3.to_string(), "--to", &b.name]);
    assert!(!o.stdout.contains("also names"), "{}", o.stdout);
    assert!(!o.stdout.contains("path check"), "{}", o.stdout);
    assert_eq!(body_reads(&fake.requests()[from..]), 1);

    // a body without a path: no warning and no read of the other bodies (control: the same
    // words in the Goal line do not count)
    let t4 = fake.ticket_issue(
        "IT fourth",
        &format!("Goal: change src/ops/digest.rs.\n\n{GATE}"),
        &["crew:work"],
    );
    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["assign", &t4.to_string(), "--to", &b.name]);
    assert!(!o.stdout.contains("also names"), "{}", o.stdout);
    assert_eq!(body_reads(&fake.requests()[from..]), 0);
    no_unhandled(&fake);
}

/// A crew with one ticket In Progress that names `src/ops/tickets/`, and a second ticket that
/// names a file under it. Returns the fake, the coordinator, the second dev, both tickets.
fn one_in_work() -> (FakeBoard, Agent, Agent, u64, u64) {
    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let a = fake.agent("claude@fake-a", Role::Dev);
    let b = fake.agent("hermes@fake-b", Role::Dev);
    let t1 = fake.ticket_issue(
        "IT first",
        &format!("Goal: g.\n\n{GATE}Scope: src/ops/tickets/\n"),
        &["crew:work"],
    );
    run_ok(&fake, &c, &["assign", &t1.to_string(), "--to", &a.name]);
    run_ok(&fake, &a, &["take", &t1.to_string()]);
    let t2 = fake.ticket_issue(
        "IT second",
        &format!("Goal: g.\n\n{GATE}Pointers:\n- src/ops/tickets/assign.rs\n"),
        &["crew:work"],
    );
    (fake, c, b, t1, t2)
}

#[test]
fn a_failed_read_of_the_other_bodies_is_a_warning_and_assign_goes_on() {
    let (fake, c, b, _t1, t2) = one_in_work();
    fake.body_read_error("Something went wrong while executing your query.");
    let o = run_ok(&fake, &c, &["assign", &t2.to_string(), "--to", &b.name]);
    let line = o
        .stdout
        .lines()
        .find(|l| {
            l.starts_with("warning: the path check could not read the other tickets in work: ")
        })
        .unwrap_or_else(|| panic!("{}", o.all()));
    assert!(line.contains("Something went wrong"), "{line}");
    assert!(!o.stdout.contains("also names"), "{}", o.stdout);
    assert!(
        o.stdout
            .contains(&format!("{REPO}#{t2} assigned to {}", b.name)),
        "{}",
        o.stdout
    );
    assert_eq!(
        fake.item_field(&fake.item_of_issue(t2).unwrap(), "Status")
            .as_deref(),
        Some("Ready")
    );
    no_unhandled(&fake);
}

#[test]
fn an_item_in_work_that_is_no_issue_names_no_path() {
    let (fake, c, b, t1, t2) = one_in_work();
    // control: the same setup warns while the item of t1 is an issue
    let (fake2, c2, b2, _, t2b) = one_in_work();
    let o = run_ok(&fake2, &c2, &["assign", &t2b.to_string(), "--to", &b2.name]);
    assert!(
        o.stdout.contains("also names src/ops/tickets/assign.rs"),
        "{}",
        o.stdout
    );
    // the item of t1 is a pull request item now: its content is no issue
    fake.make_pull_request_item(&fake.item_of_issue(t1).unwrap());
    let from = fake.requests().len();
    let o = run_ok(&fake, &c, &["assign", &t2.to_string(), "--to", &b.name]);
    assert!(!o.stdout.contains("also names"), "{}", o.stdout);
    assert!(!o.stdout.contains("path check"), "{}", o.stdout);
    assert_eq!(body_reads(&fake.requests()[from..]), 1);
    no_unhandled(&fake);
}
