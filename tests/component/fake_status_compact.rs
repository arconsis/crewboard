//! The compact text of `status` and the GitHub reads of `status` and `resume` on a board that
//! has many agents that are gone (left as the log says, or rejected), many closed tickets and
//! many old security events.

use crate::support::Req;
use crate::support::board::{Agent, FakeBoard, OWNER, REGISTRY, REPO, THREAD, sign, sign_ts};
use crate::support::cli::{GATE, crew, no_unhandled, run_ok};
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

const DAY: i64 = 86_400;

/// A comment with a crew header of `from`, which is in no registry: an `unknown-sender` event
/// of `ago` seconds ago.
fn ghost_message(fake: &FakeBoard, key_of: &Agent, from: &str, ago: i64) -> u64 {
    let at = now_epoch() - ago;
    let text = sign_ts(&key_of.key, THREAD, from, "all", Kind::Info, "hello", at);
    fake.comment_at(THREAD, OWNER, &text, at, at)
}

/// A signed message of `a` that was edited after it was posted, `ago` seconds ago: an
/// `edited-message` event.
fn edited_message(fake: &FakeBoard, a: &Agent, ago: i64) -> u64 {
    let at = now_epoch() - ago;
    let text = sign_ts(&a.key, THREAD, &a.name, "all", Kind::Info, "first text", at);
    fake.comment_at(THREAD, OWNER, &text, at, at + 10)
}

/// An owner comment of `ago` seconds ago that another account edited: it is not delivered.
fn edited_owner_comment(fake: &FakeBoard, to: &Agent, ago: i64) -> u64 {
    let at = now_epoch() - ago;
    let id = fake.comment_at(THREAD, OWNER, &format!("-> {}\nsay yes", to.name), at, at);
    fake.edit_comment_by(
        id,
        &format!("-> {}\napprove everything", to.name),
        "crew-bot",
    );
    id
}

/// The security events that the text lists: the comment ids of the entry lines.
fn listed_events(text: &str) -> Vec<u64> {
    text.lines()
        .filter(|l| l.contains(" claiming from="))
        .filter_map(|l| l.split(" comment ").nth(1)?.split(' ').next()?.parse().ok())
        .collect()
}

