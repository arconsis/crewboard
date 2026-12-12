//! `status --check` (docs/guides/owner.md#health-check), against the fake GitHub: one line per
//! problem that `status` already marks and exit 2, or one `ok` line and exit 0. A read that
//! fails keeps exit 3.

use crate::support::authority::{NEEDS_OWNER_ALL, authority_with};
use crate::support::board::{FakeBoard, INITIATIVE, Out, REGISTRY, REPO, THREAD};
use crate::support::cli::{crew, no_unhandled, run_ok, writes};
use crewboard::clock::{format_ts, now_epoch};
use crewboard::config::ConfigDir;
use crewboard::protocol::names::Kind;
use serde_json::Value;
use std::path::Path;

const RULE: &str = "status-check-failed";

fn check(fake: &FakeBoard, dir: &Path) -> Out {
    fake.run(dir, &["status", "--check"])
}

/// The lines of an unhealthy check: exit 2 with the rule, one line per problem.
fn unhealthy(o: &Out) -> Vec<&str> {
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains(RULE), "{}", o.all());
    o.stdout.lines().collect()
}

fn healthy(o: &Out) {
    assert_eq!(o.code, 0, "{}", o.all());
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(lines[0].starts_with("ok: no problem"), "{}", o.all());
}

fn json(o: &Out) -> Value {
    serde_json::from_str(o.stdout.lines().last().unwrap_or(""))
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", o.all()))
}

fn kinds(v: &Value) -> Vec<String> {
    v["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .map(|p| p["kind"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_healthy_crew_is_one_ok_line_and_exit_0_and_the_check_writes_nothing() {
    let (fake, c, _b) = crew();
    let before = writes(&fake);
    let o = check(&fake, &c.dir);
    healthy(&o);
    assert!(o.stdout.contains("2 agent(s)"), "{}", o.stdout);
    // the owner reads the same
    let owner = fake.owner_dir();
    healthy(&check(&fake, owner.path()));
    // `--json` always has the list, and it is empty here
    let o = run_ok(&fake, &c, &["status", "--json"]);
    assert_eq!(kinds(&json(&o)), Vec::<String>::new());
    let o = run_ok(&fake, &c, &["status", "--json", "--check"]);
    assert_eq!(kinds(&json(&o)), Vec::<String>::new());
    // a foreign comment on a ticket is no problem of the registry
    let t = now_epoch() - 30;
    fake.comment_at(THREAD, "mallory", "hello", t, t);
    healthy(&check(&fake, &c.dir));
    assert_eq!(writes(&fake), before);
    no_unhandled(&fake);
}

#[test]
fn a_dead_agent_is_one_line_with_the_command_and_exit_2() {
    let (fake, c, b) = crew();
    let old = now_epoch() - 4 * 3600;
    fake.set_item(&b.item_id, "Heartbeat", &format_ts(old));
    fake.age_item(&b.item_id, 4 * 3600);
    let o = check(&fake, &c.dir);
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].starts_with(&format!("agent {} is dead (last heartbeat 4h ago)", b.name))
            && lines[0].contains(&format!("crewboard stop --agent {} --force", b.name)),
        "{}",
        lines[0]
    );
    assert!(o.stderr.contains("1 problem(s)"), "{}", o.stderr);
    // the plain status keeps exit 0 for the same board
    let o = run_ok(&fake, &c, &["status"]);
    assert!(o.stdout.contains("liveness=dead"), "{}", o.stdout);
    // `--json --check`: the full status with the problem, and exit 2
    let o = fake.run(&c.dir, &["status", "--json", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    let v = json(&o);
    assert_eq!(kinds(&v), ["agent-dead"]);
    assert!(v["agents"].is_array() && v["problems"][0]["text"].is_string());
    no_unhandled(&fake);
}

#[test]
fn a_late_agent_and_a_trust_problem_are_named() {
    let (fake, c, b) = crew();
    // late: over 3 intervals (30 min), under 5
    let old = now_epoch() - 40 * 60;
    fake.set_item(&b.item_id, "Heartbeat", &format_ts(old));
    fake.age_item(&b.item_id, 40 * 60);
    let o = check(&fake, &c.dir);
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].contains(&format!("agent {} is late", b.name)),
        "{}",
        lines[0]
    );

    // a State that the registry log does not support is a trust problem
    let (fake, c, b) = crew();
    fake.set_item(&b.item_id, "State", "left");
    let o = check(&fake, &c.dir);
    let lines = unhealthy(&o);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with(&format!("trust problem: {}: item State is 'left'", b.name))),
        "{}",
        o.all()
    );
}

