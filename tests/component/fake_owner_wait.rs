//! Owner answers that are overdue (`owner_wait_days` of AUTHORITY.md, spec/board#authority),
//! against the fake GitHub: a Blocked ticket with a question to the owner that was signed some
//! days ago. `status` and the daily digest of the headless `tick` name it in one line, and only
//! when the wait is `owner_wait_days` whole days or more. A warning only: the health of the
//! digest does not change.

use crate::support::authority::{NEEDS_OWNER_ALL, authority_with};
use crate::support::board::{Agent, FakeBoard, Out};
use crewboard::protocol::names::Kind;
use crewboard::rules::Role;

const DAY: i64 = 86_400;

struct Case {
    fake: FakeBoard,
    coord: Agent,
    headless: tempfile::TempDir,
    t: u64,
}

/// A ticket of the dev, Blocked, with a question to the owner that the dev signed `ago`
/// seconds ago, and a headless copy of the coordinator.
fn case(extra: &str, ago: i64) -> Case {
    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let dev = fake.agent("hermes@fake-b", Role::Dev);
    fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, extra),
    );
    let t = fake.ticket_issue("IT owner wait", "Goal: x.\n\nGate: ci\n", &["crew:work"]);
    let ts = t.to_string();
    assert_eq!(
        fake.run(&c.dir, &["assign", &ts, "--to", &dev.name]).code,
        0
    );
    assert_eq!(fake.run(&dev.dir, &["take", &ts]).code, 0);
    let item = fake.item_of_issue(t).expect("item");
    fake.set_item(&item, "Status", "Blocked");
    fake.signed_ago(
        &dev.key,
        &dev.name,
        "owner",
        Kind::Question,
        t,
        "release now or after the freeze?",
        ago,
    );
    let headless = tempfile::tempdir().unwrap();
    crate::support::headless::copy_headless(&c, headless.path());
    Case {
        fake,
        coord: c,
        headless,
        t,
    }
}

fn status(k: &Case) -> Out {
    let o = k.fake.run(&k.coord.dir, &["status"]);
    assert_eq!(o.code, 0, "{}", o.all());
    o
}

fn digest(k: &Case) -> (String, String) {
    let o = k.fake.run(k.headless.path(), &["tick"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let ups = k.fake.status_updates();
    assert_eq!(ups.len(), 1, "{ups:?} {}", o.all());
    (ups[0].1.clone(), ups[0].2.clone())
}

#[test]
fn status_and_the_digest_name_an_owner_answer_that_is_overdue() {
    let k = case("daily_digest: true\n", 4 * DAY + 30);
    let line = format!(
        "Owner answers overdue (3 days or more): 1 ticket: #{} (4 days)\n",
        k.t
    );
    let o = status(&k);
    assert!(o.stdout.contains(&format!("! {line}")), "{}", o.all());
    assert_eq!(o.stdout.matches("Owner answers overdue").count(), 1);
    let json = k.fake.run(&k.coord.dir, &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(v["owner_answers_overdue"]["days"], 3, "{v}");
    assert_eq!(v["owner_answers_overdue"]["tickets"][0]["days"], 4, "{v}");
    let (health, body) = digest(&k);
    // the last line of the update: the post trims the final newline
    assert!(body.contains(line.trim_end()), "{body}");
    assert_eq!(body.matches("Owner answers overdue").count(), 1, "{body}");
    // the wait is the owner's queue: no health change, the digest stays on track
    assert_eq!(health, "ON_TRACK", "{body}");
}

#[test]
fn a_wait_below_the_limit_or_a_higher_limit_gives_no_line() {
    // two whole days with the default of 3
    let k = case("daily_digest: true\n", 2 * DAY + 30);
    let o = status(&k);
    assert!(!o.stdout.contains("Owner answers overdue"), "{}", o.all());
    // control: status lists the Blocked ticket, so the line could fire
    assert!(o.stdout.contains("Blocked"), "{}", o.all());
    let (_, body) = digest(&k);
    assert!(!body.contains("Owner answers overdue"), "{body}");
    // four days with a limit of 5
    let k = case("daily_digest: true\nowner_wait_days: 5\n", 4 * DAY + 30);
    assert!(!status(&k).stdout.contains("Owner answers overdue"));
    let (_, body) = digest(&k);
    assert!(!body.contains("Owner answers overdue"), "{body}");
    // the limit of 1 names a wait of one day
    let k = case("daily_digest: true\nowner_wait_days: 1\n", DAY + 30);
    assert!(status(&k).stdout.contains(&format!(
        "! Owner answers overdue (1 day or more): 1 ticket: #{} (1 day)\n",
        k.t
    )));
}

#[test]
fn an_answered_question_is_no_wait() {
    let k = case("daily_digest: true\n", 5 * DAY);
    k.fake.owner_comment(k.t, "after the freeze");
    let o = status(&k);
    assert!(!o.stdout.contains("Owner answers overdue"), "{}", o.all());
    let (_, body) = digest(&k);
    assert!(!body.contains("Owner answers overdue"), "{body}");
}