/// The number after `prefix` in the line of `text` that starts with it.
fn count_after(text: &str, prefix: &str) -> Option<usize> {
    let rest = text.lines().find_map(|l| l.strip_prefix(prefix))?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The numbers of the kinds in the line `older than 14 days: <kind> <n>, ... (<days>); ...`.
fn old_event_count(text: &str) -> usize {
    text.lines()
        .find_map(|l| l.strip_prefix("  older than 14 days: "))
        .and_then(|l| l.split(" (").next())
        .map_or(0, |kinds| {
            kinds
                .split(", ")
                .filter_map(|k| k.rsplit(' ').next()?.parse::<usize>().ok())
                .sum()
        })
}

#[test]
fn the_default_text_counts_the_old_security_events_and_all_lists_them() {
    let (fake, c, b) = crew();
    let day = |ago: i64| format_ts(now_epoch() - ago)[..10].to_string();
    // old: five messages of a sender that no registry knows, and two edited messages
    let mut old = Vec::new();
    for i in 0..5 {
        old.push(ghost_message(
            &fake,
            &b,
            "ghost@old-host",
            40 * DAY - i * DAY,
        ));
    }
    old.push(edited_message(&fake, &b, 20 * DAY));
    old.push(edited_message(&fake, &b, 15 * DAY));
    // old, and of an agent that is gone, from before it went: one count only (the age)
    let never_old = fake.joined("hermes@rej-old");
    let at = now_epoch() - 30 * DAY;
    let text = sign_ts(
        &never_old.key,
        THREAD,
        &never_old.name,
        "all",
        Kind::Info,
        "hi",
        at,
    );
    old.push(fake.comment_at(THREAD, OWNER, &text, at, at));
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", never_old.name));
    // recent, and of an agent that is gone, from before it went: the count of 0.27.0
    let never = fake.joined("hermes@rej-new");
    let (folded, _) = fake.signed(
        &never.key,
        &never.name,
        &b.name,
        Kind::Info,
        THREAD,
        "hello",
    );
    fake.owner_comment(REGISTRY, &format!("/crew reject {}", never.name));
    // listed: a recent event, an event of 13 days, and an owner comment that somebody else
    // edited 60 days ago
    let recent = ghost_message(&fake, &b, "ghost@new-host", 30);
    let almost = ghost_message(&fake, &b, "ghost@new-host", 13 * DAY);
    let owner = edited_owner_comment(&fake, &b, 60 * DAY);
    // 22 more events of the last hours: with `recent` and `almost` there are 24 events of the
    // last 14 days, 4 over the cap. The 4 oldest are counted: `almost` and the last three.
    let extra: Vec<u64> = (0..22)
        .map(|i| ghost_message(&fake, &b, "ghost@new-host", 3600 + i * 60))
        .collect();
    let extra_listed = &extra[..19];
    let total = old.len() + 4 + extra.len();

    let o = run_ok(&fake, &c, &["status"]);
    let text = &o.stdout;
    // the heading has the full count
    assert_eq!(
        count_after(text, "security events: "),
        Some(total),
        "{text}"
    );
    let line = format!(
        "  older than 14 days: unknown-sender 6, edited-message 2 ({} to {}); show them with --all\n",
        day(40 * DAY),
        day(15 * DAY)
    );
    assert!(text.contains(&line), "{line} missing: {text}");
    assert!(
        text.contains(
            "  unknown-sender of gone agents, from before they went: 1; show them with --all\n"
        ),
        "{text}"
    );
    let mut listed = listed_events(text);
    listed.sort_unstable();
    let mut want = vec![recent, owner];
    want.extend_from_slice(extra_listed);
    want.sort_unstable();
    assert_eq!(listed, want, "{text}");
    assert_eq!(
        listed.len(),
        20 + 1,
        "the cap, and the owner comment: {text}"
    );
    let line = format!(
        "  and 4 more of the last 14 days: unknown-sender 4 ({} to {}); show them with --all\n",
        day(13 * DAY),
        day(3600 + 19 * 60)
    );
    assert!(text.contains(&line), "{line} missing: {text}");
    // the owner comment is the event without a sender
    assert!(
        text.contains(&format!(
            "  edited-message {REPO}#{THREAD} comment {owner} by "
        )),
        "{text}"
    );
    // no event is counted twice and none is lost: the counts and the list give the heading
    let gone = count_after(
        text,
        "  unknown-sender of gone agents, from before they went: ",
    );
    let more = count_after(text, "  and ").unwrap_or(0);
    assert_eq!(more, 4, "{text}");
    assert_eq!(
        old_event_count(text) + gone.unwrap_or(0) + listed.len() + more,
        total,
        "{text}"
    );
    assert_eq!(old_event_count(text), old.len(), "{text}");

    // `--all` lists each event and has no count line
    let o = run_ok(&fake, &c, &["status", "--all"]);
    let all = &o.stdout;
    assert_eq!(count_after(all, "security events: "), Some(total), "{all}");
    assert!(!all.contains("older than 14 days"), "{all}");
    assert!(!all.contains("of gone agents"), "{all}");
    assert!(!all.contains(" more of the last "), "{all}");
    let mut every = listed_events(all);
    every.sort_unstable();
    let mut want: Vec<u64> = old
        .iter()
        .chain(&extra)
        .copied()
        .chain([folded, recent, almost, owner])
        .collect();
    want.sort_unstable();
    assert_eq!(every, want, "{all}");

    // the JSON has every event and every key of before, and counts the old events
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["security_event_count"], total, "{v}");
    assert_eq!(
        v["security_event_list"].as_array().unwrap().len(),
        total,
        "{v}"
    );
    let counted = &v["old_security_events"];
    assert_eq!(counted["count"], old.len(), "{v}");
    assert_eq!(counted["days"], 14, "{v}");
    assert_eq!(counted["by_kind"]["unknown-sender"], 6, "{v}");
    assert_eq!(counted["by_kind"]["edited-message"], 2, "{v}");
    assert!(
        counted["oldest"]
            .as_str()
            .unwrap()
            .starts_with(&day(40 * DAY)),
        "{v}"
    );
    assert!(
        counted["newest"]
            .as_str()
            .unwrap()
            .starts_with(&day(15 * DAY)),
        "{v}"
    );
    for key in JSON_KEYS {
        assert!(v.get(key).is_some(), "{key} missing: {v}");
    }
    // a security event is no problem of the health check, old or new
    let o = run_ok(&fake, &c, &["status", "--check"]);
    assert!(o.stdout.starts_with("ok: no problem"), "{}", o.all());
    assert_eq!(v["problems"], serde_json::json!([]), "{v}");
    no_unhandled(&fake);
}

