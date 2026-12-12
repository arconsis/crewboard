//! The compact text of `status` and the GitHub reads of `status` and `resume` on a board that
//! has many agents that are gone (left as the log says, or rejected) and many closed tickets.

use crate::support::Req;
use crate::support::board::{Agent, FakeBoard, REGISTRY, THREAD, sign};
use crate::support::cli::{crew, no_unhandled, run_ok};
use crewboard::clock::{format_ts, now_epoch};
use crewboard::protocol::acts::left_body;
use crewboard::protocol::names::Kind;
use crewboard::rules::Role;
use serde_json::Value;
use std::collections::BTreeMap;

fn is_read(r: &Req) -> bool {
    r.method == "GET" || (r.path == "/graphql" && !r.body.contains("mutation"))
}

/// The reads by kind: the path without its numbers and its query, or the start of the query.
fn histogram(reqs: &[Req]) -> BTreeMap<String, usize> {
    let mut h = BTreeMap::new();
    for r in reqs.iter().filter(|r| is_read(r)) {
        let key = if r.path == "/graphql" {
            let q: String = r.body.chars().skip(10).take(70).collect();
            format!("graphql {q}")
        } else {
            let p = r.path.split('?').next().unwrap_or("");
            let p: String = p
                .split('/')
                .map(|s| if s.parse::<u64>().is_ok() { "N" } else { s })
                .collect::<Vec<_>>()
                .join("/");
            format!("GET {p}")
        };
        *h.entry(key).or_insert(0) += 1;
    }
    h
}

struct Big {
    fake: FakeBoard,
    c: Agent,
}

/// An agent that left as the log says: its signed marker and the State `left`.
fn leave(fake: &FakeBoard, a: &Agent) {
    let text = sign(
        &a.key,
        REGISTRY,
        &a.name,
        "coordinator",
        Kind::Info,
        &left_body(&a.name),
    );
    let now = now_epoch();
    fake.comment_at(REGISTRY, crate::support::board::OWNER, &text, now, now);
    fake.set_item(&a.item_id, "State", "left");
}

/// The heartbeat of an agent that went days ago.
fn old_heartbeat(fake: &FakeBoard, a: &Agent) {
    fake.set_item(
        &a.item_id,
        "Heartbeat",
        &format_ts(now_epoch() - 2 * 86_400),
    );
}

/// A board with a coordinator and two devs, `closed` closed tickets (Dropped by the owner),
/// two open tickets, `left` agents that left and `rejected` agents that the owner rejected.
fn big(left: usize, rejected: usize, closed: usize) -> Big {
    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let b = fake.agent("hermes@fake-b", Role::Dev);
    let d = fake.agent("hermes@fake-d", Role::Dev);
    for i in 0..closed + 2 {
        let t = fake.ticket_issue(
            &format!("ticket {i}"),
            "Goal: a ticket.\n\nGate: ci\n",
            &["crew:work"],
        );
        let ts = t.to_string();
        run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]);
        if i < closed {
            fake.owner_comment(t, "/crew move Dropped");
            let item = fake.item_of_issue(t).expect("item");
            fake.set_item(&item, "Status", "Dropped");
            fake.close_issue(t);
        }
    }
    for i in 0..left {
        let a = fake.agent(&format!("hermes@left-{i}"), Role::Dev);
        leave(&fake, &a);
        old_heartbeat(&fake, &a);
    }
    for i in 0..rejected {
        let a = fake.agent(&format!("hermes@rej-{i}"), Role::Dev);
        fake.owner_comment(REGISTRY, &format!("/crew reject {}", a.name));
        old_heartbeat(&fake, &a);
    }
    // `prune` removed the options of the agents that are gone
    fake.set_field_options("Agent", &[b.name.clone(), d.name.clone()]);
    fake.page_lists(100);
    fake.page_comment_feed(100);
    fake.page_issue_comments(100);
    Big { fake, c }
}

fn reads_of(big: &Big, args: &[&str]) -> (usize, BTreeMap<String, usize>, String) {
    let from = big.fake.requests().len();
    let o = run_ok(&big.fake, &big.c, args);
    let reqs = big.fake.requests();
    let h = histogram(&reqs[from..]);
    (h.values().sum(), h, o.stdout)
}

