//! The daily digest of the headless `tick` (spec/agents#headless-coordinator, 8a), against the
//! fake GitHub: one project status update per day when `daily_digest` of AUTHORITY.md is on,
//! with facts of the tick and a health value by rule.

use crate::support::authority::{NEEDS_OWNER_ALL, authority_with};
use crate::support::board::{Agent, FakeBoard, Out};
use crewboard::clock::{format_ts, now_epoch};
use crewboard::rules::Role;

struct Case {
    fake: FakeBoard,
    coord: Agent,
    dev: Agent,
    headless: tempfile::TempDir,
}

/// A board with one ticket In Progress and a headless copy of the coordinator.
fn case(extra: &str) -> Case {
    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let dev = fake.agent("hermes@fake-b", Role::Dev);
    fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, extra),
    );
    let t = fake
        .ticket_issue("IT digest", "Goal: x.\n\nGate: ci\n", &["crew:work"])
        .to_string();
    assert_eq!(fake.run(&c.dir, &["assign", &t, "--to", &dev.name]).code, 0);
    assert_eq!(fake.run(&dev.dir, &["take", &t]).code, 0);
    let headless = tempfile::tempdir().unwrap();
    crate::support::headless::copy_headless(&c, headless.path());
    Case {
        fake,
        coord: c,
        dev,
        headless,
    }
}

fn tick(k: &Case) -> Out {
    let o = k.fake.run(k.headless.path(), &["tick"]);
    assert_eq!(o.code, 0, "{}", o.all());
    o
}

#[test]
fn the_tick_posts_one_digest_per_day_with_the_counts_and_the_health() {
    let k = case("daily_digest: true\n");
    let o = tick(&k);
    assert!(
        o.stdout.contains("digest: posted (ON_TRACK)"),
        "{}",
        o.all()
    );
    let ups = k.fake.status_updates();
    assert_eq!(ups.len(), 1, "{ups:?}");
    let (_, status, body) = &ups[0];
    assert_eq!(status, "ON_TRACK");
    assert!(body.starts_with("from=codex@fake-c\n"), "{body}");
    assert!(
        body.contains("written by `crewboard tick`, no model"),
        "{body}"
    );
    assert!(body.contains("Tickets: In Progress 1"), "{body}");
    assert!(
        body.contains(
            "Agents: 2 expected; heartbeat in time 2; late 0; dead 0; no sign of life 0\n"
        ),
        "{body}"
    );
    assert!(
        body.contains("In Review and waiting for a person: 0"),
        "{body}"
    );
    // the same day: no second update, and no line
    let o = tick(&k);
    assert!(!o.stdout.contains("digest"), "{}", o.all());
    assert_eq!(k.fake.status_updates().len(), 1);
}

#[test]
fn a_dead_agent_makes_the_digest_off_track_and_names_it() {
    let k = case("daily_digest: true\n");
    k.fake
        .set_item(&k.dev.item_id, "Heartbeat", &format_ts(now_epoch() - 7_200));
    let o = tick(&k);
    assert!(
        o.stdout.contains("digest: posted (OFF_TRACK)"),
        "{}",
        o.all()
    );
    let ups = k.fake.status_updates();
    assert_eq!(ups[0].1, "OFF_TRACK");
    assert!(
        ups[0].2.contains(
            "Agents: 2 expected; heartbeat in time 1; late 0; dead 1 (hermes@fake-b); no sign of life 0\n"
        ),
        "{}",
        ups[0].2
    );
}

#[test]
fn an_approved_agent_that_never_started_counts_as_expected_and_silent() {
    let k = case("daily_digest: true\n");
    k.fake.set_item(&k.dev.item_id, "State", "approved");
    let o = tick(&k);
    assert!(o.stdout.contains("digest: posted (AT_RISK)"), "{}", o.all());
    let ups = k.fake.status_updates();
    assert!(
        ups[0].2.contains(
            "Agents: 2 expected; heartbeat in time 1; late 0; dead 0; no sign of life 1 (hermes@fake-b)\n"
        ),
        "{}",
        ups[0].2
    );
    // `requested` contradicts the signed approval: no sign of life too
    let k = case("daily_digest: true\n");
    k.fake.set_item(&k.dev.item_id, "State", "requested");
    let o = tick(&k);
    assert!(o.stdout.contains("digest: posted (AT_RISK)"), "{}", o.all());
    assert!(
        k.fake.status_updates()[0]
            .2
            .contains("no sign of life 1 (hermes@fake-b)\n"),
        "{}",
        k.fake.status_updates()[0].2
    );
    // the coordinator of the tick runs now: its State `approved` is no silence
    let k = case("daily_digest: true\n");
    k.fake.set_item(&k.coord.item_id, "State", "approved");
    let o = tick(&k);
    assert!(
        o.stdout.contains("digest: posted (ON_TRACK)"),
        "{}",
        o.all()
    );
    assert!(
        k.fake.status_updates()[0].2.contains(
            "Agents: 2 expected; heartbeat in time 2; late 0; dead 0; no sign of life 0\n"
        ),
        "{}",
        k.fake.status_updates()[0].2
    );
}

#[test]
fn an_agent_left_on_the_board_only_is_named_and_a_logged_stop_is_not_expected() {
    // `left` without a stop in the log (a field write, or the coordinator's stop --force):
    // not expected, but named, and no health rule reads it
    let k = case("daily_digest: true\n");
    k.fake.set_item(&k.dev.item_id, "State", "left");
    let o = tick(&k);
    assert!(
        o.stdout.contains("digest: posted (ON_TRACK)"),
        "{}",
        o.all()
    );
    let body = &k.fake.status_updates()[0].2;
    assert!(
        body.contains(
            "Agents: 1 expected; heartbeat in time 1; late 0; dead 0; no sign of life 0; left on the board only (no stop in the log) 1 (hermes@fake-b)\n"
        ),
        "{body}"
    );
    // control: the owner's /crew stop is in the log, so `left` is a deliberate stop
    let k = case("daily_digest: true\n");
    k.fake.set_item(&k.dev.item_id, "State", "left");
    k.fake.owner_comment(
        crate::support::board::REGISTRY,
        &format!("/crew stop {}", k.dev.name),
    );
    let o = tick(&k);
    assert!(
        o.stdout.contains("digest: posted (ON_TRACK)"),
        "{}",
        o.all()
    );
    let body = &k.fake.status_updates()[0].2;
    assert!(
        body.contains(
            "Agents: 1 expected; heartbeat in time 1; late 0; dead 0; no sign of life 0\n"
        ),
        "{body}"
    );
}

#[test]
fn without_the_key_the_tick_posts_no_digest() {
    for extra in ["", "daily_digest: false\n"] {
        let k = case(extra);
        let o = tick(&k);
        assert!(!o.stdout.contains("digest"), "{}", o.all());
        assert!(k.fake.status_updates().is_empty());
    }
}