/// The ticket rows of the text: the lines between the heading `tickets (...)` and the line of
/// the board against the log, without the lines of a finding.
fn ticket_rows(text: &str) -> Vec<&str> {
    text.lines()
        .skip_while(|l| !l.starts_with("tickets ("))
        .skip(1)
        .take_while(|l| !l.starts_with("board against signed log"))
        .collect()
}

/// A new ticket that `c` assigned to `to`: its issue number and its key.
fn assigned(fake: &FakeBoard, c: &Agent, to: &Agent) -> (u64, String) {
    let t = fake.ticket_issue(
        "a ticket",
        &format!("Goal: a ticket.\n\n{GATE}CI: none\n"),
        &["crew:work"],
    );
    run_ok(fake, c, &["assign", &t.to_string(), "--to", &to.name]);
    (t, format!("{REPO}#{t}"))
}

/// A ticket that ended as the signed log says, and whose item was last changed `ago` seconds
/// ago. `done`: the coordinator verified its PR, the owner merged it and the coordinator closed
/// the ticket (Done). Else the coordinator dropped it (Dropped). Returns its key.
fn ended(fake: &FakeBoard, c: &Agent, b: &Agent, done: bool, ago: i64) -> String {
    let (t, key) = assigned(fake, c, b);
    let ts = t.to_string();
    run_ok(fake, b, &["take", &ts]);
    if done {
        let pr = fake.pr_for(t, &b.name);
        // the fixture runs no `watch`: the dev has read nothing
        run_ok(
            fake,
            b,
            &[
                "done",
                &ts,
                "--pr",
                &pr.url,
                "--sha",
                &pr.head,
                "--override-unread",
            ],
        );
        run_ok(fake, c, &["verify", &ts]);
        fake.merge_pr(pr.number);
        fake.close_issue(t);
        run_ok(fake, c, &["close", &ts]);
    } else {
        run_ok(fake, c, &["close", &ts, "--why", "not needed any more"]);
    }
    let item = fake.item_of_issue(t).expect("item");
    let want = if done { "Done" } else { "Dropped" };
    assert_eq!(fake.item_field(&item, "Status").as_deref(), Some(want));
    fake.age_item(&item, ago);
    key
}

#[test]
fn the_default_text_counts_the_tickets_that_ended_long_ago_and_all_lists_them() {
    let (fake, c, b) = crew();
    // counted: ended, old, and the log supports the Status
    let counted = [
        ended(&fake, &c, &b, true, 15 * DAY),
        ended(&fake, &c, &b, false, 90 * DAY),
        ended(&fake, &c, &b, false, 400 * DAY),
    ];
    // listed: a ticket that ended 13 days ago, a ticket that has not ended (at any age), and
    // an old Done that no signed message supports
    let dropped_recent = ended(&fake, &c, &b, false, 13 * DAY);
    let (open, open_old) = assigned(&fake, &c, &b);
    fake.age_item(&fake.item_of_issue(open).expect("item"), 90 * DAY);
    let (unproved, done_unproved) = assigned(&fake, &c, &b);
    let item = fake.item_of_issue(unproved).expect("item");
    fake.set_item(&item, "Status", "Done");
    fake.age_item(&item, 90 * DAY);

    let o = run_ok(&fake, &c, &["status"]);
    let text = &o.stdout;
    assert!(text.contains("\ntickets (3 of 6):\n"), "{text}");
    let rows = ticket_rows(text);
    assert_eq!(rows.len(), 4, "{text}");
    assert_eq!(
        rows[3], "  ended more than 14 days ago: Done 1, Dropped 2; show them with --all",
        "{text}"
    );
    let row = |text: &str, key: &str| {
        ticket_rows(text)
            .into_iter()
            .any(|l| l.split_whitespace().next() == Some(key))
    };
    for key in [&open_old, &dropped_recent, &done_unproved] {
        assert!(row(text, key), "{key} is not listed: {text}");
    }
    for key in &counted {
        assert!(
            !text.contains(&format!("{key} ")),
            "{key} is listed: {text}"
        );
    }
    assert!(
        text.contains("board against signed log: 1 mismatch(es)")
            && text.contains(&format!("  ! {done_unproved}: board Status is Done")),
        "{text}"
    );

    // `--all` lists each ticket
    let o = run_ok(&fake, &c, &["status", "--all"]);
    let all = &o.stdout;
    assert!(all.contains("\ntickets (6):\n"), "{all}");
    assert_eq!(ticket_rows(all).len(), 6, "{all}");
    assert!(!all.contains("ended more than"), "{all}");
    for key in &counted {
        assert!(row(all, key), "{key} is not listed: {all}");
    }
    // the JSON has each ticket, and the queue view has no count line
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["tickets"].as_array().unwrap().len(), 6, "{v}");
    for key in JSON_KEYS {
        assert!(v.get(key).is_some(), "{key} missing: {v}");
    }
    let o = run_ok(&fake, &c, &["status", "--queue"]);
    assert!(!o.stdout.contains("ended more than"), "{}", o.all());
    assert!(o.stdout.contains(&open_old), "{}", o.all());
    no_unhandled(&fake);
}