/// A dev agent that the owner approved and then rejected, days ago.
fn rejected(fake: &FakeBoard, name: &str) -> Agent {
    let a = fake.agent(name, Role::Dev);
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", a.name));
    old_heartbeat(fake, &a);
    a
}

/// A dev agent that left as the log says, days ago.
fn left(fake: &FakeBoard, name: &str) -> Agent {
    let a = fake.agent(name, Role::Dev);
    leave(fake, &a);
    old_heartbeat(fake, &a);
    a
}

/// The agent rows of the text: the lines between the heading `agents (...)` and the empty line.
fn agent_rows(text: &str) -> Vec<&str> {
    text.lines()
        .skip_while(|l| !l.starts_with("agents ("))
        .skip(1)
        .take_while(|l| !l.is_empty())
        .collect()
}

fn row_of<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    agent_rows(text)
        .into_iter()
        .find(|l| l.trim_start().starts_with(name))
}

#[test]
fn the_default_text_counts_the_agents_that_are_gone_and_all_lists_them() {
    let (fake, c, b) = crew();
    let gone_left = left(&fake, "hermes@left-a");
    let gone_rejected = rejected(&fake, "hermes@rej-a");
    // joined, wrote a message, never approved, rejected: its message is an `unknown-sender`
    let never = fake.joined("hermes@rej-b");
    fake.signed(
        &never.key,
        &never.name,
        &b.name,
        Kind::Info,
        THREAD,
        "hello",
    );
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", never.name));
    // rejected, and its item is deleted: a registry note and an id that cannot be read
    let deleted = rejected(&fake, "hermes@rej-c");
    fake.delete_item(&deleted.item_id);
    fake.null_missing_items();
    let gone = [&gone_left, &gone_rejected, &never, &deleted];

    let o = run_ok(&fake, &c, &["status"]);
    let text = &o.stdout;
    assert!(text.contains("\nagents (2 of 6):\n"), "{text}");
    let rows = agent_rows(text);
    assert_eq!(rows.len(), 3, "{text}");
    assert!(row_of(text, &c.name).is_some() && row_of(text, &b.name).is_some());
    assert_eq!(
        rows[2], "  gone: 4 agents (left 1, rejected 3); show them with --all",
        "{text}"
    );
    for a in gone {
        assert!(!text.contains(&a.name), "{} is listed: {text}", a.name);
        assert!(
            !text.contains(&a.item_id),
            "{} is listed: {text}",
            a.item_id
        );
    }
    // the lines that exist only because of these agents are counted
    for line in [
        "security events: 1 (",
        "  unknown-sender of gone agents, from before they went: 1; show them with --all",
        "registry notes of gone agents: 1; show them with --all",
        "item ids that cannot be read at all: (1 of gone agents; show them with --all)",
    ] {
        assert!(text.contains(line), "{line} missing: {text}");
    }
    assert!(!text.contains("registry note: "), "{text}");

    // `--all` lists every agent and every line, as `status` did before
    let o = run_ok(&fake, &c, &["status", "--all"]);
    let all = &o.stdout;
    assert!(all.contains("\nagents (6):\n"), "{all}");
    assert_eq!(agent_rows(all).len(), 6, "{all}");
    assert!(!all.contains("gone"), "{all}");
    assert!(
        row_of(all, &gone_left.name).is_some_and(|l| l.contains(" left ")),
        "{all}"
    );
    for a in [&gone_rejected, &never, &deleted] {
        assert!(
            row_of(all, &a.name).is_some_and(|l| l.contains(" REJECTED ")),
            "{all}"
        );
    }
    for line in [
        format!("claiming from={} at ", never.name),
        format!(
            "registry note: {}: agent item {}",
            deleted.name, deleted.item_id
        ),
        format!("item ids that cannot be read at all: {}\n", deleted.item_id),
    ] {
        assert!(all.contains(&line), "{line} missing: {all}");
    }

    // the JSON has every agent and every old field, and names the agents that the text counts
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["agents"].as_array().unwrap().len(), 6, "{v}");
    assert_eq!(v["gone_agents"]["count"], 4, "{v}");
    assert_eq!(v["gone_agents"]["left"], 1, "{v}");
    assert_eq!(v["gone_agents"]["rejected"], 3, "{v}");
    let mut names: Vec<&str> = gone.iter().map(|a| a.name.as_str()).collect();
    names.sort();
    assert_eq!(v["gone_agents"]["names"], serde_json::json!(names), "{v}");
    assert_eq!(v["security_event_count"], 1, "{v}");
    assert_eq!(v["registry_notes"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["unreadable_item_ids"].as_array().unwrap().len(), 1, "{v}");
    for key in JSON_KEYS {
        assert!(v.get(key).is_some(), "{key} missing: {v}");
    }
    // an agent that is gone is no problem of the health check
    let o = run_ok(&fake, &c, &["status", "--check"]);
    assert!(o.stdout.starts_with("ok: no problem"), "{}", o.all());
    no_unhandled(&fake);
}

