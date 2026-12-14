//! Archived board items (spec/events#size-limits). The owner archives items on the board to
//! keep the item listing below its bound. As on GitHub, the fake leaves an archived item out of
//! the item listing and returns it by id with `isArchived: true`.
//!
//! - The item of an ended ticket (merged, Done): no command says anything new.
//! - The item of an agent that left: `status` names it as archived, not as missing.
//! - The owner's mistake, the item of an open ticket or of a live agent: the commands that read
//!   by id go on, and `tick` does not see the ticket any more.

use crate::support::board::{Agent, INITIATIVE};
use crate::support::headless::{Hub, Scenario, TICKET};
use crewboard::rules::Role;

const TICKET_ITEM: &str = "PVTI_ticket";
const MISSING_NONE: &str = "items known by id but missing from the item listing: 0\n";

fn hub() -> Hub {
    Hub::new(Scenario {
        body: "Goal: fix it\nGate: ci\n",
        may_merge: true,
        ci_green: true,
    })
}

/// A board whose one ticket is merged and Done, with a dev that left and whose Agent option
/// `prune` removed already.
fn ended() -> (Hub, Agent) {
    let h = hub();
    let t = TICKET.to_string();
    for step in ["verify", "merge"] {
        let o = h.headless(&[step, &t]);
        assert_eq!(o.code, 0, "{}", o.all());
    }
    assert_eq!(h.status_of_ticket().as_deref(), Some("Done"));
    let gone = h.board.agent("claude@fake-d", Role::Dev);
    let o = h.board.run(&gone.dir, &["stop"]);
    assert!(o.stdout.contains("left (State left)"), "{}", o.all());
    let o = h.interactive(&["prune"]);
    assert_eq!(o.code, 0, "{}", o.all());
    (h, gone)
}

