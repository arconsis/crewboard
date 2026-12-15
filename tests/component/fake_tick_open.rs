//! What `tick` reads of the board (spec/events#size-limits). On a board with more than 100
//! listed items, the first tick of a UTC day reads the whole item listing. Each other tick
//! reads no listing: it finds new tickets by their issues and reads by id only the items of
//! the tickets that did not end. A smaller board is read whole at every tick.

use crate::support::board::{Out, REPO};
use crate::support::headless::{Hub, Scenario, TICKET};
use crewboard::config::ConfigDir;
use crewboard::protocol::names::AgentName;

const TICKET_ITEM: &str = "PVTI_ticket";
const LEFT: &str = "left for the interactive coordinator";

/// A hub whose Review ticket the tick leaves at every run (the coordinator may not merge).
fn small_hub() -> Hub {
    Hub::new(Scenario {
        body: "Goal: fix it\nGate: ci\n",
        may_merge: false,
        ci_green: true,
    })
}

/// [`small_hub`] with `others` more items in the listing, each with the Status Done.
fn hub_with(others: usize) -> Hub {
    let h = small_hub();
    h.board.seed_inert_items(others);
    for i in 0..others {
        h.board
            .set_item(&format!("PVTI_inert_{i:05}"), "Status", "Done");
    }
    h
}

/// A board with more than 100 listed items: only the first tick of a day reads the listing.
fn hub() -> Hub {
    hub_with(110)
}

/// One tick that ends with exit 0: its output and the index of its first request.
fn tick(h: &Hub) -> (Out, usize) {
    let at = h.requests().len();
    let o = h.headless(&["tick"]);
    assert_eq!(o.code, 0, "{}", o.all());
    (o, at)
}

/// The requests for a page of the item listing since request `from`.
fn listing_reads(h: &Hub, from: usize) -> usize {
    h.requests()[from..]
        .iter()
        .filter(|r| r.path == "/graphql" && r.body.contains("items(first:100"))
        .count()
}

/// Does a read by id since request `from` name item `id`?
fn read_by_id(h: &Hub, from: usize, id: &str) -> bool {
    h.requests()[from..].iter().any(|r| {
        r.path == "/graphql"
            && r.body.contains("nodes(ids:")
            && r.body.contains(&format!("\"{id}\""))
    })
}

/// A new ticket of the interactive coordinator, assigned to the dev: its number and its item.
fn new_ticket(h: &Hub, title: &str) -> (u64, String) {
    let t = h
        .board
        .ticket_issue(title, "Goal: a ticket.\n\nGate: ci\n", &["crew:work"]);
    let o = h.interactive(&["assign", &t.to_string(), "--to", &h.dev.name]);
    assert_eq!(o.code, 0, "{}", o.all());
    let item = h.board.item_of_issue(t).expect("item");
    (t, item)
}

/// 30 closed `crew:work` issues that are no tickets. The tick looks at the 30 newest closed
/// issues at every run and reads the ticket of each one that it knows; the fake gives the 30
/// with the lowest numbers. With these, a ticket that is made later and then closed is outside
/// that sample.
fn fill_closed_sample(h: &Hub) {
    for i in 0..30 {
        let n = h
            .board
            .ticket_issue(&format!("closed {i}"), "no ticket", &["crew:work"]);
        h.board.close_issue(n);
    }
}

/// The reads of the comments of issue `n` since request `from`.
fn comment_reads(h: &Hub, from: usize, n: u64) -> usize {
    let part = format!("/issues/{n}/comments");
    h.requests()[from..]
        .iter()
        .filter(|r| r.method == "GET" && r.path.contains(&part))
        .count()
}

/// The state file of the headless config dir.
fn state_text(h: &Hub) -> String {
    let name = AgentName::parse("claude@fake-a").unwrap();
    let path = ConfigDir(h.headless_dir.path().to_path_buf()).state_path("fake", &name);
    std::fs::read_to_string(path).unwrap()
}

/// The owner drops a ticket and closes its issue.
fn end(h: &Hub, t: u64, item: &str) {
    h.board.set_item(item, "Status", "Dropped");
    h.board.close_issue(t);
}