/// Every key of `status --json` of 0.26.4.
const JSON_KEYS: [&str; 29] = [
    "initiative",
    "project",
    "board_config_differs",
    "heartbeat_interval_s",
    "agents",
    "tickets",
    "owner_answers_overdue",
    "status_log_mismatches",
    "late",
    "late_github_reads",
    "ready_warnings",
    "multiple_in_progress",
    "pull_requests",
    "items_known_by_id_missing_from_listing",
    "items_listed",
    "agent_options",
    "unreadable_item_ids",
    "foreign_comments",
    "security_event_count",
    "security_event_list",
    "foreign_comment_list",
    "comments_scanned",
    "trust_problems",
    "registry_notes",
    "registry",
    "crewboard_version",
    "min_version",
    "problems",
    "maintainers",
];

#[test]
fn a_board_without_a_gone_agent_has_the_text_of_before() {
    let (fake, c, _b) = crew();
    let plain = run_ok(&fake, &c, &["status"]).stdout;
    let all = run_ok(&fake, &c, &["status", "--all"]).stdout;
    assert!(plain.contains("\nagents (2):\n"), "{plain}");
    assert!(!plain.contains("gone"), "{plain}");
    // the two runs differ only in the seconds of the heartbeat age and in the rate limit
    assert_eq!(plain.lines().count(), all.lines().count(), "{plain}\n{all}");
    let v: Value = serde_json::from_str(&run_ok(&fake, &c, &["status", "--json"]).stdout).unwrap();
    assert_eq!(v["gone_agents"]["count"], 0, "{v}");
    assert_eq!(v["gone_agents"]["names"], serde_json::json!([]), "{v}");
    // `--all` is a flag of the board text only
    for other in ["--queue", "--agents", "--check"] {
        let o = fake.run(&c.dir, &["status", "--all", other]);
        assert_eq!(o.code, 64, "{other}: {}", o.all());
    }
}