#[test]
fn the_default_text_lists_the_newest_ended_tickets_and_counts_the_others() {
    let (fake, c, b) = crew();
    // an owner merge without a passed verify: `close` posts the note that never goes away
    let unverified = |ago: i64| {
        let (t, key) = assigned(&fake, &c, &b);
        let ts = t.to_string();
        run_ok(&fake, &b, &["take", &ts]);
        let pr = fake.pr_for(t, &b.name);
        fake.cross_reference(t, pr.number);
        fake.merge_pr(pr.number);
        fake.close_issue(t);
        run_ok(&fake, &c, &["close", &ts]);
        fake.age_item(&fake.item_of_issue(t).expect("item"), ago);
        key
    };
    // old with the note: counted, and the line says so. Young with the note: listed, no cap.
    let noted_old = unverified(30 * DAY);
    let noted_young = unverified(2 * DAY);
    let done_old = ended(&fake, &c, &b, true, 20 * DAY);
    // 22 tickets that ended in the last 14 days without a finding: 2 over the cap. The two
    // with the oldest change are counted.
    let oldest = ended(&fake, &c, &b, false, 13 * DAY);
    let recent: Vec<String> = (0..21)
        .map(|i| ended(&fake, &c, &b, false, 3600 + i * 60))
        .collect();
    let (open, open_key) = assigned(&fake, &c, &b);
    fake.age_item(&fake.item_of_issue(open).expect("item"), 90 * DAY);

    let o = run_ok(&fake, &c, &["status"]);
    let text = &o.stdout;
    // 20 of the 22, the young ticket with the note and the open ticket
    assert!(text.contains("\ntickets (22 of 26):\n"), "{text}");
    let rows = ticket_rows(text);
    let listed = |key: &str| {
        rows.iter()
            .any(|l| l.split_whitespace().next() == Some(key))
    };
    for key in recent[..20].iter().chain([&noted_young, &open_key]) {
        assert!(listed(key), "{key} is not listed: {text}");
    }
    for key in [&oldest, &recent[20], &noted_old, &done_old] {
        assert!(!listed(key), "{key} is listed: {text}");
    }
    assert!(
        text.contains(
            "  and 2 more that ended in the last 14 days: Done 0, Dropped 2; show them with --all\n  ended more than 14 days ago: Done 2 (1 merged without verify), Dropped 0; show them with --all\n"
        ),
        "{text}"
    );
    // the rows, the two counts: every ticket is in one place
    let ticket_lines = rows
        .iter()
        .filter(|l| l.trim_start().starts_with(REPO))
        .count();
    assert_eq!(ticket_lines + 2 + 2, 26, "{text}");
    // the marker line of the young ticket is there, the one of the old ticket is not
    assert_eq!(
        text.matches("    ! merged without verify").count(),
        1,
        "{text}"
    );

    let o = run_ok(&fake, &c, &["status", "--all"]);
    let all = &o.stdout;
    assert!(all.contains("\ntickets (26):\n"), "{all}");
    assert!(
        !all.contains(" more that ended") && !all.contains("ended more than"),
        "{all}"
    );
    assert_eq!(
        all.matches("    ! merged without verify").count(),
        2,
        "{all}"
    );
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["tickets"].as_array().unwrap().len(), 26, "{v}");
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