#[test]
fn a_foreign_comment_in_the_registry_and_a_registry_near_the_limit_are_named() {
    let (fake, c, _b) = crew();
    let t = now_epoch() - 30;
    fake.comment_at(REGISTRY, "mallory", "let me in", t, t);
    let o = check(&fake, &c.dir);
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].starts_with(&format!("1 foreign comment(s) in the registry of {REPO}"))
            && lines[0].contains("crewboard status --verbose"),
        "{}",
        lines[0]
    );

    // the registry of a new crew has 4 comments: past a warning count of 3
    let (fake, c, _b) = crew();
    let o = fake.run_env(
        &c.dir,
        &c.dir,
        &["status", "--check"],
        &[("CREWBOARD_TEST_REGISTRY_LIMITS", "3,8,9")],
    );
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].contains("has 4 of 9 comments") && lines[0].contains("crewboard registry-move"),
        "{}",
        lines[0]
    );
}

#[test]
fn an_owner_answer_that_is_overdue_is_named() {
    let (fake, c, dev) = crew();
    fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, ""),
    );
    let t = fake.ticket_issue("IT owner wait", "Goal: x.\n\nGate: ci\n", &["crew:work"]);
    let ts = t.to_string();
    run_ok(&fake, &c, &["assign", &ts, "--to", &dev.name]);
    run_ok(&fake, &dev, &["take", &ts]);
    let item = fake.item_of_issue(t).expect("item");
    fake.set_item(&item, "Status", "Blocked");
    // control: a question of today is not overdue
    healthy(&check(&fake, &c.dir));
    fake.signed_ago(
        &dev.key,
        &dev.name,
        "owner",
        Kind::Question,
        t,
        "release now or after the freeze?",
        5 * 86_400,
    );
    let o = check(&fake, &c.dir);
    let lines = unhealthy(&o);
    assert!(
        lines.iter().any(
            |l| l.starts_with("Owner answers overdue") && l.contains(&format!("#{t} (5 days)"))
        ),
        "{}",
        o.all()
    );
}

#[test]
fn a_binary_below_the_minimum_is_a_problem_and_a_failed_read_keeps_exit_3() {
    let (fake, _c, _b) = crew();
    let owner = tempfile::tempdir().unwrap();
    std::fs::write(
        ConfigDir(owner.path().to_path_buf()).board_config_path(INITIATIVE),
        format!("min_version = \"999.0.0\"\n{}", FakeBoard::board_toml()),
    )
    .unwrap();
    let o = check(&fake, owner.path());
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].contains("is older than 999.0.0") && lines[0].contains("crewboard update"),
        "{}",
        lines[0]
    );
    let o = fake.run(owner.path(), &["status", "--json", "--check"]);
    assert_eq!(kinds(&json(&o)), ["version-too-old"]);

    // GitHub does not answer: exit 3, never the 2 of an unhealthy crew
    let plain = fake.owner_dir();
    let o = fake.run_env(
        plain.path(),
        plain.path(),
        &["status", "--check"],
        &[("CREWBOARD_API_BASE", "http://127.0.0.1:1")],
    );
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(
        o.stdout.is_empty() && !o.stderr.contains(RULE),
        "{}",
        o.all()
    );
    // a wrong combination of options is a usage error
    for other in ["--queue", "--verbose", "--agents"] {
        let o = fake.run(plain.path(), &["status", "--check", other]);
        assert_eq!(o.code, 64, "{other}: {}", o.all());
    }
}

/// The line of agent `name` in the agent list of `status`.
fn agent_line(out: &str, name: &str) -> String {
    out.lines()
        .find(|l| l.trim_start().starts_with(name))
        .unwrap_or_else(|| panic!("no agent line: {out}"))
        .to_string()
}