#[test]
fn an_agent_that_is_gone_and_has_an_open_problem_stays_in_the_default_text() {
    let (fake, c, b) = crew();
    // control: one agent of each kind with no open problem is counted
    let quiet_left = left(&fake, "hermes@left-quiet");
    let quiet_rejected = rejected(&fake, "hermes@rej-quiet");

    // 1. a left marker, and the State was set back: UNTRUSTED with its trust problem
    let back = left(&fake, "hermes@left-back");
    fake.set_item(&back.item_id, "State", "active");
    // 2. rejected while a ticket still names it
    let holder = fake.agent("hermes@rej-holder", Role::Dev);
    let t = fake.ticket_issue("held", "Goal: a ticket.\n\nGate: ci\n", &["crew:work"]);
    run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &holder.name]);
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", holder.name));
    old_heartbeat(&fake, &holder);
    // 3. left while a ticket still names it
    let left_holder = fake.agent("hermes@left-holder", Role::Dev);
    let t2 = fake.ticket_issue("held 2", "Goal: a ticket.\n\nGate: ci\n", &["crew:work"]);
    run_ok(
        &fake,
        &c,
        &["assign", &t2.to_string(), "--to", &left_holder.name],
    );
    leave(&fake, &left_holder);
    old_heartbeat(&fake, &left_holder);
    // 4. rejected, and its heartbeat is fresh: something may still run under its name
    let running = fake.agent("hermes@rej-running", Role::Dev);
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", running.name));
    // 5. rejected and quiet on the board, but a message under its name came after the reject
    let after = rejected(&fake, "hermes@rej-after");
    fake.signed(
        &after.key,
        &after.name,
        &b.name,
        Kind::Info,
        THREAD,
        "still here",
    );
    // 6. not gone at all: a join that waits for the owner, and an agent that the owner stopped
    let pending = fake.joined("hermes@pending");
    let stopped = fake.agent("hermes@stopped", Role::Dev);
    fake.owner_comment(REGISTRY, &format!("/crew stop {}", stopped.name));
    old_heartbeat(&fake, &stopped);

    let o = run_ok(&fake, &c, &["status"]);
    let text = &o.stdout;
    assert!(
        text.contains("  gone: 3 agents (left 1, rejected 2); show them with --all\n"),
        "{text}"
    );
    for a in [&quiet_left, &quiet_rejected] {
        assert!(row_of(text, &a.name).is_none(), "{text}");
    }
    let word = |a: &Agent, w: &str| {
        let row = row_of(text, &a.name).unwrap_or_else(|| panic!("{} hidden: {text}", a.name));
        assert!(row.contains(&format!(" {w} ")), "{w}: {row}");
    };
    word(&back, "UNTRUSTED");
    assert!(
        text.contains(&format!("trust problem: {}: ", back.name)),
        "{text}"
    );
    word(&holder, "REJECTED");
    word(&left_holder, "left");
    word(&running, "REJECTED");
    word(&pending, "pending");
    word(&stopped, "trusted");
    // 5: the agent is counted, its event after the reject is listed
    assert!(row_of(text, &after.name).is_none(), "{text}");
    assert!(
        text.contains(&format!("  unknown-sender {}", crate::support::board::REPO))
            && text.contains(&format!("claiming from={} at ", after.name)),
        "{text}"
    );
    assert!(!text.contains("unknown-sender of gone agents"), "{text}");
    // the health check still names the agent whose State was set back
    let o = fake.run(&c.dir, &["status", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stdout.contains(&back.name), "{}", o.all());
    no_unhandled(&fake);
}

/// The reads of `status` and of `resume` (coordinator) on a board with 3 agents that left, 3
/// rejected agents and 3 closed tickets. A change of a count goes into the table with a reason.
const STATUS_READS: usize = 14;
// 6 less than 0.26.4: `resume` reads the registry and the agent items 3 times, not 6 times
// (the selftest of `start` uses the read of `start`; one read after `start`, not two)
const RESUME_READS: usize = 24;

#[test]
fn status_and_resume_read_what_they_read_before_and_all_costs_no_read() {
    let big = big(3, 3, 3);
    let (status, _, _) = reads_of(&big, &["status"]);
    let (all, _, _) = reads_of(&big, &["status", "--all"]);
    let (resume, h, _) = reads_of(&big, &["resume"]);
    assert_eq!(
        (status, all, resume),
        (STATUS_READS, STATUS_READS, RESUME_READS),
        "(status, status --all, resume); resume: {h:#?}"
    );
    no_unhandled(&big.fake);
}

#[test]
#[ignore = "a measurement: slow"]
fn measure_the_reads_of_status_and_resume_on_a_big_board() {
    let n = |k: &str, d: usize| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let big = big(n("CB_LEFT", 40), n("CB_REJECTED", 160), n("CB_CLOSED", 300));
    for args in [&["status"][..], &["status", "--all"][..], &["resume"][..]] {
        let t = std::time::Instant::now();
        let (reads, h, out) = reads_of(&big, args);
        println!(
            "== {args:?}: {reads} reads, {} bytes, {} ms",
            out.len(),
            t.elapsed().as_millis()
        );
        for (k, v) in &h {
            println!("{v:>5}  {k}");
        }
        if out.len() < 6000 {
            println!("{out}");
        }
    }
    assert!(
        big.fake.unhandled().is_empty(),
        "{:?}",
        big.fake.unhandled()
    );
}