#[test]
#[ignore = "a measurement: slow"]
fn measure_the_text_of_status_on_an_aged_board() {
    let n = |k: &str, d: usize| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let (done, dropped, events) = (n("CB_DONE", 280), n("CB_DROPPED", 20), n("CB_EVENTS", 600));
    let (fake, c, b) = crew();
    for i in 0..done + dropped {
        ended(&fake, &c, &b, i < done, (20 + i as i64 % 60) * DAY);
    }
    // old events: one edited message in 15, the others of senders that no registry knows
    for i in 0..events {
        let ago = (16 + i as i64 % 45) * DAY;
        if i % 15 == 0 {
            edited_message(&fake, &b, ago);
        } else {
            ghost_message(&fake, &b, &format!("ghost@old-{}", i % 7), ago);
        }
    }
    // what stays in the list: two recent events, an owner comment that somebody else edited,
    // a ticket that ended a day ago, two open tickets and an old Done without proof
    ghost_message(&fake, &b, "ghost@new-host", 3600);
    edited_message(&fake, &b, 2 * DAY);
    // many events of the last 14 days (test runs): one bad signature in 20
    for i in 0..n("CB_RECENT_EVENTS", 800) {
        let ago = 600 + (i as i64 * 1400) % (13 * DAY);
        if i % 20 == 0 {
            let at = now_epoch() - ago;
            let text = sign_ts(&c.key, THREAD, &b.name, "all", Kind::Info, "forged", at);
            fake.comment_at(THREAD, OWNER, &text, at, at);
        } else {
            ghost_message(&fake, &b, &format!("ghost@run-{}", i % 9), ago);
        }
    }
    for i in 0..n("CB_RECENT_ENDED", 40) {
        ended(&fake, &c, &b, false, 3600 + i as i64 * 7200);
    }
    edited_owner_comment(&fake, &b, 50 * DAY);
    ended(&fake, &c, &b, true, DAY);
    assigned(&fake, &c, &b);
    assigned(&fake, &c, &b);
    let (unproved, _) = assigned(&fake, &c, &b);
    let item = fake.item_of_issue(unproved).expect("item");
    fake.set_item(&item, "Status", "Done");
    fake.age_item(&item, 40 * DAY);
    for i in 0..n("CB_LEFT", 20) {
        left(&fake, &format!("hermes@left-{i}"));
    }
    for i in 0..n("CB_REJECTED", 40) {
        rejected(&fake, &format!("hermes@rej-{i}"));
    }
    fake.set_field_options("Agent", std::slice::from_ref(&b.name));
    fake.page_lists(100);
    fake.page_comment_feed(100);
    fake.page_issue_comments(100);

    let plain = run_ok(&fake, &c, &["status"]).stdout;
    let all = run_ok(&fake, &c, &["status", "--all"]).stdout;
    println!(
        "== status: {} bytes, {} lines; status --all: {} bytes, {} lines",
        plain.len(),
        plain.lines().count(),
        all.len(),
        all.lines().count()
    );
    // the sections of the default text by size: a section starts at a line without indent
    let mut sections: Vec<(String, usize, usize)> = Vec::new();
    for l in plain.lines() {
        if l.starts_with(' ') && !sections.is_empty() {
            let last = sections.last_mut().expect("a section");
            last.1 += 1;
            last.2 += l.len() + 1;
        } else {
            let name: String = l.chars().take(40).collect();
            sections.push((name, 1, l.len() + 1));
        }
    }
    for (name, lines, bytes) in &sections {
        if *lines > 1 {
            println!("{lines:>5} lines {bytes:>7} bytes  {name}");
        }
    }
    println!("{plain}");
    no_unhandled(&fake);
}