/// The requests of a tick on a board with `tickets` ended tickets that the tick knows and
/// `others` more Done items: the listing pages of the first tick, then the listing pages, the
/// reads by id of an ended ticket and all requests of a later tick.
fn costs(tickets: usize, others: usize) -> (usize, usize, bool, usize) {
    let h = hub_with(others);
    fill_closed_sample(&h);
    let made: Vec<(u64, String)> = (0..tickets)
        .map(|i| new_ticket(&h, &format!("ticket {i}")))
        .collect();
    // 10 items per page: a listing of many pages from few items
    h.board.page_item_list(10);
    let (_, at) = tick(&h);
    let first = listing_reads(&h, at);
    // the first tick learned the tickets already (it scans the open issues for its Review
    // item); this tick reads their items by id
    let (_, at) = tick(&h);
    for (_, item) in &made {
        assert!(read_by_id(&h, at, item));
    }
    for (t, item) in &made {
        end(&h, *t, item);
    }
    // this tick reads the ended tickets once more and notes them
    let (_, at) = tick(&h);
    assert!(read_by_id(&h, at, &made[0].1));
    let (o, at) = tick(&h);
    // the Review ticket of the hub is still handled
    assert!(o.stdout.contains(LEFT), "{}", o.all());
    assert!(read_by_id(&h, at, TICKET_ITEM));
    (
        first,
        listing_reads(&h, at),
        read_by_id(&h, at, &made[0].1),
        h.requests().len() - at,
    )
}

#[test]
fn a_tick_after_the_first_of_the_day_costs_the_same_on_a_board_with_many_ended_items() {
    let (first_small, listing_small, ended_small, all_small) = costs(2, 110);
    let (first_big, listing_big, ended_big, all_big) = costs(7, 410);
    // control: the first tick of the day reads the whole listing, and it grows with the board
    assert!(first_small >= 11, "{first_small}");
    assert!(first_big >= first_small + 30, "{first_big} / {first_small}");
    // a later tick reads no listing and no ended ticket, at any size of the board
    assert_eq!((listing_small, ended_small), (0, false));
    assert_eq!((listing_big, ended_big), (0, false));
    assert_eq!(all_big, all_small, "requests of a later tick");
}

