//! The wake-failing line (docs/guides/liveness.md#failing-wakes) end to end against the fake
//! GitHub: the wake wrapper of a scheduled agent writes `wake failing: ...` into the `Doing`
//! field of its own item. `status` shows the agent as `failing`, `status --check` names it,
//! `assign` refuses it, and the coordinator gets ONE event per streak. A stale line (older than
//! the heartbeat) and a line that is not exactly the shape count for nothing.

use crate::support::board::{Agent, FakeBoard, Out};
use crate::support::cli::{crew, no_unhandled, run_ok, run_refused};
use crewboard::clock::{format_ts, now_epoch};
use serde_json::Value;

/// A heartbeat 20 minutes old: alive (late after 30 minutes with the default interval).
const HB_AGE: i64 = 1_200;

fn line(n: u32, since: i64, last: i64, rc: u8) -> String {
    format!(
        "wake failing: {n} in a row since {}, last {} exit {rc}",
        format_ts(since),
        format_ts(last)
    )
}

/// The dev `b` is alive by its heartbeat and its `Doing` value is `doing`.
fn with_doing(fake: &FakeBoard, b: &Agent, doing: &str) {
    fake.set_item(&b.item_id, "Heartbeat", &format_ts(now_epoch() - HB_AGE));
    fake.set_item(&b.item_id, "Doing", doing);
}

fn last_json(o: &Out) -> Value {
    serde_json::from_str(o.stdout.lines().last().unwrap_or(""))
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", o.all()))
}

fn agent_line<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .find(|l| l.trim_start().starts_with(name))
        .unwrap_or_else(|| panic!("no line of {name}: {text}"))
}

fn agent_json<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["agents"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"] == name))
        .unwrap_or_else(|| panic!("no agent {name}: {v}"))
}

fn events_of(o: &Out, kind: &str) -> Vec<String> {
    last_json(o)["events"]
        .as_array()
        .map_or_else(Vec::new, |a| {
            a.iter()
                .filter(|e| e["kind"] == kind)
                .map(|e| e["body"].as_str().unwrap_or("").to_string())
                .collect()
        })
}

#[test]
fn status_and_the_check_show_a_failing_agent_with_count_since_and_exit() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    let doing = line(10, now - 7_000, now - 60, 1);
    with_doing(&fake, &b, &doing);

    let o = run_ok(&fake, &c, &["status"]);
    let row = agent_line(&o.stdout, &b.name);
    assert!(row.contains("liveness=failing"), "{row}");
    assert!(
        o.stdout
            .contains(&format!("    note: {doing} (its scheduled wakes fail")),
        "{}",
        o.stdout
    );

    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v = last_json(&o);
    let a = agent_json(&v, &b.name);
    assert_eq!(a["liveness"], "failing", "{a}");
    assert_eq!(a["wake_failing"]["count"], 10, "{a}");
    assert_eq!(a["wake_failing"]["exit"], 1, "{a}");
    assert_eq!(a["wake_failing"]["since"], format_ts(now - 7_000), "{a}");
    assert_eq!(a["wake_failing"]["last"], format_ts(now - 60), "{a}");
    // the coordinator has no line: null, the field is there
    assert!(agent_json(&v, &c.name)["wake_failing"].is_null(), "{v}");

    let o = fake.run(&c.dir, &["status", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), 1, "{}", o.all());
    assert!(
        lines[0].starts_with(&format!("agent {} is failing ({doing}; ", b.name))
            && lines[0].contains("wake.log"),
        "{}",
        lines[0]
    );
    let o = fake.run(&c.dir, &["status", "--json", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert_eq!(last_json(&o)["problems"][0]["kind"], "agent-wake-failing");
    no_unhandled(&fake);
}

#[test]
fn a_stale_line_and_a_line_of_another_shape_count_for_nothing() {
    let now = now_epoch();
    let hostile = format!(
        "{}\u{1b}[2J{}",
        line(3, now - 600, now - 60, 1),
        "x".repeat(900)
    );
    for doing in [
        // older than the heartbeat: the agent ran again, the line is not cleared yet
        line(4, now - 9_000, now - HB_AGE - 60, 1),
        // fewer than 2 failed wakes, a bad exit code, extra text, control characters
        line(1, now - 600, now - 60, 1),
        line(3, now - 600, now - 60, 1).replace("exit 1", "exit 300"),
        format!("{} and more", line(3, now - 600, now - 60, 1)),
        hostile,
    ] {
        let (fake, c, b) = crew();
        with_doing(&fake, &b, &doing);
        let o = run_ok(&fake, &c, &["status"]);
        let row = agent_line(&o.stdout, &b.name);
        assert!(row.contains("liveness=alive"), "{doing:?}: {row}");
        assert!(
            !o.stdout.contains("wake failing"),
            "{doing:?}: {}",
            o.stdout
        );
        assert!(!o.stdout.contains('\u{1b}'), "{doing:?}");
        let o = fake.run(&c.dir, &["status", "--check"]);
        assert_eq!(o.code, 0, "{doing:?}: {}", o.all());
        let o = run_ok(&fake, &c, &["status", "--json"]);
        assert!(
            agent_json(&last_json(&o), &b.name)["wake_failing"].is_null(),
            "{doing:?}"
        );
    }
}

#[test]
fn assign_refuses_a_failing_agent_and_takes_it_again_after_the_line_is_gone() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    let doing = line(5, now - 3_000, now - 30, 127);
    with_doing(&fake, &b, &doing);
    let t = fake.ticket_issue("a task", "Goal: a ticket.\n\nGate: ci\n", &["crew:work"]);
    let o = run_refused(
        &fake,
        &c,
        &["assign", &t.to_string(), "--to", &b.name],
        "agent-wake-failing",
    );
    assert!(
        o.stderr
            .contains(&format!("{} is failing: {doing}", b.name))
            && o.stderr.contains("wake.log"),
        "{}",
        o.all()
    );
    // the wrapper writes the normal Doing value back: the agent takes work again
    fake.set_item(&b.item_id, "Doing", "idle");
    run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &b.name]);
    no_unhandled(&fake);
}

#[test]
fn the_coordinator_gets_one_event_per_streak() {
    let (fake, c, b) = crew();
    let now = now_epoch();
    let poll = || {
        let o = fake.run(&c.dir, &["poll", "--json"]);
        // exit 1 is "no events"
        assert!(o.code == 0 || o.code == 1, "{}", o.all());
        events_of(&o, "agent-wake-failing")
    };
    // no line: no event
    with_doing(&fake, &b, "idle");
    assert!(poll().is_empty());
    // the first sight: one event with the line and the fix
    let first = line(2, now - 1_200, now - 600, 1);
    with_doing(&fake, &b, &first);
    let ev = poll();
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert!(
        ev[0].starts_with(&format!("{} is failing: {first}", b.name)) && ev[0].contains("wake.log"),
        "{}",
        ev[0]
    );
    // the same streak, one more failed wake: no new event
    fake.set_item(&b.item_id, "Doing", &line(3, now - 1_200, now - 30, 1));
    assert!(poll().is_empty());
    // the line is cleared: nothing; a new streak later: one new event
    fake.set_item(&b.item_id, "Doing", "idle");
    assert!(poll().is_empty());
    fake.set_item(&b.item_id, "Doing", &line(2, now - 20, now - 10, 2));
    assert_eq!(poll().len(), 1);
    no_unhandled(&fake);
}
