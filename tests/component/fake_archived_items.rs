//! Archived board items (spec/events#size-limits). The owner archives items on the board to
//! keep the item listing below its bound. As on GitHub, the fake leaves an archived item out of
//! the item listing and returns it by id with `isArchived: true`.
//!
//! - The item of an ended ticket (merged, Done): no command says anything new.
//! - The item of an agent that left: `status` names it as archived, not as missing. When the
//!   agent joins again from its config dir, the write to the archived item is refused.
//! - The owner's mistake, the item of an open ticket or of a live agent: GitHub refuses every
//!   field write to it, `tick` does not see the ticket, and `status --check` counts both.
//! - A command that merges a PR or posts a signed message before its field write refuses such
//!   a ticket first (`item-archived`): nothing is merged, posted or written.
//! - `approve` at the option limit removes no option while an item of the board is archived.

use crate::support::board::{Agent, FakeBoard, INITIATIVE, OPTION_LIMIT, REPO};
use crate::support::headless::{Hub, Scenario, TICKET};
use crewboard::clock::{format_ts, now_epoch};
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

const RESTORE: &str =
    "The owner restores the item on the board: project menu \"Archived items\", then \"Restore\"";

/// One run of [`reads`]: the command, its exit code, standard output and standard error.
type Run = (&'static str, i32, String, String);

/// The commands of [`reads`] that do not look at the archive: all but `status` and
/// `status --check`.
fn others(runs: &[Run]) -> Vec<&Run> {
    runs.iter().filter(|r| !r.0.starts_with("status")).collect()
}

#[test]
fn the_archived_item_of_a_live_agent_is_a_problem_and_its_write_fails_with_the_fix() {
    let (h, _gone) = ended();
    let before = reads(&h);

    h.board.archive_item(&h.dev.item_id);
    let after = reads(&h);
    assert_eq!(others(&before), others(&after));
    let item = &h.dev.item_id;
    let problem = format!(
        "agent hermes@fake-b: its board item {item} is archived, so its heartbeat and every other write to the item fail. {RESTORE}"
    );
    // `status` marks it below the line of the archived agent items
    let text = status(&h);
    assert!(text.contains(MISSING_NONE), "{text}");
    assert!(
        text.contains(&format!(
            "archived agent items (not in the listing, read by id): 1 [{item}]\n  ! {problem}\n"
        )),
        "{text}"
    );
    // the agent is trusted and alive as before: its item is read by id
    let row = text.lines().find(|l| l.contains("hermes@fake-b")).unwrap();
    assert!(
        row.contains("trusted") && row.contains("liveness=alive"),
        "{row}"
    );
    // the health check counts it
    let o = h.interactive(&["status", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert_eq!(o.stdout.trim_end(), problem, "{}", o.all());
    assert!(
        o.stderr
            .contains("[rule=status-check-failed]: 1 problem(s)")
    );
    let o = h.interactive(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["problems"][0]["kind"], "agent-item-archived", "{v}");
    // a write of the agent to its item is refused by GitHub: exit 3, with the item, the field
    // and the fix
    let o = h.board.run(&h.dev.dir, &["start"]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "GitHub GraphQL error: the board item {item} is archived, so GitHub refuses the write of its field "
        )) && o.stderr.contains("(\"The item is archived and cannot be updated\")")
            && o.stderr.contains(RESTORE),
        "{}",
        o.all()
    );
}

#[test]
fn an_open_ticket_whose_item_is_archived_is_a_problem_and_merge_refuses_it() {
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
    // this config dir never saw the ticket (no tick before the archive), and the tick makes
    // no scan of the open issues for it: no line. `status --check` below finds the ticket.
    assert!(!o.stdout.contains("archived item"), "{}", o.all());
    assert!(!h.merged());
    assert_eq!(h.status_of_ticket().as_deref(), Some("Review"));
    // `status` still has the ticket (found by its issue, read by id) and marks it
    let mark = format!(
        "the board item {TICKET_ITEM} of this open ticket is archived: every write to it fails, and `tick` does not see the ticket. {RESTORE}"
    );
    let text = status(&h);
    let at = text
        .lines()
        .position(|l| l.contains(&format!("#{TICKET} ")) && l.contains("Review"))
        .unwrap_or_else(|| panic!("no ticket line: {text}"));
    assert_eq!(
        text.lines().nth(at + 1),
        Some(format!("    ! {mark}").as_str()),
        "{text}"
    );
    let o = h.interactive(&["status", "--check"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stdout
            .lines()
            .any(|l| l.starts_with("ticket ") && l.ends_with(&format!("#{TICKET}: {mark}"))),
        "{}",
        o.all()
    );
    let o = h.interactive(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&o.stdout).unwrap();
    assert!(
        v["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["kind"] == "ticket-item-archived"),
        "{v}"
    );
    // a command that names the ticket reads its item by id: `verify` writes no field and passes
    let t = TICKET.to_string();
    let o = h.headless(&["verify", &t]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
    // `merge` refuses the ticket before the merge call: no PR is merged and nothing is written
    let writes = h.writes().len();
    let o = h.headless(&["merge", &t]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "refused [rule=item-archived]: the board item {TICKET_ITEM} of fake-owner/fake-repo#{TICKET} is archived, so GitHub refuses every write to it. This command merged nothing and wrote nothing to the ticket. {RESTORE}, then run the command again"
        )),
        "{}",
        o.all()
    );
    assert!(!h.merged(), "the refused merge merged the PR");
    assert_eq!(h.writes().len(), writes, "the refused merge wrote");
    assert_eq!(h.status_of_ticket().as_deref(), Some("Review"));
    // the owner restores the item: the same command merges and closes the ticket
    h.board.restore_item(TICKET_ITEM);
    let o = h.headless(&["merge", &t]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(h.merged());
    assert_eq!(h.status_of_ticket().as_deref(), Some("Done"));
}

/// The line of `tick` for the ticket of the hub, in Review with an archived item.
fn archived_line() -> String {
    format!(
        "archived item: fake-owner/fake-repo#{TICKET}: the board item {TICKET_ITEM} is archived (Status Review), so this tick does not see the ticket and every write to the item fails. {RESTORE}\n"
    )
}

/// The notes to the owner in the registry issue about the archived item of the hub's ticket.
fn owner_notes(h: &Hub) -> Vec<String> {
    h.board
        .comments_of(crate::support::board::REGISTRY)
        .into_iter()
        .map(|(_, _, body)| body)
        .filter(|b| b.contains(&format!("event=archived-item:{TICKET_ITEM}\n")))
        .collect()
}

/// The reads by id of one tick that name the item of the hub's ticket.
fn reads_by_id(h: &Hub, since: usize) -> usize {
    h.requests()[since..]
        .iter()
        .filter(|r| {
            r.path == "/graphql" && r.body.contains("nodes(ids:") && r.body.contains(TICKET_ITEM)
        })
        .count()
}

/// A Review ticket that the tick leaves (the coordinator may not merge): the tick knows it,
/// then the owner archives its item. Each tick names the ticket, the owner is told once in
/// the registry issue, and the tick costs one read by id more and no other request.
#[test]
fn tick_names_an_open_ticket_whose_item_is_archived_and_tells_the_owner_once() {
    let h = Hub::new(Scenario {
        body: "Goal: fix it\nGate: ci\n",
        may_merge: false,
        ci_green: true,
    });
    let tick = |h: &Hub| {
        let at = h.requests().len();
        let o = h.headless(&["tick"]);
        assert_eq!(o.code, 0, "{}", o.all());
        (o, h.requests().len() - at, at)
    };
    // the tick sees the ticket in Review and leaves it; nothing is archived
    let (o, _, _) = tick(&h);
    assert!(!o.stdout.contains("archived item"), "{}", o.all());
    assert!(!o.stdout.contains("no ticket in Review"), "{}", o.all());

    h.board.archive_item(TICKET_ITEM);
    let (o, first, _) = tick(&h);
    assert!(
        o.stdout.contains("tick: no ticket in Review"),
        "{}",
        o.all()
    );
    assert!(o.stdout.contains(&archived_line()), "{}", o.all());
    assert!(o.stdout.contains("told the owner: "), "{}", o.all());
    let notes = owner_notes(&h);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains(&format!(
            "The board item {TICKET_ITEM} of the open ticket fake-owner/fake-repo#{TICKET} is archived (Status Review).\n"
        )) && notes[0].contains(RESTORE),
        "{}",
        notes[0]
    );
    assert!(notes[0].contains("to=owner"), "{}", notes[0]);
    // the next tick: the same line, no second note, and one read by id for the item
    let (o, second, at) = tick(&h);
    assert!(o.stdout.contains(&archived_line()), "{}", o.all());
    assert!(!o.stdout.contains("told the owner"), "{}", o.all());
    assert_eq!(owner_notes(&h).len(), 1);
    assert_eq!(reads_by_id(&h, at), 1);
    // the note cost one post, and the tick after it read the registry issue once more
    eprintln!("requests of a tick with an archived open ticket: first {first}, then {second}");
    assert!(h.status_of_ticket().as_deref() == Some("Review") && !h.merged());

    // the owner restores the item: no line, and the tick handles the ticket again
    h.board.restore_item(TICKET_ITEM);
    let (o, _, at) = tick(&h);
    assert!(!o.stdout.contains("archived item"), "{}", o.all());
    assert!(!o.stdout.contains("no ticket in Review"), "{}", o.all());
    let _ = at;
}

/// The archived item of an ended ticket costs one read by id at the first tick after the
/// archive and none after it: the tick notes the item in its state.
#[test]
fn tick_reads_the_archived_item_of_an_ended_ticket_once() {
    let (h, _gone) = ended();
    let tick = |h: &Hub| {
        let at = h.requests().len();
        let o = h.headless(&["tick"]);
        assert_eq!(o.code, 0, "{}", o.all());
        (o.stdout, h.requests().len() - at, reads_by_id(h, at))
    };
    let _ = tick(&h);
    let (before_text, before, _) = tick(&h);
    h.board.archive_item(TICKET_ITEM);
    let (_, first, first_by_id) = tick(&h);
    let (after_text, after, after_by_id) = tick(&h);
    assert_eq!((first, first_by_id), (before + 1, 1));
    assert_eq!((after, after_by_id), (before, 0));
    assert_eq!(stable(&after_text), stable(&before_text));
    assert!(!after_text.contains("archived item"), "{after_text}");
}

/// The item is archived after `merge` read the ticket and before its merge call: the guard
/// before the merge reads the item again, so the PR is still not merged.
#[test]
fn merge_refuses_an_item_that_is_archived_while_it_reads_the_pr() {
    let h = hub();
    let t = TICKET.to_string();
    let o = h.headless(&["verify", &t]);
    assert_eq!(o.code, 0, "{}", o.all());
    h.board.archive_after_item_reads(TICKET_ITEM, 1);
    let writes = h.writes().len();
    let o = h.headless(&["merge", &t]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("[rule=item-archived]"), "{}", o.all());
    assert!(!h.merged(), "the refused merge merged the PR");
    assert_eq!(h.writes().len(), writes, "the refused merge wrote");
}

/// Each command that posts a signed message (or closes the issue) before its field write
/// refuses an open ticket whose item is archived, before that step. `assign` and
/// `verify --fail` write the field first; they get the same refusal from the same guard.
#[test]
fn a_command_that_acts_before_its_field_write_refuses_an_archived_item_and_writes_nothing() {
    use crate::support::cli::{GATE, crew, item_in, run_ok, writes_but_heartbeat};
    let body = format!("Goal: integration test ticket.\n\n{GATE}CI: none\n");
    for cmd in [
        "assign",
        "take",
        "block",
        "ask",
        "done",
        "done again",
        "verify --fail",
        "reassign",
        "close --why",
        "close",
        "close --verified",
    ] {
        let (fake, c, b) = crew();
        let t = fake.ticket_issue("IT archived", &body, &["crew:work"]);
        let ts = t.to_string();
        let item = if cmd == "assign" {
            run_ok(&fake, &c, &["ticket", "adopt", &ts]);
            fake.item_of_issue(t).unwrap()
        } else {
            item_in(&run_ok(&fake, &c, &["assign", &ts, "--to", &b.name]))
        };
        let mut pr = None;
        if !["assign", "take"].contains(&cmd) {
            run_ok(&fake, &b, &["take", &ts]);
            let p = fake.pr_for(t, &b.name);
            let _ = fake.poll_json(&b);
            let delivered = [
                "done again",
                "verify --fail",
                "close --why",
                "close",
                "close --verified",
            ];
            if delivered.contains(&cmd) {
                run_ok(&fake, &b, &["done", &ts, "--pr", &p.url, "--sha", &p.head]);
            }
            let mut p = p;
            match cmd {
                // a push after the delivery: the second `done` writes Evidence and no Status
                "done again" => {
                    p.head = "89abcdef0123456789abcdef0123456789abcdef".to_string();
                    fake.set_pr_head(p.number, &p.head);
                }
                "close" => {
                    fake.merge_pr(p.number);
                    fake.close_issue(t);
                }
                "close --verified" => {
                    let o = run_ok(&fake, &c, &["verify", &ts]);
                    assert!(o.stdout.contains("verify PASS"), "{}", o.all());
                    fake.merge_pr(p.number);
                }
                _ => {}
            }
            pr = Some(p);
        }
        let (url, head) = pr.map(|p| (p.url, p.head)).unwrap_or_default();
        let (who, args): (&Agent, Vec<&str>) = match cmd {
            "assign" => (&c, vec!["assign", &ts, "--to", &b.name]),
            "take" => (&b, vec!["take", &ts]),
            "block" => (&b, vec!["block", &ts, "--why", "waits for x"]),
            "ask" => (&b, vec!["ask", &ts, "--body", "Which way?"]),
            "done" | "done again" => (&b, vec!["done", &ts, "--pr", &url, "--sha", &head]),
            "verify --fail" => (&c, vec!["verify", &ts, "--fail", "--body", "not good"]),
            "reassign" => (&c, vec!["reassign", &ts, "--reason", "dead"]),
            "close --why" => (&c, vec!["close", &ts, "--why", "not needed"]),
            "close" => (&c, vec!["close", &ts]),
            "close --verified" => (&c, vec!["close", &ts, "--verified"]),
            other => panic!("{other}"),
        };
        let status = fake.item_field(&item, "Status");
        fake.archive_item(&item);
        let before = (writes_but_heartbeat(&fake), fake.comments_of(t).len());
        let open = fake.issue_is_open(t);
        let o = fake.run(&who.dir, &args);
        assert_eq!(o.code, 2, "{cmd}: {}", o.all());
        assert!(
            o.stderr.contains(&format!(
                "refused [rule=item-archived]: the board item {item} of fake-owner/fake-repo#{t} is archived"
            )) && o.stderr.contains(RESTORE),
            "{cmd}: {}",
            o.all()
        );
        assert_eq!(
            (writes_but_heartbeat(&fake), fake.comments_of(t).len()),
            before,
            "{cmd}: the refused command wrote: {}",
            o.all()
        );
        assert_eq!(fake.issue_is_open(t), open, "{cmd}");
        assert_eq!(fake.item_field(&item, "Status"), status, "{cmd}");
        // the owner restores the item: the same command passes
        fake.restore_item(&item);
        let o = fake.run(&who.dir, &args);
        assert_eq!(o.code, 0, "{cmd} after the restore: {}", o.all());
        assert_ne!(fake.item_field(&item, "Status"), None, "{cmd}");
    }
}

#[test]
fn a_left_agent_that_joins_again_writes_to_its_old_item_and_an_archived_one_refuses_with_the_fix() {
    let (h, gone) = ended();
    h.board
        .set_file(REPO, ".crewboard.toml", FakeBoard::board_toml());
    h.board.archive_item(&gone.item_id);
    let join = [
        "join",
        "--agent",
        "claude@fake-d",
        "--runtime",
        "codex",
        "--model",
        "it",
        "--repo",
        REPO,
    ];
    // the config dir of the agent names its item: `join` writes the fields of that item again
    let o = h.board.run(&gone.dir, &join);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(
        o.stderr.contains(&format!(
            "the board item {} is archived, so GitHub refuses the write of its field ",
            gone.item_id
        )) && o.stderr.contains(RESTORE),
        "{}",
        o.all()
    );
    // a left agent is no problem of the health check, also after the refused join
    let o = h.interactive(&["status", "--check"]);
    assert_eq!(o.code, 0, "{}", o.all());
}

/// A full `Agent` field. The agent `dev@fake-used` left long ago, and a Done ticket still
/// carries its option; the other options are hand-made. With `spare`, one more agent left that
/// no item names: its option can go.
fn full_field(archive: bool, spare: bool) -> (FakeBoard, tempfile::TempDir) {
    let fake = FakeBoard::new();
    let owner = fake.owner_dir();
    let left = |name: &str| {
        let a = fake.agent(name, Role::Dev);
        fake.set_item(&a.item_id, "State", "left");
        fake.set_item(
            &a.item_id,
            "Heartbeat",
            &format_ts(now_epoch() - 90 * 86_400),
        );
    };
    left("dev@fake-used");
    if spare {
        left("dev@fake-spare");
    }
    fake.item(
        "PVTI_ticket_done",
        &[("Status", "Done"), ("Agent", "dev@fake-used")],
    );
    if archive {
        fake.archive_item("PVTI_ticket_done");
    }
    let have = fake.agent_options().len();
    let names: Vec<String> = (have..OPTION_LIMIT)
        .map(|i| format!("hand-made-{i}"))
        .collect();
    fake.seed_agent_options(&names);
    fake.joined("dev@fake-new");
    (fake, owner)
}

/// `approve` at the option limit reads only the listed items. With an archived item on the
/// board it cannot prove that an option is unused: it removes none, also not the one that no
/// item names, and refuses with `agent-field-full` and the way out (`prune`).
#[test]
fn approve_at_the_option_limit_removes_no_option_while_an_item_is_archived() {
    let approve = |fake: &FakeBoard, owner: &tempfile::TempDir| {
        fake.run(
            owner.path(),
            &["approve", "dev@fake-new", "--initiative", INITIATIVE],
        )
    };
    let has = |fake: &FakeBoard, name: &str| fake.agent_options().iter().any(|o| o == name);
    // control, nothing archived: the listed Done ticket keeps its option, and the option that
    // no item names goes
    let (fake, owner) = full_field(false, true);
    let o = approve(&fake, &owner);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("pruned Agent option dev@fake-spare"),
        "{}",
        o.all()
    );
    assert!(has(&fake, "dev@fake-used") && has(&fake, "dev@fake-new"));
    // control, nothing archived and no option free
    let (fake, owner) = full_field(false, false);
    let o = approve(&fake, &owner);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("agent-field-full"), "{}", o.all());

    // the Done ticket is archived: its option stays, and so does every other one
    for spare in [false, true] {
        let (fake, owner) = full_field(true, spare);
        let options = fake.agent_options();
        let comments = fake.comments_of(crate::support::board::REGISTRY).len();
        let writes = crate::support::cli::writes(&fake);
        let o = approve(&fake, &owner);
        assert_eq!(o.code, 2, "{}", o.all());
        assert!(
            o.stderr.contains("refused [rule=agent-field-full]")
                && o.stderr
                    .contains("1 are archived (or were added in the last minutes)")
                && o.stderr.contains("The coordinator runs `crewboard prune`"),
            "{}",
            o.all()
        );
        assert_eq!(fake.agent_options(), options, "an option went");
        assert!(has(&fake, "dev@fake-used"));
        // no approval, no option write, no field write
        assert_eq!(
            fake.comments_of(crate::support::board::REGISTRY).len(),
            comments
        );
        assert_eq!(crate::support::cli::writes(&fake), writes, "{}", o.all());
    }
}