#[test]
fn a_tick_without_the_listing_finds_a_ticket_that_its_config_dir_never_saw() {
    let h = hub();
    let _ = tick(&h);
    // the interactive coordinator makes a ticket, and a person moves it to Review by hand
    let (t, item) = new_ticket(&h, "new to the headless dir");
    h.board.set_item(&item, "Status", "Review");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(read_by_id(&h, at, &item));
    assert!(
        o.stdout.contains(&format!("{LEFT}: {REPO}#{t}, ")),
        "{}",
        o.all()
    );
    // a ticket whose issue was closed before the config dir saw it: found in the newest closed
    // issues
    let (closed, closed_item) = new_ticket(&h, "closed before the headless dir saw it");
    h.board.close_issue(closed);
    let (_, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(read_by_id(&h, at, &closed_item));
}

#[test]
fn a_tick_without_the_listing_sees_a_status_written_by_hand() {
    let h = hub();
    let (o, _) = tick(&h);
    assert!(o.stdout.contains(&format!("{LEFT}: {REPO}#{TICKET}, ")));
    // a person moves the open Review ticket away, and back
    h.board.set_item(TICKET_ITEM, "Status", "Backlog");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(
        o.stdout.contains("tick: no ticket in Review"),
        "{}",
        o.all()
    );
    h.board.set_item(TICKET_ITEM, "Status", "Review");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(
        o.stdout.contains(&format!("{LEFT}: {REPO}#{TICKET}, ")),
        "{}",
        o.all()
    );
}

#[test]
fn an_ended_ticket_whose_issue_is_open_again_is_read_again() {
    let h = hub();
    fill_closed_sample(&h);
    let _ = tick(&h);
    let (t, item) = new_ticket(&h, "ends and comes back");
    let _ = tick(&h);
    end(&h, t, &item);
    let _ = tick(&h);
    let (o, at) = tick(&h);
    assert!(!read_by_id(&h, at, &item));
    assert!(!o.stdout.contains(&format!("#{t}")), "{}", o.all());
    // the owner opens the issue again and moves the ticket to Review by hand
    h.board.reopen_issue(t);
    h.board.set_item(&item, "Status", "Review");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(read_by_id(&h, at, &item));
    assert!(
        o.stdout.contains(&format!("{LEFT}: {REPO}#{t}, ")),
        "{}",
        o.all()
    );
}

#[test]
fn a_tick_without_the_listing_names_an_open_ticket_whose_item_is_archived() {
    let h = hub();
    let _ = tick(&h);
    h.board.archive_item(TICKET_ITEM);
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(
        o.stdout.contains("tick: no ticket in Review"),
        "{}",
        o.all()
    );
    assert!(
        o.stdout.contains(&format!(
            "archived item: {REPO}#{TICKET}: the board item {TICKET_ITEM} is archived (Status Review)"
        )),
        "{}",
        o.all()
    );
    assert!(o.stdout.contains("told the owner: "), "{}", o.all());
    // a ticket that the config dir never saw: this tick finds it by its issue and names it
    let (t, item) = new_ticket(&h, "archived before the headless dir saw it");
    h.board.archive_item(&item);
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(
        o.stdout.contains(&format!(
            "archived item: {REPO}#{t}: the board item {item} is archived"
        )),
        "{}",
        o.all()
    );
}

#[test]
fn a_tick_without_the_listing_stops_when_a_read_fails() {
    let h = hub();
    let _ = tick(&h);
    // control: the tick after the first one handles the Review ticket
    let (o, _) = tick(&h);
    assert!(o.stdout.contains(LEFT), "{}", o.all());
    // the list of the open issues cannot be read: no ticket is handled, nothing is written
    h.fail_get("issues?labels=", 422);
    let writes = h.writes().len();
    let o = h.headless(&["tick"]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(o.stdout.is_empty(), "{}", o.all());
    assert_eq!(h.writes().len(), writes);
    h.fail_nothing();
    // the comments of an issue that the config dir does not know cannot be read: the tick
    // stops too, and the state file is as it was
    let unknown = h
        .board
        .ticket_issue("not readable", "no ticket yet", &["crew:work"]);
    h.fail_get(&format!("/issues/{unknown}/comments"), 422);
    let state = state_text(&h);
    let o = h.headless(&["tick"]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(o.stdout.is_empty(), "{}", o.all());
    assert_eq!(h.writes().len(), writes);
    assert_eq!(state_text(&h), state);
    h.fail_nothing();
    // the items cannot be read by id
    h.board.item_read_error("Something went wrong");
    let o = h.headless(&["tick"]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(o.stdout.is_empty(), "{}", o.all());
    assert_eq!(h.writes().len(), writes);
}

#[test]
fn a_board_of_one_listing_page_is_read_whole_at_every_tick() {
    let h = small_hub();
    for run in 0..3 {
        let (o, at) = tick(&h);
        assert_eq!(listing_reads(&h, at), 1);
        assert!(o.stdout.contains(LEFT), "{}", o.all());
        // the first tick scans the issues for its Review item; after it, no tick lists the
        // issues to find new tickets
        let lists = h.requests()[at..]
            .iter()
            .filter(|r| r.path.contains("/issues?labels="))
            .count();
        assert_eq!(lists, usize::from(run == 0), "tick {run}");
    }
}

#[test]
fn a_tick_without_the_listing_reads_a_board_item_without_a_ticket_by_id() {
    let h = hub();
    // a person put an item on the board by hand: no signed info comment names it
    h.board
        .item("PVTI_by_hand", &[("Status", "Review"), ("Gate", "x")]);
    let line = format!(
        "{LEFT}: PVTI_by_hand, a board item in Review has no signed info comment with its ticket\n"
    );
    let (o, at) = tick(&h);
    assert!(listing_reads(&h, at) >= 1);
    assert!(o.stdout.contains(&line), "{}", o.all());
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(read_by_id(&h, at, "PVTI_by_hand"));
    assert!(o.stdout.contains(&line), "{}", o.all());
    // a person moves it by hand: the next tick sees that
    h.board.set_item("PVTI_by_hand", "Status", "Backlog");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(!o.stdout.contains("PVTI_by_hand"), "{}", o.all());
}

#[test]
fn an_issue_without_a_ticket_is_read_again_only_when_it_changes() {
    let h = hub();
    let _ = tick(&h);
    let open = h
        .board
        .ticket_issue("filed by hand", "Goal: x.\n\nGate: ci\n", &["crew:work"]);
    let closed = h
        .board
        .ticket_issue("closed by hand", "no ticket", &["crew:work"]);
    h.board.close_issue(closed);
    let line = "open `crew:work` issues without a signed info comment that names a board item: 1 (";
    // the first tick that sees them reads their comments, and names the open one
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert_eq!(
        (comment_reads(&h, at, open), comment_reads(&h, at, closed)),
        (1, 1)
    );
    assert!(o.stdout.contains(line), "{}", o.all());
    // no change: no read, and the line stays
    let (o, at) = tick(&h);
    assert_eq!(
        (comment_reads(&h, at, open), comment_reads(&h, at, closed)),
        (0, 0)
    );
    assert!(o.stdout.contains(line), "{}", o.all());
    // a new comment on each: one read each
    h.board.owner_comment(open, "a note");
    h.board.owner_comment(closed, "a note");
    let (_, at) = tick(&h);
    assert_eq!(
        (comment_reads(&h, at, open), comment_reads(&h, at, closed)),
        (1, 1)
    );
    let (_, at) = tick(&h);
    assert_eq!(
        (comment_reads(&h, at, open), comment_reads(&h, at, closed)),
        (0, 0)
    );
    // the coordinator makes the open one a ticket: the tick reads it and the line goes
    let o = h.interactive(&["assign", &open.to_string(), "--to", &h.dev.name]);
    assert_eq!(o.code, 0, "{}", o.all());
    let item = h.board.item_of_issue(open).expect("item");
    let (o, at) = tick(&h);
    assert_eq!(comment_reads(&h, at, open), 1);
    assert!(read_by_id(&h, at, &item));
    assert!(
        !o.stdout
            .contains("without a signed info comment that names"),
        "{}",
        o.all()
    );
}

/// Review finding 1: an ended ticket with an archived item is noted as such. The owner
/// restores the item and opens the issue again: the next tick reads the ticket.
#[test]
fn a_restored_item_of_a_ticket_that_is_open_again_is_read_again() {
    let h = hub();
    fill_closed_sample(&h);
    let _ = tick(&h);
    let (t, item) = new_ticket(&h, "archived, then back");
    let _ = tick(&h);
    end(&h, t, &item);
    h.board.archive_item(&item);
    // this tick reads the archived item of the ended ticket and notes it; the next does not
    let (_, at) = tick(&h);
    assert!(read_by_id(&h, at, &item));
    let (_, at) = tick(&h);
    assert!(!read_by_id(&h, at, &item));
    h.board.restore_item(&item);
    h.board.reopen_issue(t);
    h.board.set_item(&item, "Status", "Review");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(read_by_id(&h, at, &item));
    assert!(
        o.stdout.contains(&format!("{LEFT}: {REPO}#{t}, ")),
        "{}",
        o.all()
    );
}

/// Review finding 3: an ended ticket is opened, moved and closed again between two ticks. Its
/// issue is among the newest closed ones, so the tick reads its item.
#[test]
fn an_ended_ticket_that_was_open_between_two_ticks_is_read_again() {
    let h = hub();
    let _ = tick(&h);
    let (t, item) = new_ticket(&h, "open for a moment");
    let _ = tick(&h);
    end(&h, t, &item);
    let _ = tick(&h);
    let _ = tick(&h);
    assert!(state_text(&h).contains(&item), "the ended item is noted");
    // between two ticks: open again, moved to Review by hand, closed again
    h.board.reopen_issue(t);
    h.board.set_item(&item, "Status", "Review");
    h.board.close_issue(t);
    let (_, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(read_by_id(&h, at, &item));
    // the tick handled it as a Review ticket: it read the ticket itself
    assert!(comment_reads(&h, at, t) >= 1);
}

/// Review finding 5: the item of an open ticket is gone from the board. The tick does not go
/// on without the ticket: it reads the whole listing in the same run and says so.
#[test]
fn an_open_ticket_whose_item_is_gone_makes_the_tick_read_the_whole_listing() {
    let h = hub();
    let _ = tick(&h);
    let (t, item) = new_ticket(&h, "item removed");
    let (o, at) = tick(&h);
    assert_eq!(listing_reads(&h, at), 0);
    assert!(!o.stdout.contains("is not on the board"), "{}", o.all());
    assert!(read_by_id(&h, at, &item), "{}", o.all());
    h.board.delete_item(&item);
    let (o, at) = tick(&h);
    assert!(
        listing_reads(&h, at) >= 1,
        "{}\n{}",
        o.all(),
        state_text(&h)
    );
    assert!(
        o.stdout.contains(&format!(
            "the board item {item} of the open ticket {REPO}#{t} is not on the board: this tick read the whole item listing\n"
        )),
        "{}",
        o.all()
    );
    // the Review ticket of the hub is still handled
    assert!(o.stdout.contains(&format!("{LEFT}: {REPO}#{TICKET}, ")));
}