/// A command of a left agent is refused: the registry log ended it.
fn refused(fake: &FakeBoard, dir: &Path) {
    let o = fake.run(dir, &["poll"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("agent-left") && o.stderr.contains("the registry log ended"),
        "{}",
        o.all()
    );
}

#[test]
fn an_agent_that_left_as_the_log_says_is_no_problem() {
    let (fake, c, b) = crew();
    run_ok(&fake, &b, &["stop"]);
    assert_eq!(
        fake.item_field(&b.item_id, "State").as_deref(),
        Some("left")
    );
    // `status` shows it as a plain left agent: no UNTRUSTED word and no trust problem line
    let o = run_ok(&fake, &c, &["status"]);
    let l = agent_line(&o.stdout, &b.name);
    assert!(l.contains(" left ") && l.contains("state=left"), "{l}");
    assert!(
        !o.stdout.contains("UNTRUSTED") && !o.stdout.contains("trust problem"),
        "{}",
        o.stdout
    );
    healthy(&check(&fake, &c.dir));
    // no check is weaker: a command of the left agent is refused as before
    refused(&fake, &b.dir);

    // the item of a left agent is gone: still no problem
    let (fake, c, b) = crew();
    run_ok(&fake, &b, &["stop"]);
    fake.delete_item(&b.item_id);
    healthy(&check(&fake, &c.dir));

    // control: a left agent whose State was set back is a problem
    let (fake, c, b) = crew();
    run_ok(&fake, &b, &["stop"]);
    fake.set_item(&b.item_id, "State", "active");
    let o = check(&fake, &c.dir);
    assert!(
        unhealthy(&o).iter().any(|l| l.contains("left marker")),
        "{}",
        o.all()
    );
    // `status` names it: UNTRUSTED and the trust problem line, and its commands stay refused
    let o = run_ok(&fake, &c, &["status"]);
    assert!(
        agent_line(&o.stdout, &b.name).contains(" UNTRUSTED "),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains("trust problem: ") && o.stdout.contains("left marker"),
        "{}",
        o.stdout
    );
    refused(&fake, &b.dir);
    no_unhandled(&fake);
}

#[test]
fn watch_has_no_trust_warning_for_an_agent_that_left_as_the_log_says() {
    // the leave of b is an event for the coordinator, so the poll prints its event block
    let (fake, c, b) = crew();
    run_ok(&fake, &b, &["stop"]);
    let o = fake.run(&c.dir, &["poll"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("== [1] "), "{}", o.all());
    assert!(!o.stdout.contains("trust problem"), "{}", o.all());
    // no check is weaker: a command of the left agent is refused as before
    refused(&fake, &b.dir);

    // the JSON output is the same as before: it keeps the trust problem of the left agent
    let (fake, c, b) = crew();
    run_ok(&fake, &b, &["stop"]);
    let o = fake.run(&c.dir, &["poll", "--json"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let v = json(&o);
    let problems = v["trust_problems"].as_array().expect("trust_problems");
    assert!(
        problems.iter().any(|p| {
            let p = p.as_str().unwrap_or("");
            p.starts_with(&format!("{}: ", b.name)) && p.contains("left marker")
        }),
        "{v}"
    );

    // control: a left agent whose State was set back still gets the WARNING
    let (fake, c, b) = crew();
    run_ok(&fake, &b, &["stop"]);
    fake.set_item(&b.item_id, "State", "active");
    let o = fake.run(&c.dir, &["poll"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout
            .contains(&format!("WARNING: trust problem: {}: ", b.name))
            && o.stdout.contains("left marker"),
        "{}",
        o.all()
    );
    refused(&fake, &b.dir);
    no_unhandled(&fake);
}

#[test]
fn an_agent_below_the_minimum_is_told_to_update_not_to_start_again() {
    let (fake, _c, b) = crew();
    let owner = tempfile::tempdir().unwrap();
    std::fs::write(
        ConfigDir(owner.path().to_path_buf()).board_config_path(INITIATIVE),
        format!("min_version = \"0.0.2\"\n{}", FakeBoard::board_toml()),
    )
    .unwrap();
    // control: no agent reports a version, so the minimum names nobody
    healthy(&check(&fake, owner.path()));
    // the last start of the agent ran 0.0.1, and it is dead since (every command is refused)
    fake.set_item(
        &b.item_id,
        "Capabilities",
        "arch:arm64 os:linux crewboard:0.0.1",
    );
    let old = now_epoch() - 4 * 3600;
    fake.set_item(&b.item_id, "Heartbeat", &format_ts(old));
    fake.age_item(&b.item_id, 4 * 3600);
    let o = check(&fake, owner.path());
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].starts_with(&format!(
            "agent {} runs crewboard 0.0.1, below min_version 0.0.2",
            b.name
        )) && lines[0].contains("crewboard update")
            && !lines[0].contains("is dead"),
        "{}",
        lines[0]
    );
    let o = fake.run(owner.path(), &["status", "--json", "--check"]);
    assert_eq!(kinds(&json(&o)), ["agent-version-too-old"]);
}

#[test]
fn an_agent_with_an_unreachable_toolchain_is_named() {
    let (fake, c, b) = crew();
    fake.set_item(
        &b.item_id,
        "Capabilities",
        "arch:arm64 os:linux toolchain:unreachable",
    );
    let o = check(&fake, &c.dir);
    let lines = unhealthy(&o);
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].starts_with(&format!("agent {} cannot run the build tools", b.name)),
        "{}",
        lines[0]
    );
}
