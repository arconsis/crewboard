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

/// A ticket of `dev` in the board Status `status`, with a question to the owner that the dev
/// signed `ago` seconds ago.
fn waiting_ticket(fake: &FakeBoard, c: &Agent, dev: &Agent, status: &str, ago: i64) -> u64 {
    let t = fake.ticket_issue("IT owner wait", "Goal: x.\n\nGate: ci\n", &["crew:work"]);
    let ts = t.to_string();
    assert_eq!(
        fake.run(&c.dir, &["assign", &ts, "--to", &dev.name]).code,
        0
    );
    assert_eq!(fake.run(&dev.dir, &["take", &ts]).code, 0);
    let item = fake.item_of_issue(t).expect("item");
    fake.set_item(&item, "Status", status);
    fake.signed_ago(
        &dev.key,
        &dev.name,
        "owner",
        Kind::Question,
        t,
        "release now or after the freeze?",
        ago,
    );
    t
}

/// [`waiting_ticket`] in Blocked, and a headless copy of the coordinator.
fn case(extra: &str, ago: i64) -> Case {
    case_in(extra, "Blocked", ago)
}

fn case_in(extra: &str, status: &str, ago: i64) -> Case {
    let fake = FakeBoard::new();
    let c = fake.agent("codex@fake-c", Role::Coordinator);
    let dev = fake.agent("hermes@fake-b", Role::Dev);
    fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, extra),
    );
    let t = waiting_ticket(&fake, &c, &dev, status, ago);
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
    // JSON names the full key, as its other ticket fields do
    assert_eq!(
        v["owner_answers_overdue"]["tickets"][0]["ticket"],
        format!("{}#{}", crate::support::board::REPO, k.t),
        "{v}"
    );
    assert!(v["owner_answers_overdue"]["note"].is_null(), "{v}");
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

#[test]
fn a_review_ticket_and_a_legacy_needs_human_ticket_wait_too() {
    for st in ["Review", "Needs Human"] {
        let k = case_in("daily_digest: true\n", st, 4 * DAY + 30);
        let line = format!(
            "Owner answers overdue (3 days or more): 1 ticket: #{} (4 days)",
            k.t
        );
        let o = status(&k);
        assert!(o.stdout.contains(&line), "{st}: {}", o.all());
        let (_, body) = digest(&k);
        assert!(body.contains(&line), "{st}: {body}");
    }
}

#[test]
fn the_digest_names_every_overdue_ticket_and_one_that_could_not_be_read() {
    let k = case("daily_digest: true\n", 4 * DAY + 30);
    // a second ticket of another dev, that the headless copy has never seen
    let dev2 = k.fake.agent("pi@fake-d", Role::Dev);
    let t2 = waiting_ticket(&k.fake, &k.coord, &dev2, "Blocked", 6 * DAY + 30);
    let (health, body) = digest(&k);
    assert!(
        body.contains(&format!(
            "Owner answers overdue (3 days or more): 2 tickets: #{t2} (6 days), #{} (4 days)",
            k.t
        )),
        "{body}"
    );
    assert_eq!(health, "ON_TRACK", "{body}");

    // the comments of a known ticket cannot be read: the other ticket still counts, the failed
    // one is named by its ticket
    let k = case("daily_digest: true\n", 4 * DAY + 30);
    let dev2 = k.fake.agent("pi@fake-d", Role::Dev);
    let t2 = waiting_ticket(&k.fake, &k.coord, &dev2, "Blocked", 6 * DAY + 30);
    // the scan for the tickets that the headless host does not know reads it first
    k.fake
        .fail_later("GET", &format!("issues/{t2}/comments"), 1);
    let (health, body) = digest(&k);
    assert!(
        body.contains(&format!(
            "Owner answers overdue (3 days or more): 1 ticket: #{} (4 days)\nOwner answers overdue: 1 ticket could not be read: #{t2} (GitHub HTTP 500",
            k.t
        )),
        "{body}"
    );
    assert_eq!(health, "ON_TRACK", "{body}");

    // an item that the host does not know, and the scan for it fails: named by its item id
    let k = case("daily_digest: true\n", 4 * DAY + 30);
    let dev2 = k.fake.agent("pi@fake-d", Role::Dev);
    let t2 = waiting_ticket(&k.fake, &k.coord, &dev2, "Blocked", 6 * DAY + 30);
    k.fake
        .fail_once("GET", &format!("issues/{t2}/comments"), "");
    let (_, body) = digest(&k);
    let item = k.fake.item_of_issue(t2).unwrap();
    assert!(
        body.contains(&format!(
            "Owner answers overdue (3 days or more): 1 ticket: #{} (4 days)\nOwner answers overdue: 1 ticket could not be read: {item} (",
            k.t
        )),
        "{body}"
    );
}

#[test]
fn a_closed_issue_waits_for_no_one_in_both_outputs() {
    let k = case("daily_digest: true\n", 4 * DAY + 30);
    k.fake.close_issue(k.t);
    let o = status(&k);
    assert!(!o.stdout.contains("Owner answers overdue"), "{}", o.all());
    let (_, body) = digest(&k);
    assert!(!body.contains("Owner answers overdue"), "{body}");
}

#[test]
fn a_bad_owner_wait_days_is_a_note_in_status_not_a_silent_default() {
    let k = case("", 4 * DAY + 30);
    // the owner writes a bad value after the setup (every command that obeys the file refuses
    // it; `status` still runs and says so)
    k.fake.file(
        "AUTHORITY.md",
        &authority_with("fake-owner", NEEDS_OWNER_ALL, "owner_wait_days: 0\n"),
    );
    let o = k.fake.run(&k.coord.dir, &["status"]);
    assert!(
        o.stdout
            .contains("! owner_wait_days: AUTHORITY.md could not be used ("),
        "{}",
        o.all()
    );
    assert!(
        o.stdout.contains("the overdue owner answers use 3 days"),
        "{}",
        o.all()
    );
}