/// The text without what differs between two runs of the same command on the same board: the
/// ages in seconds, the size of the listing, how the feed was read, the rate limit, and the
/// line of the archived agent items (each test looks at that line itself).
fn stable(text: &str) -> String {
    text.lines()
        .filter(|l| {
            !(l.starts_with("(listing returned ")
                || l.starts_with("feed: ")
                || l.starts_with("rate limit: ")
                || l.starts_with("archived agent items "))
        })
        .map(|l| {
            // `(12s ago)` and `age 12s`
            l.split(' ')
                .map(|word| {
                    let w = word.trim_start_matches('(');
                    match w.strip_suffix('s') {
                        Some(n) if n.parse::<u64>().is_ok() => "<n>s",
                        _ => word,
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Exit code, standard output and standard error of each command that reads the board, in a
/// stable form: `status`, `status --check`, a headless `tick`, `retro`, `audit` and `prune`.
fn reads(h: &Hub) -> Vec<(&'static str, i32, String, String)> {
    let retro = ["retro", "--initiative", INITIATIVE];
    let audit = ["audit", "--initiative", INITIATIVE];
    let runs: [(&'static str, &[&str], bool); 6] = [
        ("status", &["status"], false),
        ("status --check", &["status", "--check"], false),
        ("tick", &["tick"], true),
        ("retro", &retro, false),
        ("audit", &audit, false),
        ("prune", &["prune"], false),
    ];
    runs.into_iter()
        .map(|(name, args, headless)| {
            let o = if headless {
                h.headless(args)
            } else {
                h.interactive(args)
            };
            (name, o.code, stable(&o.stdout), stable(&o.stderr))
        })
        .collect()
}

fn status(h: &Hub) -> String {
    let o = h.interactive(&["status"]);
    assert_eq!(o.code, 0, "{}", o.all());
    o.stdout
}

#[test]
fn the_archived_item_of_an_ended_ticket_changes_no_command() {
    let (h, _gone) = ended();
    let before = reads(&h);
    assert!(before.iter().all(|(_, code, ..)| *code == 0), "{before:?}");
    let text = status(&h);
    assert!(text.contains("(listing returned 4 items;"), "{text}");

    h.board.archive_item(TICKET_ITEM);
    let after = reads(&h);
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(b, a, "`{}` differs after the archive", b.0);
    }
    // the listing is shorter, the ticket is still there (read by id), and nothing is missing
    let text = status(&h);
    assert!(text.contains("(listing returned 3 items;"), "{text}");
    assert!(text.contains("\ntickets (1):\n"), "{text}");
    assert!(text.contains(MISSING_NONE), "{text}");
    assert!(!text.contains("archived agent items"), "{text}");
    // `prune` still counts the archived ticket as a user of the option of its agent
    let prune = &after.iter().find(|r| r.0 == "prune").unwrap().2;
    assert!(
        prune.contains("kept: hermes@fake-b: 1 ticket(s) still use this option"),
        "{prune}"
    );
    assert!(h.board.unhandled().is_empty(), "{:?}", h.board.unhandled());
}

#[test]
fn the_archived_item_of_an_agent_that_left_is_named_as_archived_and_not_as_missing() {
    let (h, gone) = ended();
    let before = reads(&h);

    h.board.archive_item(&gone.item_id);
    let after = reads(&h);
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(b, a, "`{}` differs after the archive", b.0);
    }
    let text = status(&h);
    assert!(text.contains(MISSING_NONE), "{text}");
    assert!(
        text.contains(&format!(
            "archived agent items (not in the listing, read by id): 1 [{}]\n",
            gone.item_id
        )),
        "{text}"
    );
    // the agent is still in the list, with the state of its item
    let row = text.lines().find(|l| l.contains("claude@fake-d")).unwrap();
    assert!(row.contains("state=left"), "{row}");
    let o = h.interactive(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(
        v["items_known_by_id_missing_from_listing"],
        serde_json::json!([]),
        "{v}"
    );
    assert!(h.board.unhandled().is_empty(), "{:?}", h.board.unhandled());
}

#[test]
fn the_archived_item_of_a_live_agent_is_named_by_status_and_is_no_problem_of_the_check() {
    let (h, _gone) = ended();
    let before = reads(&h);

    h.board.archive_item(&h.dev.item_id);
    let after = reads(&h);
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(b, a, "`{}` differs after the archive", b.0);
    }
    let text = status(&h);
    assert!(text.contains(MISSING_NONE), "{text}");
    assert!(
        text.contains(&format!(
            "archived agent items (not in the listing, read by id): 1 [{}]\n",
            h.dev.item_id
        )),
        "{text}"
    );
    // the agent is trusted and alive as before: its item is read by id
    let row = text.lines().find(|l| l.contains("hermes@fake-b")).unwrap();
    assert!(
        row.contains("trusted") && row.contains("liveness=alive"),
        "{row}"
    );
    let o = h.interactive(&["status", "--check"]);
    assert_eq!(o.code, 0, "{}", o.all());
}

#[test]
fn tick_does_not_see_an_open_ticket_whose_item_is_archived_and_a_command_by_key_does() {
    // control: the tick sees the ticket in Review and acts
    let control = hub();
    let o = control.headless(&["tick"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        !o.stdout.contains("tick: no ticket in Review"),
        "{}",
        o.all()
    );
    assert!(control.merged(), "{}", o.all());

    let h = hub();
    h.board.archive_item(TICKET_ITEM);
    let o = h.headless(&["tick"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("tick: no ticket in Review"),
        "{}",
        o.all()
    );
    assert!(!h.merged());
    assert_eq!(h.status_of_ticket().as_deref(), Some("Review"));
    // `status` still has the ticket (found by its issue, read by id), with no word about the
    // archive
    let text = status(&h);
    let line = text
        .lines()
        .find(|l| l.contains(&format!("#{TICKET} ")))
        .unwrap_or_else(|| panic!("no ticket line: {text}"));
    assert!(line.contains("Review"), "{line}");
    assert!(!text.contains("archived"), "{text}");
    // a command that names the ticket reads its item by id
    let o = h.headless(&["verify", &TICKET.to_string()]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
}
