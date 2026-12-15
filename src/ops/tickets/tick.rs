//! `tick` (spec/agents#headless-coordinator): the headless coordinator's work that needs
//! no event.
//!
//! The tick reads the tickets in Review. For each one whose Gate is CI only it runs the
//! existing `verify` and, when that passes, the existing `merge`. It has no checks of its own
//! for the merge: AUTHORITY.md, the evidence, the CI run, the head SHA and the Gate rule all
//! live in `verify` and `merge_ticket`. Every other Review ticket gets one line, "left for
//! the interactive coordinator: ...", and nothing is written for it.
//!
//! A Review ticket whose Gate is `checks: a, b` and whose `done` is a local run is verified by
//! the checks of the tool (`one_checks`), when the caller gave a checkout. It is never merged.
//!
//! A ticket in Review whose issue is closed and whose PR the owner
//! merged by hand is closed (`owner_merge`). That is no judgment, so it needs no Gate rule.
//!
//! The same close for a ticket in In Progress, Blocked or Ready whose issue is
//! closed (`owner_closed_lines`). The owner may merge while the dev works, and the dev then runs
//! `block` to free the slot ([`merged_pr`]). The issue state comes with the board items that the
//! tick reads anyway (`content{... on Issue{state}}` in the item fragment). Read cost per tick:
//! zero for a ticket whose issue is open. A ticket whose issue is closed costs the read of the
//! ticket (issue, comments, item) and the PR lookup of `close`; a closed issue whose PR
//! the owner did not merge repeats that every tick. An owner-route ticket costs the PR (1), its
//! files and, for a merged patch-only PR, the patch and up to 5 files: at most 8 requests plus
//! extra pages (the normal search of PRs is not made for it). No note, no line then.
//!
//! A ticket PR that was merged without a passed `verify` gets one signed `info`
//! (`merged_unverified`). That is a fact, not a judgment.
//!
//! The assignee of an In Progress ticket whose PR was merged gets one signed `info`
//! (`merged_pr`). That is a fact, too.
//!
//! A ticket that the tick loads goes through the note check (`own_notes`): a signed note of this
//! coordinator that is gone gives one `!! SECURITY EVENT: deleted-message !!` block and one
//! report to the owner. It costs no extra read.
//!
//! With `unattended_coordinator` of AUTHORITY.md on (spec/agents#unattended-coordinator), the tick
//! also prints the tickets that need the judgment of a coordinator, one line `needs judgment:
//! <key>, <reason>` for each, and one line with the mode and the verdicts of the UTC day
//! (`judgment_lines`). It writes nothing to GitHub for them. Read cost: the comment feed of the
//! day (one conditional read per repo), the comments of each Blocked ticket and of each Ready
//! ticket without an agent, and the comments of a Backlog ticket without an agent that has a
//! Gate, once per change of its board item. A read for the list that fails is one line, and the
//! tick goes on. With the key off the tick reads and prints nothing of this.
//!
//! With `unattended_coordinator: verify-and-merge` the tick also merges a Review ticket whose
//! Gate is prose, when the latest `done` has a passing verify result of the unattended
//! coordinator and the tick saw that pass at an earlier run, with the ticket in Review all the
//! time (`one_judged`, `note_results`, `mark_left_review`). The tick
//! has no rule of its own for that either: `merge_ticket` decides from AUTHORITY.md and the
//! signed log, as it does for the command `merge`. No model takes part in the merge. When the
//! verdicts of the day are used, the tick tells the owner once per UTC day (`judgment_lines`).
//!
//! An open ticket whose board item is archived is not in the item listing, so none of the above
//! sees it. The tick prints one line `archived item: <key>: ...` for it and tells the owner
//! once (`archived_item_lines`). Read cost: one read by id (per 100) of the index tickets that
//! the listing does not name and that are not noted as ended; zero when there is none, and zero
//! for a tick that reads no listing. Only a ticket that the local index knows is found.
//!
//! What the tick reads of the board (spec/events#size-limits). A board whose item listing is
//! one page (`WHOLE_READ_MAX_ITEMS`) is read whole at every tick: the item listing, then every
//! listed item by id (`read_whole`). On a larger board only the first tick of a UTC day does
//! that. Each other tick reads no listing (`read_open`): it finds new tickets by their issues,
//! as `status` does, and reads by id only the items of the tickets that did not end. Its cost
//! follows the number of open tickets, not the number of items that the board ever had. The state holds what the last
//! whole read found (`note_read`): the items of the ended tickets, which are not read, and the
//! items without a ticket, which are read by id.
//!
//! A lost event cannot hide a finished ticket from the tick. A second run changes nothing: a
//! merged ticket is Done, a verified ticket is not verified again (`verify_result` for the
//! latest `done`), and a refused merge writes nothing.

use super::merge::merge_ticket;
use super::verify::verify_by_tick;
use super::{Me, me_of, merged_pr, merged_unverified, owner_merge, owner_net};
use crate::base::{TicketRef, ids};
use crate::error::{CbError, CbResult};
use crate::headless::Gate;
use crate::ops::{AgentCtx, World, load_world};
use crate::rules::Role;
use crate::rules::fields::Field;
use crate::rules::status::Status;
use crate::services::ticket_index::{
    discover_closed_tickets, discover_new_tickets, discover_tickets,
};
use crate::services::ticket_loader::{Ticket, load_ticket};
use crate::ticket::{latest_done, verify_result};
use crate::unattended::Need;

/// How many times the tick starts the checks of one ticket. After that a person decides.
const MAX_CHECK_RUNS: u32 = 5;

/// The note that the log line starts with (spec/agents#headless-coordinator).
const LEFT: &str = "left for the interactive coordinator";

/// The rows of the board items with `status` whose issue the cache knows.
fn rows_of(
    items: &[crate::items::ItemSnapshot],
    cache: &crate::state::StateCache,
    project: u64,
    status: Status,
) -> Vec<crate::ticket::TicketRow> {
    items
        .iter()
        .filter(|it| {
            it.project_number.is_none_or(|n| n == project) && status.is(it.get(Field::Status))
        })
        .filter_map(|it| {
            let (key, _) = cache
                .index
                .tickets
                .iter()
                .find(|(_, v)| v.as_str() == it.id.as_str())?;
            // The rows of this view carry no priority and no order.
            Some(crate::ticket::TicketRow {
                order: None,
                ..crate::ticket::TicketRow::from_item(it, key)?
            })
        })
        .collect()
}

/// One line for a ticket that the tick does not handle.
fn left(key: &str, why: &str) -> String {
    format!("{LEFT}: {key}, {why}\n")
}

/// What the tick reads once: the world, the coordinator and the board items.
struct Scan<'a> {
    world: &'a World,
    me: &'a Me,
    items: &'a [crate::items::ItemSnapshot],
    project: u64,
    lim: crate::late::Expect,
    now: i64,
    /// The `deleted-message` events that the tick reported to the owner. Their notes are
    /// forgotten after the caller printed the output ([`TickOut::settle`]), not before: a tick
    /// that fails later, or whose output is not printed, raises them again.
    shown: std::cell::RefCell<Vec<crate::events::SecurityEvent>>,
    /// Where the checks of a typed Gate run, when the caller gave a checkout.
    checks: Option<&'a TickChecks>,
    /// The mode and the budget of the unattended coordinator (AUTHORITY.md).
    coord: crate::ops::unattended::Settings,
    /// The Review tickets whose latest `done` has a passing verify result of the unattended
    /// coordinator and that this tick did not merge: for the daily digest. Empty while the
    /// unattended coordinator is off.
    judged: std::cell::RefCell<Vec<String>>,
    /// The model wakes that the caller counted, when it is a unit that starts a model.
    model_wakes: Option<&'a ModelWakes>,
}

/// The count of the model wakes of the unattended coordinator, as the unit of a
/// `wake --tick --runtime` holds it: a UTC day (`YYYY-MM-DD`, empty when the unit has no count
/// yet) and the wakes of that day. The daily digest names the count of the day before today,
/// against the limit of a day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelWakes {
    pub day: String,
    pub count: u32,
    /// The model wakes that the unit starts in one UTC day at most (the limit of the wake
    /// policy; `ops` does not read the wake module, so the unit passes it).
    pub limit: u32,
}

/// What the tick needs to run the checks of a ticket whose Gate is `checks: ...`.
pub struct TickChecks {
    /// A git checkout of the repo of the PRs.
    pub repo_dir: std::path::PathBuf,
    /// Where the logs of all runs are kept.
    pub log_root: std::path::PathBuf,
}

/// The ids of the board items that the tick acts on, by what it does with them.
struct Buckets {
    /// In Review: the tick verifies and merges them, or leaves them.
    review: Vec<crate::base::ItemId>,
    /// In Progress and old enough for an escalated stale-work marker.
    old: Vec<crate::base::ItemId>,
    /// In Progress with a PR in the Evidence field, for the merged-PR note.
    pr: Vec<crate::base::ItemId>,
    /// In work (In Progress, Blocked, Ready) whose issue is closed (the state comes with the
    /// items).
    closed: Vec<crate::base::ItemId>,
    /// Blocked, issue not closed. Empty while the unattended coordinator is off, as the two
    /// lists after it are.
    blocked: Vec<crate::base::ItemId>,
    /// Ready without an agent, issue not closed.
    ready_unassigned: Vec<crate::base::ItemId>,
    /// Backlog without an agent and with a Gate, issue not closed: a reassign may have returned
    /// it.
    backlog_returned: Vec<crate::base::ItemId>,
}

impl Buckets {
    /// The items of the judgment list that are not in Review.
    fn judgment(&self) -> impl Iterator<Item = &crate::base::ItemId> {
        self.blocked
            .iter()
            .chain(&self.ready_unassigned)
            .chain(&self.backlog_returned)
    }

    fn of(s: &Scan<'_>) -> Buckets {
        let ids = |keep: &dyn Fn(&crate::items::ItemSnapshot) -> bool| -> Vec<crate::base::ItemId> {
            s.items
                .iter()
                .filter(|it| it.project_number.is_none_or(|n| n == s.project) && keep(it))
                .map(|it| it.id.clone())
                .collect()
        };
        let on = !s.coord.mode.is_off();
        let board_status =
            |it: &crate::items::ItemSnapshot| it.get(Field::Status).and_then(Status::parse_board);
        let in_progress_with_agent = |it: &crate::items::ItemSnapshot| {
            Status::InProgress.is(it.get(Field::Status)) && it.get(Field::Agent).is_some()
        };
        Buckets {
            review: ids(&|it| Status::Review.is(it.get(Field::Status))),
            old: ids(&|it| {
                in_progress_with_agent(it)
                    && crate::clock::parse_ts(&it.updated_at)
                        .is_some_and(|u| s.now - u > s.lim.push.min(s.lim.done) + s.lim.escalate)
            }),
            pr: ids(&|it| {
                in_progress_with_agent(it)
                    && it
                        .get(Field::Evidence)
                        .and_then(merged_pr::pr_of_evidence)
                        .is_some()
            }),
            closed: ids(&|it| is_in_work(it.get(Field::Status)) && it.issue_closed()),
            blocked: ids(&|it| {
                on && board_status(it) == Some(Status::Blocked) && !it.issue_closed()
            }),
            ready_unassigned: ids(&|it| on && crate::unattended::is_ready_candidate(it)),
            backlog_returned: ids(&|it| on && crate::unattended::is_backlog_candidate(it)),
        }
    }
}

/// The `repo#n` key of the ticket of a board item, from the cache.
fn issue_of(cache: &crate::state::StateCache, id: &crate::base::ItemId) -> Option<String> {
    cache
        .index
        .tickets
        .iter()
        .find(|(_, v)| v.as_str() == id.as_str())
        .map(|(k, _)| k.clone())
}

/// Resolves the items that the cache does not know by a scan of the issues. The Review tickets
/// come from the board itself, on every run: the cache never decides WHICH tickets exist; it
/// only saves a scan when it already knows the issue of an item.
fn discover_missing(
    ac: &AgentCtx,
    world: &World,
    cache: &mut crate::state::StateCache,
    b: &Buckets,
    judgment: bool,
) -> CbResult<Option<String>> {
    let mut scanned = false;
    if b.review
        .iter()
        .chain(&b.old)
        .chain(&b.pr)
        .any(|id| issue_of(cache, id).is_none())
    {
        discover_tickets(&ac.ctx.reader(), &world.trust, &mut cache.index)?;
        scanned = true;
    }
    // The items of the judgment list. A scan reads every open ticket, and an item that a person
    // put on the board has no ticket that a scan can find. So the tick scans for these items
    // only when an unknown item is new, and it remembers what the scan left. A scan that fails
    // here does not fail the tick: the caller prints its reason, and the next tick scans again.
    let mut scan_failed = None;
    if judgment {
        let unknown = |cache: &crate::state::StateCache| -> Vec<crate::base::ItemId> {
            b.judgment()
                .filter(|id| issue_of(cache, id).is_none())
                .cloned()
                .collect()
        };
        let before = unknown(cache);
        let new = before.iter().any(|id| {
            !cache
                .tick
                .unattended_unknown
                .iter()
                .any(|u| id == u.as_str())
        });
        if !scanned && new {
            match discover_tickets(&ac.ctx.reader(), &world.trust, &mut cache.index) {
                Ok(()) => {}
                Err(e) => scan_failed = Some(e.to_string()),
            }
        }
        if scan_failed.is_none() {
            cache.tick.unattended_unknown = unknown(cache).iter().map(|i| i.to_string()).collect();
        }
    }
    // The issue of an owner-merged ticket is closed, so the scan of open issues does not list it.
    if b.review
        .iter()
        .chain(&b.pr)
        .chain(&b.closed)
        .any(|id| issue_of(cache, id).is_none())
    {
        discover_closed_tickets(&ac.ctx.reader(), &world.trust, &mut cache.index)?;
    }
    Ok(scan_failed)
}

/// The board items of one tick.
struct BoardRead {
    /// The items that are not archived, as the item listing gives them.
    items: Vec<crate::items::ItemSnapshot>,
    /// The ids of the item listing, when this tick read it.
    listed: Option<Vec<crate::base::ItemId>>,
    /// Without a listing: the items of the read that are archived.
    archived: Vec<crate::items::ItemSnapshot>,
    /// The lines of the read for the output of the tick.
    notes: String,
}

/// A board with at most this number of listed items is read whole at every tick: its item
/// listing is one page, so the whole read costs 2 requests, and the tick sees every change of
/// the board at once.
const WHOLE_READ_MAX_ITEMS: usize = 100;

/// Does this tick read the whole item listing? Yes on a small board
/// ([`WHOLE_READ_MAX_ITEMS`], counted at the last whole read). On a larger board, yes at the
/// first tick of a UTC day, which is also the tick of the daily digest: the digest counts every
/// item. A state without the day (a new config dir, a state of an older version, a lost state)
/// reads the whole listing too, and so does a state that another board wrote (`board`: the
/// node id of the project).
fn whole_read_due(tick: &crate::state::TickState, today: &str, board: &str) -> bool {
    tick.full_read_items <= WHOLE_READ_MAX_ITEMS
        || tick.full_read_board.as_deref() != Some(board)
        || tick.full_read_day.as_deref() != Some(today)
        || crate::ops::digest::due(tick.digest_day.as_deref(), today)
}

/// The whole board: one item listing, then the items by id. A listing past its bound is an
/// error (`list too long`), never a cut list. `notes`: the lines of the read for the output.
fn read_whole(ac: &AgentCtx, notes: String) -> CbResult<BoardRead> {
    let ids = ac.ctx.board.list_item_ids(ac.ctx.client())?;
    let items = ac
        .ctx
        .board
        .read_items(ac.ctx.client(), &ids)?
        .into_iter()
        .flatten()
        .collect();
    Ok(BoardRead {
        items,
        listed: Some(ids),
        archived: Vec::new(),
        notes,
    })
}

/// The board without the item listing: the items of the tickets that did not end, by id.
/// `Err(lines)`: the index names an item that is not on the board for an open ticket, so the
/// caller reads the whole board; the lines say so in the output.
///
/// - A ticket that this config dir never saw is found by its issue
///   ([`discover_new_tickets`]): the list of the open `crew:work` issues, read whole, and the
///   newest closed ones. Only an issue that the index does not know costs a read of its
///   comments, and an issue without a signed info comment costs it again only after a change
///   of the issue. The number of such open issues is one line of the output.
/// - The ids are the tickets of the index without the ended ones (`ended_items`, and
///   `archived_ended`), and the items without a ticket of the last whole read (`other_items`).
///   One request per 100 ids. An id that GitHub cannot resolve is a deleted item: it is left
///   out, as the listing leaves it out.
/// - A ticket whose issue is in the list of the open issues, or among the newest closed ones,
///   is always read: its item leaves `ended_items` and `archived_ended` here, and the tick
///   notes it again at its end when the ticket has ended.
/// - The item of each open ticket must be in the answer. An item that is not (removed from the
///   project, and maybe added again with a new id) makes this read `Err`: the tick does not go
///   on without the ticket. The index forgets such a ticket, so the next tick reads its signed
///   info comment again.
///
/// Every read is whole or an error. What this read does not see until the next whole read is
/// listed in spec/events#what-tick-reads-of-the-board.
fn read_open(
    ac: &AgentCtx,
    world: &World,
    cache: &mut crate::state::StateCache,
) -> CbResult<Result<BoardRead, String>> {
    let reader = ac.ctx.reader();
    let tick = &mut cache.tick;
    let scan = discover_new_tickets(
        &reader,
        &world.trust,
        &mut cache.index,
        &mut tick.open_no_ticket,
        &mut tick.closed_no_ticket,
    )?;
    for key in scan.open.iter().chain(&scan.closed) {
        if let Some(id) = cache.index.tickets.get(key) {
            tick.ended_items.remove(id);
            tick.archived_ended.remove(id);
        }
    }
    let skipped = |id: &String| tick.ended_items.contains(id) || tick.archived_ended.contains(id);
    let ids: std::collections::BTreeSet<&str> = cache
        .index
        .tickets
        .values()
        .filter(|id| !skipped(id))
        .chain(
            tick.other_items
                .iter()
                .filter(|id| !tick.ended_items.contains(*id)),
        )
        .map(String::as_str)
        .collect();
    let ids: Vec<crate::base::ItemId> = ids.into_iter().map(crate::base::ItemId::from).collect();
    let (archived, items): (Vec<_>, Vec<_>) =
        crate::services::ticket_index::read_items_tolerant(&reader, &ids)?
            .into_iter()
            .partition(|it| it.archived);
    let mut notes = String::new();
    let stale: Vec<(String, String)> = scan
        .open
        .iter()
        .filter_map(|key| Some((key.clone(), cache.index.tickets.get(key)?.clone())))
        .filter(|(_, id)| !items.iter().chain(&archived).any(|it| it.id == id.as_str()))
        .collect();
    if !stale.is_empty() {
        for (key, id) in &stale {
            cache.index.tickets.remove(key);
            notes.push_str(&format!(
                "the board item {id} of the open ticket {key} is not on the board: this tick read the whole item listing\n"
            ));
        }
        return Ok(Err(notes));
    }
    if scan.open_no_ticket > 0 {
        notes.push_str(&no_ticket_line(scan.open_no_ticket));
    }
    Ok(Ok(BoardRead {
        items,
        listed: None,
        archived,
        notes,
    }))
}

/// The line of a tick without the listing about the open `crew:work` issues that are no
/// tickets.
fn no_ticket_line(n: usize) -> String {
    format!(
        "open `crew:work` issues without a signed info comment that names a board item: {n} (no ticket; the comments of such an issue are read again when the issue changes)\n"
    )
}

/// Has the ticket of `item` ended for the tick: Status Done or Dropped, and the issue closed?
/// A Done ticket also needs the owner-route judgement of this change of its item
/// ([`owner_net::is_judged`]), so a tick that does not read the item skips no judgement.
fn has_ended(
    item: &crate::items::ItemSnapshot,
    key: &str,
    cache: &crate::state::StateCache,
) -> bool {
    if !item.issue_closed() {
        return false;
    }
    match item.get(Field::Status).and_then(Status::parse_board) {
        Some(Status::Dropped) => true,
        Some(Status::Done) => crate::ticket::TicketRow::from_item(item, key)
            .is_none_or(|row| owner_net::is_judged(cache, &row)),
        _ => false,
    }
}

/// Note what this tick read, for the ticks that do not read the item listing ([`read_open`]).
/// `whole`: the UTC day, the number of listed items and the node id of the project, when this
/// tick read the whole listing; it then writes the lists new. Else the tickets that ended since the last tick join the ended
/// ones.
fn note_read(
    s: &Scan<'_>,
    cache: &mut crate::state::StateCache,
    whole: Option<(&str, usize, &str)>,
) {
    let key_of: std::collections::BTreeMap<&str, &str> = cache
        .index
        .tickets
        .iter()
        .map(|(key, id)| (id.as_str(), key.as_str()))
        .collect();
    let mine = || {
        s.items
            .iter()
            .filter(|it| it.project_number.is_none_or(|n| n == s.project))
    };
    let ended: Vec<String> = mine()
        .filter(|it| {
            key_of
                .get(it.id.as_str())
                .is_some_and(|key| has_ended(it, key, cache))
        })
        .map(|it| it.id.to_string())
        .collect();
    let Some((day, listed, board)) = whole else {
        cache.tick.ended_items.extend(ended);
        return;
    };
    // an item without a Status, or with an ended one, gives the tick nothing to do
    let other = mine()
        .filter(|it| {
            !key_of.contains_key(it.id.as_str())
                && it
                    .get(Field::Status)
                    .is_some_and(|st| !Status::parse_board(st).is_some_and(Status::ended))
        })
        .map(|it| it.id.to_string())
        .collect();
    cache.tick.ended_items = ended.into_iter().collect();
    cache.tick.other_items = other;
    cache.tick.closed_no_ticket.clear();
    cache.tick.open_no_ticket.clear();
    cache.tick.full_read_board = Some(board.to_string());
    cache.tick.full_read_day = Some(day.to_string());
    cache.tick.full_read_items = listed;
}

/// The start of the line for an open ticket whose board item is archived.
const ARCHIVED: &str = "archived item";

/// The key (`event=` line) of the note to the owner about an open ticket whose board item
/// `item` is archived. It has no `#`, so no reader takes a part of it for a repo.
fn archived_item_key(item: &crate::base::ItemId) -> String {
    format!("archived-item:{item}")
}

/// The text of that note.
fn archived_item_body(key: &str, item: &crate::base::ItemId, status: &str) -> String {
    format!(
        "The board item {item} of the open ticket {key} is archived (Status {status}).\nevent={}\nThe headless coordinator does not see this ticket in the item listing: it does not verify it, merge it or close it, and GitHub refuses every field write to the item. {}. Archive only the items of tickets that ended.\n",
        archived_item_key(item),
        crate::board::ARCHIVED_FIX
    )
}

/// The open tickets whose board item is archived (spec/events#size-limits): one line each, and
/// one signed `info` to the owner in the registry issue per item (the `event=` line of the note
/// is in the registry issue, which the tick has read, so a later tick posts nothing).
///
/// The item listing leaves an archived item out, so the tick does not get such a ticket from
/// the board. It takes the tickets of the local index whose item `listed` does not name and
/// reads these items by id, in one request per 100. An archived item of an ended ticket is
/// noted in the state and not read again, so a board with many archived ended tickets costs
/// no read. The index knows the tickets that this config dir has seen: those of its scans of
/// the open issues (the tick scans when a Review item is new to it) and those of its own
/// commands. A tick that reads the listing makes no scan for this, so a ticket that the config
/// dir never saw is not named by it; `status --check` finds every one (`ticket-item-archived`).
///
/// A tick that reads no listing has read the items of these tickets by id already: `read` holds
/// the archived ones, and nothing more is read. It found the tickets that the config dir never
/// saw by their issues, so it names them too.
fn archived_item_lines(
    ac: &AgentCtx,
    s: &Scan<'_>,
    read: &BoardRead,
    cache: &mut crate::state::StateCache,
) -> CbResult<String> {
    let found;
    let archived: &[crate::items::ItemSnapshot] = match &read.listed {
        Some(listed) => {
            found = unlisted_archived(ac, listed, cache)?;
            &found
        }
        None => &read.archived,
    };
    let mut out = String::new();
    let mut reported = None;
    for it in archived {
        let Some(key) = issue_of(cache, &it.id) else {
            continue;
        };
        let status = it.get(Field::Status);
        if it.issue_closed()
            || status
                .and_then(Status::parse_board)
                .is_some_and(Status::ended)
        {
            cache.tick.archived_ended.insert(it.id.to_string());
            continue;
        }
        let status = status.unwrap_or("not set");
        out.push_str(&format!(
            "{ARCHIVED}: {key}: the board item {} is archived (Status {status}), so this tick does not see the ticket and every write to the item fails. {}\n",
            it.id,
            crate::board::ARCHIVED_FIX
        ));
        let reported = reported.get_or_insert_with(|| {
            crate::audit::reported_by_coordinators(
                &crate::ctx::registry_msgs(ac, s.world),
                &crate::ctx::registry_late_msgs(ac, s.world),
            )
        });
        if reported.contains(&archived_item_key(&it.id)) {
            continue;
        }
        match crate::ops::registry_post::post_registry(
            ac,
            crate::protocol::names::To::Owner,
            crate::protocol::names::Kind::Info,
            crate::protocol::names::Re::None,
            &archived_item_body(&key, &it.id, status),
        ) {
            Ok(p) => out.push_str(&format!("told the owner: {}\n", p.url)),
            Err(e) => out.push_str(&format!(
                "the owner could not be told: {}\n",
                e.to_string().lines().next().unwrap_or("").trim()
            )),
        }
    }
    Ok(out)
}

/// The archived items of the index tickets that the item listing `listed` does not name and
/// that are not noted as ended: one read by id per 100 such tickets.
fn unlisted_archived(
    ac: &AgentCtx,
    listed: &[crate::base::ItemId],
    cache: &mut crate::state::StateCache,
) -> CbResult<Vec<crate::items::ItemSnapshot>> {
    let listed: std::collections::BTreeSet<&str> = listed.iter().map(|i| i.as_str()).collect();
    let index = &cache.index.tickets;
    // a restored item is listed again; an item that the index forgot is no ticket any more
    cache
        .tick
        .archived_ended
        .retain(|id| !listed.contains(id.as_str()) && index.values().any(|v| v == id));
    let unlisted: Vec<crate::base::ItemId> = index
        .values()
        .filter(|id| {
            !listed.contains(id.as_str()) && !cache.tick.archived_ended.contains(id.as_str())
        })
        .map(|id| crate::base::ItemId::from(id.as_str()))
        .collect();
    if unlisted.is_empty() {
        return Ok(Vec::new());
    }
    // an item that is not archived is only new: the listing lags
    Ok(
        crate::services::ticket_index::read_items_tolerant(&ac.ctx.reader(), &unlisted)?
            .into_iter()
            .filter(|it| it.archived)
            .collect(),
    )
}

/// The closes and the notes of the tick that need no Review judgement: the tickets whose issue
/// the owner closed, the Done tickets, the dev of a merged PR and the stale-work markers.
/// Returns their lines.
fn closes_and_notes(
    ac: &mut AgentCtx,
    s: &Scan<'_>,
    b: &Buckets,
    cache: &mut crate::state::StateCache,
    whole: Option<(&str, usize, &str)>,
) -> CbResult<String> {
    // The Done tickets that the cache knows. The tick writes nothing for them.
    let done_rows = rows_of(s.items, cache, s.project, Status::Done);
    // Close first, so the dev of a closed ticket gets no "PR merged" note after it.
    // `close_loaded` writes the state cache itself, so the cache is saved before and read after.
    ac.save_cache_required(cache)?;
    let (closed_out, closed_done) = owner_closed_lines(ac, s, &b.closed, cache)?;
    *cache = ac.load_cache();
    let mut progress_rows = rows_of(s.items, cache, s.project, Status::InProgress);
    progress_rows.retain(|r| !closed_done.contains(r.item_id.as_str()));
    let mut net = owner_net::tick_lines(ac, s.world, &done_rows, cache);
    // The dev of an In Progress ticket hears that its PR was merged.
    net.push_str(&merged_pr::tick_lines(
        ac,
        s.world,
        s.items,
        &progress_rows,
        cache,
    )?);
    net.push_str(&crate::ops::late::tick_lines(
        ac,
        s.world,
        &progress_rows,
        cache,
        s.now,
    ));
    // after the owner-route check, which decides whether a Done ticket is read again
    note_read(s, cache, whole);
    ac.save_cache_required(cache)?;
    let mut out = closed_out;
    out.push_str(&net);
    Ok(out)
}

/// The Review tickets; an item without a ticket gets a `left` line in `out`.
fn review_tickets(
    ids: &[crate::base::ItemId],
    cache: &crate::state::StateCache,
    out: &mut String,
) -> Vec<TicketRef> {
    let mut review: Vec<TicketRef> = Vec::new();
    for id in ids {
        match issue_of(cache, id).and_then(|k| TicketRef::parse(&k)) {
            Some(t) => review.push(t),
            None => out.push_str(&left(
                id.as_str(),
                "a board item in Review has no signed info comment with its ticket",
            )),
        }
    }
    review.sort();
    review
}

/// Handles each Review ticket: the owner merge, the note for a merge without a verify, the late
/// note to the owner, then verify and merge when the Gate is CI only. The lines go to `out`.
fn handle_review(
    ac: &mut AgentCtx,
    s: &Scan<'_>,
    review: Vec<TicketRef>,
    cache: &crate::state::StateCache,
    out: &mut String,
    needs: &mut Vec<(TicketRef, Need)>,
) -> CbResult<()> {
    // The time in Review is the age of the board item; the coordinator heartbeat comes
    // from the agent items already read (no extra read). The owner hears through the late path.
    let review_rows = rows_of(s.items, cache, s.project, Status::Review);
    let (verify_late, coordinator_late) =
        crate::ops::late::review_lates(&ac.ctx, s.world, &review_rows, &s.lim, s.now);
    for tref in review {
        let key = tref.to_string();
        let t = match load_ticket(&ac.ctx.reader(), &s.world.trust, &tref) {
            Ok(t) => t,
            Err(CbError::Refused(r)) => {
                out.push_str(&left(&key, &format!("not readable as a ticket: {r}")));
                continue;
            }
            Err(e) => return Err(e),
        };
        // A deleted note of this coordinator on the ticket (its comments are loaded anyway).
        out.push_str(&deleted_note_lines(ac, s, &t)?);
        // The owner merged the PR by hand: close the ticket. Other cases of a closed issue go
        // on below.
        if !t.info.open {
            match owner_merge::close_loaded(ac, s.me, &t, None) {
                Ok(l) => {
                    out.push_str(&l);
                    continue;
                }
                Err(CbError::Refused(r)) if r.rule == ids::CLOSE_NEEDS_REASON => {}
                Err(e) => return Err(e),
            }
        }
        // A merged PR without a passed verify gets one note (no refusal, no undo).
        out.push_str(&merged_unverified::check_loaded(ac, &t)?);
        // The tick reads no PR head here, so it judges no verify wait it cannot judge from the
        // comments: an owner route (`verify` refuses it, the owner merges) and a passing verify
        // of the latest `done` (whether its head is still the PR head is for the `status` scan).
        let no_verify_wait = t.agent().is_some_and(|a| {
            latest_done(&t.msgs, a).is_some_and(|(d, _)| {
                crate::ticket::is_owner_route_done(d)
                    || verify_result(&t.msgs, d, t.issue) == Some(true)
            })
        });
        if !no_verify_wait && let Some(l) = verify_late.iter().find(|l| l.subject_name() == key) {
            out.push_str(&tell_owner_review(
                ac,
                &t,
                l,
                &s.lim,
                coordinator_late.as_ref(),
                s.now,
            )?);
        }
        let lines = one(ac, s, &t, &key)?;
        // The judgment list holds a Review ticket only when this tick wrote nothing for it: the
        // ticket is then as it was loaded.
        if !s.coord.mode.is_off()
            && lines.lines().all(|l| l.starts_with(LEFT))
            && let Some(n) = crate::ops::unattended::loaded_need(&t, &cache.tick)
        {
            needs.push((tref, n));
        }
        out.push_str(&lines);
    }
    Ok(())
}

/// The judgment list (spec/agents#unattended-coordinator), for a mode that is not `off`: one line
/// for each ticket that needs the judgment of a coordinator, then the line with the mode and the
/// verdicts of today. `needs` holds the Review tickets; the other tickets come from the board
/// items, each with one read of its comments. The count is read first. When that read fails,
/// the tick lists no ticket and reads none: one line says so. A read of one ticket that fails,
/// and a failed scan (`scan_failed`), is one line each; the ticket is not on the list of this
/// tick.
fn judgment_lines(
    ac: &AgentCtx,
    s: &Scan<'_>,
    b: &Buckets,
    scan_failed: Option<&str>,
    mut needs: Vec<(TicketRef, Need)>,
) -> (String, Option<crate::unattended::Listed>) {
    use crate::unattended::{count_line, count_unread_line, need_line, unread_line};
    let coord = s.coord;
    if coord.mode.is_off() {
        return (String::new(), None);
    }
    // The state as the tick left it: `verify` and `merge` wrote it meanwhile.
    let mut cache = ac.load_cache();
    let before = cache.tick.clone();
    let used = match crate::ops::unattended::load_used_today(ac, s.world, s.now, &mut cache) {
        Ok(n) => n,
        Err(e) => return (count_unread_line(coord.mode, &e.to_string()), None),
    };
    let mut out = String::new();
    if let Some(why) = scan_failed {
        out.push_str(&unread_line("the tickets of new board items", why));
    }
    for id in b.judgment() {
        let Some(item) = s.items.iter().find(|it| &it.id == id) else {
            continue;
        };
        let backlog = crate::unattended::is_backlog_candidate(item);
        let Some(tref) = issue_of(&cache, id).and_then(|k| TicketRef::parse(&k)) else {
            // A Backlog item without a ticket is no ticket that a reassign returned.
            if !backlog {
                out.push_str(&left(
                    id.as_str(),
                    &format!(
                        "a board item in {} has no signed info comment with its ticket",
                        item.get(Field::Status).unwrap_or("?")
                    ),
                ));
            }
            continue;
        };
        // The signed log of this Backlog ticket said "not returned", and the item is as it was.
        if backlog && cache.tick.unattended_not_returned.get(id.as_str()) == Some(&item.updated_at)
        {
            continue;
        }
        let floor = crate::ops::unattended::floor_of(&cache.tick, &tref);
        match crate::ops::unattended::board_need(ac, s.world, item, &tref, floor) {
            Ok(r) => {
                if r.not_returned {
                    cache
                        .tick
                        .unattended_not_returned
                        .insert(id.to_string(), item.updated_at.clone());
                } else {
                    cache.tick.unattended_not_returned.remove(id.as_str());
                }
                if let Some(n) = r.need {
                    needs.push((tref, n));
                }
            }
            Err(e) => out.push_str(&unread_line(&tref.to_string(), &e.to_string())),
        }
    }
    cache
        .tick
        .unattended_not_returned
        .retain(|id, _| b.backlog_returned.iter().any(|b| b == id.as_str()));
    // A lost save costs the reads again at the next tick.
    if cache.tick != before {
        ac.save_cache(&mut cache);
    }
    needs.sort();
    needs.dedup();
    for (t, n) in &needs {
        out.push_str(&need_line(&t.to_string(), *n));
    }
    out.push_str(&count_line(coord.mode, used, coord.budget));
    // The verdicts of the day are used: the owner hears it once per UTC day. The memo of the
    // state saves the look at the registry; the `event=` line of the note is the truth.
    if used >= coord.budget {
        let before = cache.tick.unattended_spent_told.clone();
        match tell_budget_spent(ac, s.world, &mut cache, s.now, used, coord.budget) {
            Ok(Some(url)) => out.push_str(&format!(
                "{}: the verdicts of today are used ({used}/{}); told the owner: {url}\n",
                crate::unattended::TICK_LINE,
                coord.budget
            )),
            Ok(None) => {}
            Err(e) => out.push_str(&format!(
                "{}: the verdicts of today are used, and the owner could not be told: {}\n",
                crate::unattended::TICK_LINE,
                e.to_string().lines().next().unwrap_or("").trim()
            )),
        }
        if cache.tick.unattended_spent_told != before {
            ac.save_cache(&mut cache);
        }
    }
    let listed = crate::unattended::Listed {
        mode: coord.mode,
        needs: needs.iter().map(|(t, n)| (t.to_string(), *n)).collect(),
        used,
        budget: coord.budget,
    };
    (out, Some(listed))
}

/// Tell the owner that the verdicts of today are used: one signed `info` in the registry issue
/// per UTC day. `Some(url)` when the note was posted now.
///
/// Two things keep it at one note. The memo of the state (`cache`, which the caller saves)
/// names the day of the last note, so a later tick of the day does not even look. The `event=`
/// line of the note is in the registry issue, which the tick has read: a tick with a lost
/// state, or of another host, finds it there and posts nothing.
fn tell_budget_spent(
    ac: &AgentCtx,
    world: &World,
    cache: &mut crate::state::StateCache,
    now: i64,
    used: u32,
    budget: u32,
) -> CbResult<Option<String>> {
    let now_text = crate::clock::format_ts(now);
    let today = crate::ops::digest::day_of(&now_text);
    if cache.tick.unattended_spent_told.as_deref() == Some(today) {
        return Ok(None);
    }
    // only a report of a coordinator counts: a dev agent that posts the key does not keep
    // the note from the owner
    let reported = crate::audit::reported_by_coordinators(
        &crate::ctx::registry_msgs(ac, world),
        &crate::ctx::registry_late_msgs(ac, world),
    );
    let told = if reported.contains(&crate::ops::unattended::budget_spent_key(today)) {
        None
    } else {
        let body =
            crate::ops::unattended::budget_spent_body(today, used, budget, &ac.ctx.cfg.authority);
        let p = crate::ops::registry_post::post_registry(
            ac,
            crate::protocol::names::To::Owner,
            crate::protocol::names::Kind::Info,
            crate::protocol::names::Re::None,
            &body,
        )?;
        Some(p.url)
    };
    cache.tick.unattended_spent_told = Some(today.to_string());
    Ok(told)
}

/// What `tick` gives its caller: the output, the judgment list as values, and the deleted notes
/// that it showed in the output and reported to the owner.
pub struct TickOut {
    pub text: String,
    /// The judgment list and the verdicts of the day (spec/agents#unattended-coordinator), from
    /// the same values as the lines of `text`. `None`: the mode is `off`, or the verdicts of
    /// the day could not be read. `wake --tick --runtime` decides from it whether a model
    /// starts; it reads no printed line.
    pub judgment: Option<crate::unattended::Listed>,
    shown: Vec<crate::events::SecurityEvent>,
}

impl TickOut {
    /// Forget the reported deleted notes (`own_notes::tick_settle`). The caller calls it after
    /// the output is printed: if the print does not happen, the next tick raises them again.
    pub fn settle(&self, ac: &AgentCtx) -> CbResult<()> {
        crate::ops::own_notes::tick_settle(ac, &self.shown)
    }
}

/// `tick`: see the module text. Returns one line per Review ticket; the caller prints it, then
/// calls [`TickOut::settle`].
///
/// `model_wakes`: the count of the caller, when it is a unit that starts a model; the daily
/// digest names it. `None`: this tick knows no model wakes.
pub fn tick(
    ac: &mut AgentCtx,
    checks: Option<&TickChecks>,
    model_wakes: Option<&ModelWakes>,
) -> CbResult<TickOut> {
    if !ac.ctx.cd.is_headless()? {
        return Err(CbError::refused(
            ids::TICK_HEADLESS_ONLY,
            "tick is for a headless config dir (`headless = true`): it merges without a model that reads the Gate. The interactive coordinator uses verify and merge",
        ));
    }
    let mut cache = ac.load_cache();
    let world = load_world(&ac.ctx, std::slice::from_ref(&ac.agent.item_id), &mut cache)?;
    let me = me_of(ac, &world)?;
    if me.role != Role::Coordinator {
        return Err(CbError::refused(
            ids::VERIFY_COORDINATOR_ONLY,
            "tick is a coordinator action",
        ));
    }
    let now = crate::clock::now_epoch();
    let today = crate::clock::format_ts(now);
    let today = crate::ops::digest::day_of(&today);
    let board = ac.ctx.board.project_id.clone();
    let open = if whole_read_due(&cache.tick, today, &board) {
        Err(String::new())
    } else {
        read_open(ac, &world, &mut cache)?
    };
    let read = match open {
        Ok(read) => read,
        Err(notes) => read_whole(ac, notes)?,
    };
    let scan = Scan {
        world: &world,
        me: &me,
        items: &read.items,
        project: ac.ctx.cfg.project_number,
        lim: crate::late::expect(&ac.ctx.cfg),
        now,
        shown: std::cell::RefCell::default(),
        checks,
        coord: crate::ops::unattended::settings(ac),
        judged: std::cell::RefCell::default(),
        model_wakes,
    };
    let buckets = Buckets::of(&scan);
    let judgment = !scan.coord.mode.is_off();
    let scan_failed = discover_missing(ac, &world, &mut cache, &buckets, judgment)?;
    // before the next call, which saves the cache
    let archived = archived_item_lines(ac, &scan, &read, &mut cache)?;
    let whole = read
        .listed
        .as_ref()
        .map(|ids| (today, ids.len(), board.as_str()));
    let mut out = closes_and_notes(ac, &scan, &buckets, &mut cache, whole)?;
    let mut needs = Vec::new();
    if buckets.review.is_empty() {
        out = format!("tick: no ticket in Review\n{out}");
        mark_left_review(ac, &scan, &[])?;
    } else {
        let review = review_tickets(&buckets.review, &cache, &mut out);
        mark_left_review(ac, &scan, &review)?;
        handle_review(ac, &scan, review, &cache, &mut out, &mut needs)?;
    }
    out.push_str(&archived);
    out.push_str(&read.notes);
    let (lines, judgment) = judgment_lines(ac, &scan, &buckets, scan_failed.as_deref(), needs);
    out.push_str(&lines);
    out.push_str(&daily_digest(ac, &scan, &out)?);
    // The output is complete and goes to the caller, which forgets the reported deleted notes
    // after its print (`TickOut::settle`). A failure before keeps them, and the next tick raises
    // them again.
    Ok(TickOut {
        text: out,
        judgment,
        shown: scan.shown.take(),
    })
}

/// The daily digest (spec/agents#headless-coordinator, 8a): at the first tick of a UTC day, when
/// `daily_digest` of AUTHORITY.md is on, one project status update with the facts of this
/// tick. The day is noted before the post, so a failed post is not tried at every tick; its
/// reason is one line of the log. Returns the line for the tick output.
fn daily_digest(ac: &AgentCtx, s: &Scan<'_>, tick_text: &str) -> CbResult<String> {
    use crate::ops::digest;
    let now_text = crate::clock::format_ts(s.now);
    let today = digest::day_of(&now_text);
    let mut cache = ac.load_cache();
    if !digest::due(cache.tick.digest_day.as_deref(), today) {
        return Ok(String::new());
    }
    cache.tick.digest_day = Some(today.to_string());
    ac.save_cache_required(&mut cache)?;
    let Some(authority) = crate::ctx::load_authority_quiet(&ac.ctx).filter(|a| a.daily_digest)
    else {
        return Ok(String::new());
    };
    let waits = owner_overdue(ac, s, &cache, authority.owner_wait_days);
    let mut facts = digest::Facts {
        left: digest::left_of(tick_text, LEFT),
        owner_overdue: waits.overdue,
        owner_unread: waits.unread,
        owner_unread_why: waits.why,
        owner_wait_days: authority.owner_wait_days,
        ..digest::Facts::default()
    };
    for it in s
        .items
        .iter()
        .filter(|it| it.project_number.is_none_or(|n| n == s.project))
    {
        if let Some(st) = it.get(Field::Status) {
            *facts.by_status.entry(st.to_string()).or_default() += 1;
        }
    }
    for e in s.world.reg.agents.values() {
        if !e.approved() || e.rejected || e.departure.is_some_and(|d| d.ended()) {
            continue;
        }
        let (state, _, live) =
            crate::ctx::agent_liveness(s.world, &e.name, s.now, ac.ctx.hb_interval);
        // the log stops it (the ended ones are skipped above); `me`: this tick runs as it
        let logged_stop = e.departure.is_some();
        let me = e.name == s.me.name;
        let Some(heard) = digest::heard(state.as_deref(), &live, logged_stop, me) else {
            continue;
        };
        facts.expected += usize::from(heard.expected());
        match heard {
            digest::Heard::InTime => {}
            digest::Heard::Late => facts.late.push(e.name.clone()),
            digest::Heard::Dead => facts.dead.push(e.name.clone()),
            digest::Heard::NoSign => facts.silent.push(e.name.clone()),
            digest::Heard::LeftOnBoard => facts.left_board.push(e.name.clone()),
        }
    }
    facts.unattended = unattended_part(ac, s);
    let health = digest::health(&facts);
    let text = digest::text(&facts, today);
    Ok(
        match crate::ops::report_status::post(ac, &s.me.name, health, &text) {
            Ok(line) => {
                format!(
                    "digest: posted ({health}); {}",
                    line.lines().next().unwrap_or("")
                ) + "\n"
            }
            Err(e) => format!("digest: not posted today: {e}\n"),
        },
    )
}

/// What the digest knows of the waits for the owner: the overdue tickets as `(label, whole
/// days)`, and the waiting tickets (labels, or item ids) whose messages could not be read, with
/// the first reason.
#[derive(Default)]
struct OwnerWaits {
    overdue: Vec<(String, i64)>,
    unread: Vec<String>,
    why: Option<String>,
}

impl OwnerWaits {
    fn unread(&mut self, label: String, why: impl FnOnce() -> String) {
        self.unread.push(label);
        if self.why.is_none() {
            self.why = Some(why().lines().next().unwrap_or("").trim().to_string());
        }
    }
}

/// The tickets of the digest whose question to the owner is open `days` or more
/// (`crate::ticket::owner_wait`). Only a ticket whose board Status reads as Blocked or Review
/// (the legacy `Needs Human` is Blocked) and whose issue is open can wait for the owner; a
/// closed issue waits for no one, as in `status`. Without such a ticket nothing is read. Else
/// the comments of each such ticket are read (one read per ticket, never the feed of the repo),
/// and one scan of the open tickets runs when the cache does not know one of them. The wait
/// starts at the signed `ts` of the open question. A ticket that cannot be resolved or read is
/// named as unread; the others still count.
fn owner_overdue(
    ac: &AgentCtx,
    s: &Scan<'_>,
    cache: &crate::state::StateCache,
    days: u32,
) -> OwnerWaits {
    use crate::ticket::owner_wait;
    let mut out = OwnerWaits::default();
    let waiting: Vec<&crate::items::ItemSnapshot> = s
        .items
        .iter()
        .filter(|it| {
            it.project_number.is_none_or(|n| n == s.project)
                && !it.issue_closed()
                && matches!(
                    it.get(Field::Status).and_then(Status::parse_board),
                    Some(Status::Blocked | Status::Review)
                )
        })
        .collect();
    if waiting.is_empty() {
        return out;
    }
    // A ticket that the cache does not know yet (a Blocked one that this host never saw): one
    // scan of the open tickets, into a copy, so the digest saves nothing of it.
    let mut known = crate::state::StateCache {
        index: crate::state::TicketIndex {
            tickets: cache.index.tickets.clone(),
            ..crate::state::TicketIndex::default()
        },
        ..crate::state::StateCache::default()
    };
    let mut scan_error = None;
    if waiting.iter().any(|it| issue_of(&known, &it.id).is_none())
        && let Err(e) = discover_tickets(&ac.ctx.reader(), &s.world.trust, &mut known.index)
    {
        scan_error = Some(e.to_string());
    }
    let one_repo = ac.ctx.cfg.repos.len() == 1;
    let mut waits = Vec::new();
    for it in waiting {
        let row =
            issue_of(&known, &it.id).and_then(|key| crate::ticket::TicketRow::from_item(it, &key));
        let Some(r) = row else {
            out.unread(it.id.to_string(), || {
                scan_error
                    .clone()
                    .unwrap_or_else(|| "no ticket is known for the board item".into())
            });
            continue;
        };
        if !ac
            .ctx
            .cfg
            .repos
            .iter()
            .any(|repo| crate::base::same_repo(repo, &r.repo))
        {
            out.unread(owner_wait::label(&r.key(), one_repo), || {
                format!("{} is not a repo of the board config", r.repo)
            });
            continue;
        }
        match crate::services::ticket_loader::read_messages(
            &ac.ctx.reader(),
            &s.world.trust,
            &r.repo,
            r.issue,
        ) {
            Ok((_, msgs)) => {
                if let Some(since) =
                    owner_wait::owner_wait_since(&msgs, r.status_board(), r.agent.as_deref())
                {
                    waits.push((r.key(), since));
                }
            }
            Err(e) => out.unread(owner_wait::label(&r.key(), one_repo), || e.to_string()),
        }
    }
    out.overdue = owner_wait::labelled(&owner_wait::overdue(&waits, s.now, days), one_repo);
    out
}

/// The part of the daily digest about the unattended coordinator: the stamped messages of the
/// UTC day before today, from one read of the comment feed per repo, and the Review tickets of
/// this tick that it verified. `None` when the mode is `off` and the state holds no stamped
/// message of that day: the digest is then the one without the key, and nothing is read. A read
/// that fails is one line of the part.
fn unattended_part(ac: &AgentCtx, s: &Scan<'_>) -> Option<crate::ops::digest::Unattended> {
    use crate::ops::digest;
    let start = crate::unattended::day_start(s.now) - 86_400;
    let start_text = crate::clock::format_ts(start);
    let day = digest::day_of(&start_text);
    let stamped_then =
        crate::unattended::floor_on(ac.load_cache().tick.unattended_messages_floor.as_ref(), day)
            > 0;
    if s.coord.mode.is_off() && !stamped_then {
        return None;
    }
    let report = crate::ops::unattended::load_day_report(ac, s.world, start, start + 86_400)
        .map_err(|e| {
            e.to_string()
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        });
    Some(digest::Unattended {
        mode: s.coord.mode.as_str(),
        day: day.to_string(),
        budget: s.coord.budget,
        report,
        wakes: s
            .model_wakes
            .map(|w| (if w.day == day { w.count } else { 0 }, w.limit)),
        waiting: s.judged.borrow().clone(),
    })
}

/// A Review ticket that waits for a verify while the coordinator is late. The tick
/// posts ONE signed `info` to the owner (`late_owner_duty`) and logs it. It changes no Status and
/// refuses nothing.
fn tell_owner_review(
    ac: &AgentCtx,
    t: &Ticket,
    l: &crate::late::Late,
    lim: &crate::late::Expect,
    coordinator: Option<&crate::late::Late>,
    now: i64,
) -> CbResult<String> {
    let detail = coordinator.map_or(String::new(), |c| {
        format!(
            "coordinator heartbeat: {} (late)\n",
            crate::clock::format_ts(c.since)
        )
    });
    let note = crate::ops::late::Note {
        expect: lim,
        coordinator,
        now,
        detail: &detail,
    };
    let Some(p) = crate::ops::late::late_owner_duty(ac, l, &note, &t.msgs, &t.late)? else {
        return Ok(String::new());
    };
    Ok(format!(
        "{}: late: verify; the interactive coordinator is late; told the owner (note {}, {})\n",
        t.key(),
        p.id,
        p.url
    ))
}

/// The tickets in In Progress, Blocked or Ready whose issue is closed. The close is
/// the one of Review (`owner_merge::close_loaded`). A refusal writes nothing and gives no line,
/// except `close-needs-reason` on a Blocked ticket: one `left` line. Returns the lines and the item ids that moved to Done.
fn owner_closed_lines(
    ac: &AgentCtx,
    s: &Scan<'_>,
    ids: &[crate::base::ItemId],
    cache: &crate::state::StateCache,
) -> CbResult<(String, std::collections::BTreeSet<String>)> {
    let (world, me) = (s.world, s.me);
    let mut keys: Vec<(TicketRef, String)> = ids
        .iter()
        .filter_map(|id| {
            let (k, _) = cache
                .index
                .tickets
                .iter()
                .find(|(_, v)| v.as_str() == id.as_str())?;
            Some((TicketRef::parse(k)?, id.to_string()))
        })
        .collect();
    keys.sort();
    let mut out = String::new();
    let mut done = std::collections::BTreeSet::new();
    for (tref, id) in keys {
        let t = match load_ticket(&ac.ctx.reader(), &world.trust, &tref) {
            Ok(t) => t,
            Err(CbError::Refused(_)) => continue,
            Err(e) => return Err(e),
        };
        out.push_str(&deleted_note_lines(ac, s, &t)?);
        match owner_merge::close_loaded(ac, me, &t, None) {
            Ok(l) => {
                out.push_str(&l);
                done.insert(id);
            }
            // A Blocked ticket whose issue the owner closed without a merge is for the interactive
            // coordinator: `close --why` is its judgment.
            Err(CbError::Refused(r))
                if r.rule == ids::CLOSE_NEEDS_REASON
                    && t.status().is_ok_and(|s| s == Status::Blocked) =>
            {
                out.push_str(&merged_unverified::check_loaded(ac, &t)?);
                out.push_str(&left(
                    &tref.to_string(),
                    &format!("Blocked, issue closed: {r}"),
                ));
            }
            Err(CbError::Refused(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok((out, done))
}

/// A deleted note of this coordinator on a ticket that the tick loaded (`own_notes`): one line
/// per gone note, and one report to the owner per event (the `event=` key). A failed report
/// fails the tick; a reported event goes to `s.shown`, to be forgotten when the tick returns.
fn deleted_note_lines(ac: &AgentCtx, s: &Scan<'_>, t: &Ticket) -> CbResult<String> {
    let world = s.world;
    let gone = crate::ops::own_notes::tick_check(ac, world, t)?;
    if gone.is_empty() {
        return Ok(String::new());
    }
    let mut reported = crate::audit::reported_by_coordinators(
        &crate::ctx::registry_msgs(ac, world),
        &crate::ctx::registry_late_msgs(ac, world),
    );
    let mut out = String::new();
    for e in &gone {
        let told = crate::ops::registry_post::report_security(ac, e, &mut reported)?;
        out.push_str(&e.render());
        if let Some(url) = told {
            out.push_str(&format!("told the owner: {url}\n"));
        }
        s.shown.borrow_mut().push(e.clone());
    }
    Ok(out)
}

/// Is the board Status one of a ticket in work (a legacy `Needs Human` reads as Blocked)?
fn is_in_work(status: Option<&str>) -> bool {
    matches!(
        status.and_then(Status::parse_board),
        Some(Status::InProgress | Status::Blocked | Status::Ready)
    )
}

/// One Review ticket: its line or lines.
fn one(ac: &mut AgentCtx, s: &Scan<'_>, t: &Ticket, key: &str) -> CbResult<String> {
    let checks = s.checks;
    // A stop at the round limit that an earlier run did not finish (the result is in the log, a
    // later write failed): only the writes that are missing, and no result. That is no judgment,
    // so no Gate rule applies. The entry reads the ticket again and never judges: a stop that
    // ended meanwhile gets a line, and the next tick sees the ticket as any other.
    if super::verify::stop_unfinished(t) {
        return match super::verify::finish_stop_only(ac, key) {
            Ok(Some(v)) => Ok(v),
            Ok(None) => Ok(left(
                key,
                "its stop at the round limit ended while this tick ran; nothing was written",
            )),
            Err(CbError::Refused(r)) => Ok(left(key, &format!("the stop was not finished: {r}"))),
            Err(e) => Err(e),
        };
    }
    // The Gate is the signed `gate:` line of the assignment, not the body (spec/agents#headless-coordinator).
    let gate = match crate::ticket::signed_gate(&t.msgs) {
        None => return Ok(left(key, "no signed gate line: the Gate is not CI only")),
        Some(g) => Gate::parse(&g),
    };
    if let Gate::Checks(names) = &gate {
        return one_checks(ac, t, key, names, checks);
    }
    if let Gate::Text(g) = &gate {
        if let Some(lines) = one_judged(ac, s, t, key)? {
            return Ok(lines);
        }
        let shown: String = g.chars().take(80).collect();
        return Ok(left(
            key,
            &format!(
                "the Gate is not CI only (signed Gate: '{shown}'; a CI-only ticket has the Gate `{}`: `crewboard ticket new --gate-ci` writes it)",
                crate::headless::GATE_CI
            ),
        ));
    }
    if crate::ticket::ci_none_declared(&t.msgs, &t.info.body) {
        return Ok(left(
            key,
            "the Gate is not CI only (the ticket declares `CI: none`)",
        ));
    }
    one_ci_only(ac, t, key)
}

/// One Review ticket whose Gate is prose, with the unattended coordinator on
/// (spec/agents#unattended-coordinator). `None`: the tick has nothing to do, and the caller
/// writes the line of a Gate that is not CI only.
///
/// The tick first notes what it sees on the ticket ([`note_results`]), in every mode that is
/// not `off`. Then, for a latest `done` with a passing verify result of the unattended
/// coordinator ([`crate::unattended::pass_message`]):
///
/// - a hold ([`crate::ops::unattended::merge_hold`]) gives one `left` line and no merge call;
/// - with the mode `verify-and-merge` and no hold, the tick calls `merge_ticket`, which reads
///   the ticket and AUTHORITY.md again and decides alone: this function is a filter and gives no
///   right;
/// - with the mode `verify` the tick merges nothing.
///
/// A ticket that stays in Review after such a pass is noted for the daily digest, with the word
/// `held` when a person must look at it.
fn one_judged(ac: &mut AgentCtx, s: &Scan<'_>, t: &Ticket, key: &str) -> CbResult<Option<String>> {
    if s.coord.mode.is_off() {
        return Ok(None);
    }
    // Only the judgment of the unattended coordinator leads to a merge by the tick. After the
    // verify of an attended coordinator, that coordinator merges.
    let pass = t
        .agent()
        .and_then(|a| latest_done(&t.msgs, a))
        .and_then(|(done, ev)| {
            match crate::unattended::pass_message(&t.msgs, done, &ev, t.issue) {
                Some((crate::unattended::PassBy::Unattended, id)) => Some((done.comment_id, id)),
                _ => None,
            }
        });
    note_results(ac, s, t, pass.map(|(_, id)| id))?;
    let Some((done, pass)) = pass else {
        return Ok(None);
    };
    let hold = crate::ops::unattended::merge_hold(ac, t, pass);
    let waits = |held: bool| {
        s.judged.borrow_mut().push(if held {
            format!("{key} held")
        } else {
            key.to_string()
        })
    };
    if !s.coord.mode.merges() {
        waits(hold.as_ref().is_some_and(|h| h.needs_a_person()));
        return Ok(None);
    }
    match hold {
        Some(h) if h.needs_a_person() => {
            waits(true);
            return Ok(Some(left(key, &format!("held: {}", h.clause(key)))));
        }
        Some(h) => {
            waits(false);
            return Ok(Some(left(
                key,
                &format!("not merged yet: {}", h.clause(key)),
            )));
        }
        None => {}
    }
    let mut cache = ac.load_cache();
    if cache.tick.tick_requested.get(key) == Some(&done) {
        waits(false);
        return Ok(Some(left(
            key,
            "a merge attempt asked the dev for a change; waiting for a new done",
        )));
    }
    let mut out = String::new();
    let merged = merge_step(ac, &mut cache, key, done, &mut out)?;
    if !merged {
        waits(false);
    }
    Ok(Some(out))
}

/// Note what this tick sees on a Review ticket with a Gate in prose
/// (`TickState::review_results`), in every mode that is not `off`: a later switch to
/// `verify-and-merge` then knows what happened before. `pass`: the comment id of the stamped
/// pass of the latest `done`, if it has one.
///
/// - The verify results of coordinators. One that a tick saw and that is gone now (deleted or
///   edited) is noted with the time of this tick; it holds the merge until a release.
/// - The pass: at the first sight its id and the `updatedAt` of the board item; at a later tick
///   with the same pass and an unchanged item, the time of that tick. Only then the pass can
///   give a merge. A changed item puts the pass among those that left Review.
///
/// The state is written before the merge of this run, and only when it changes or when the
/// last look is a day old. An entry of a ticket that left Review long ago is forgotten.
fn note_results(ac: &AgentCtx, s: &Scan<'_>, t: &Ticket, pass: Option<u64>) -> CbResult<()> {
    use crate::state::SeenPass;
    let key = crate::ops::unattended::floor_key(&t.tref());
    let now_ids = crate::unattended::result_ids(&t.msgs);
    let mut cache = ac.load_cache();
    let before = cache.tick.review_results.clone();
    let old = cache.tick.review_results.get(&key).cloned();
    let mut e = old.clone().unwrap_or_default();
    for id in e.ids.clone() {
        if !now_ids.contains(&id) {
            e.with_gone(id, s.now);
        }
    }
    e = e.with(&now_ids, e.at);
    if let Some(id) = pass {
        // this function runs once per tick and ticket: a pass that the entry holds already was
        // seen at an earlier run
        let moved = match e.pass.as_mut().filter(|p| p.id == id) {
            Some(p) if p.item_updated != t.item.updated_at => true,
            Some(p) => {
                p.confirmed.get_or_insert(s.now);
                false
            }
            None => {
                e.pass = Some(SeenPass {
                    id,
                    item_updated: t.item.updated_at.clone(),
                    first: s.now,
                    confirmed: None,
                });
                false
            }
        };
        if moved {
            e.with_left(&[id]);
        }
    }
    let fresh = old.as_ref().is_some_and(|o| s.now - o.at < 86_400);
    if old.as_ref() != Some(&e) || !fresh {
        e.at = s.now;
        cache.tick.review_results.insert(key, e);
    }
    if cache.tick.review_results != before {
        ac.save_cache_required(&mut cache)?;
    }
    Ok(())
}

/// The tickets with a noted entry that are not among the Review tickets of this tick (`review`:
/// their keys): every result that the tick noted for such a ticket left Review, and a pass
/// among them never gives a headless merge (spec/agents#the-merge-mode). A failed verify moves
/// a ticket out of Review; when somebody deletes that result and sets the board back to Review,
/// the signed log shows the old pass again, and this note is what is left of the fail.
///
/// It also forgets the entries that are not needed any more ([`droppable`]). The file is changed
/// under its lock, because a plain save takes back what a concurrent copy still holds.
fn mark_left_review(ac: &AgentCtx, s: &Scan<'_>, review: &[TicketRef]) -> CbResult<()> {
    let cache = ac.load_cache();
    if cache.tick.review_results.is_empty() {
        return Ok(());
    }
    let in_review: std::collections::BTreeSet<String> = review
        .iter()
        .map(crate::ops::unattended::floor_key)
        .collect();
    // the board item of each ticket that the index knows, by the key of the entries
    let items: std::collections::BTreeMap<String, &str> = cache
        .index
        .tickets
        .iter()
        .filter_map(|(k, id)| {
            Some((
                crate::ops::unattended::floor_key(&TicketRef::parse(k)?),
                id.as_str(),
            ))
        })
        .collect();
    let gone_for_good = |key: &str| -> bool {
        items.get(key).is_some_and(|id| {
            match s.items.iter().find(|it| it.id == *id) {
                // the ticket left the board
                None => true,
                Some(it) => it.issue_closed(),
            }
        })
    };
    let drop: Vec<String> = cache
        .tick
        .review_results
        .iter()
        .filter(|(key, e)| droppable(e, s.now, gone_for_good(key)))
        .map(|(key, _)| key.clone())
        .collect();
    let leaves = cache.tick.review_results.iter().any(|(key, e)| {
        !in_review.contains(key) && {
            let mut next = e.clone();
            next.with_left(&noted_ids(e));
            next.left != e.left
        }
    });
    if drop.is_empty() && !leaves {
        return Ok(());
    }
    crate::state::StateCache::update_locked(&ac.state_path(), |c| {
        c.tick.review_results.retain(|key, _| !drop.contains(key));
        for (key, e) in c.tick.review_results.iter_mut() {
            if !in_review.contains(key) {
                let ids = noted_ids(e);
                e.with_left(&ids);
            }
        }
        Ok(())
    })
}

/// The result ids of an entry, with its pass.
fn noted_ids(e: &crate::state::SeenResults) -> Vec<u64> {
    let mut ids = e.ids.clone();
    ids.extend(e.pass.as_ref().map(|p| p.id));
    ids
}

/// May the tick forget the entry of a ticket? An entry that holds a pass that left Review or a
/// gone result is kept while the issue is open and the ticket is on the board (`gone_for_good`
/// says that one of them ended): its age never ends it, because the old pass would then be a
/// new one. Any other entry is forgotten when the tick did not see the ticket in Review for
/// `NOTE_KEEP_SECS`. Pure.
fn droppable(e: &crate::state::SeenResults, now: i64, gone_for_good: bool) -> bool {
    if e.holds() {
        gone_for_good
    } else {
        !e.kept(now)
    }
}

/// The merge of a verified ticket by the tick: the lines of `merge_ticket`, or one `left` line
/// with its refusal. A merge that sent the dev a request (a conflict) is noted, so the tick
/// asks once per `done`. Returns whether the PR was merged.
fn merge_step(
    ac: &mut AgentCtx,
    cache: &mut crate::state::StateCache,
    key: &str,
    done_comment: u64,
    out: &mut String,
) -> CbResult<bool> {
    match merge_ticket(ac, key, "squash", &[]) {
        Ok(m) => {
            out.push_str(&m);
            Ok(true)
        }
        Err(CbError::Refused(r)) => {
            if r.message.contains(". Request ") {
                // The merge sent the dev a request (a conflict). Once per `done` is enough.
                cache
                    .tick
                    .tick_requested
                    .insert(key.to_string(), done_comment);
                ac.save_cache_required(cache)?;
            }
            out.push_str(&left(key, &format!("merge refused: {r}")));
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The line for a ticket whose checks did not run because the checks list of AUTHORITY.md waits
/// for the operator. Nobody reads two lists here: one line, and the tick goes on with its other
/// tickets. `doctor --setup` names the fault, and the guide has the steps.
fn checks_wait(key: &str) -> String {
    left(
        key,
        &format!(
            "no check ran [rule={}]: a changed checks list of AUTHORITY.md waits for the operator of this host (docs/guides/agents.md#a-check-is-refused-with-checks-changed)",
            ids::CHECKS_CHANGED
        ),
    )
}

/// One Review ticket whose Gate is a list of checks (`checks: a, b`): the tool runs them on a
/// clean checkout of the head of the `done` and writes the verify. A check that fails is a fact,
/// not a judgment: the tick records a failed verify with the check, its exit code and the log,
/// and the ticket goes back to its agent. The tick never merges such a ticket.
fn one_checks(
    ac: &mut AgentCtx,
    t: &Ticket,
    key: &str,
    names: &[String],
    checks: Option<&TickChecks>,
) -> CbResult<String> {
    let Some(assignee) = t.agent() else {
        return Ok(left(key, "no assignee"));
    };
    let Some((done, ev)) = latest_done(&t.msgs, assignee) else {
        return Ok(left(key, "no signed done message with evidence"));
    };
    if crate::ticket::kv(&done.body, "protected-paths").is_some() {
        return Ok(left(key, "protected path: the owner merges this PR"));
    }
    if !crate::protocol::acts::is_local_gate(&ev) {
        return Ok(left(
            key,
            "the Gate names checks, but the evidence is CI evidence: the checks of the tool run for a local-run done only (`ci_mode: local`)",
        ));
    }
    match verify_result(&t.msgs, done, t.issue) {
        Some(true) => {
            return Ok(left(
                key,
                "its checks passed (verified); a ticket with a `checks:` Gate is merged by a person",
            ));
        }
        Some(false) => return Ok(left(key, "the verify of the latest done failed")),
        None => {}
    }
    let Some(c) = checks else {
        return Ok(left(
            key,
            "the Gate names checks, and this tick has no checkout to run them in (`tick --work-dir <git checkout>`)",
        ));
    };
    // The checks list of AUTHORITY.md must be the one that the operator of this host confirmed
    // (spec/agents#confirmed-checks-list). The gate comes before the memo: a list that waits, or
    // a record that cannot be read, leaves no memo and counts no run.
    let auth = crate::ctx::load_authority(&ac.ctx)?;
    match crate::ops::checks_gate::gate(&ac.ctx.cd, &ac.ctx.cfg.initiative, &auth) {
        Ok(()) => {}
        Err(CbError::Refused(r)) if r.rule == ids::CHECKS_CHANGED => {
            return Ok(checks_wait(key));
        }
        Err(e) => return Err(e),
    }
    // Once per `done`, and a few times per ticket: a `done` costs the dev one line, and a run
    // costs this host minutes. The memo is written before the run, so a failure after it (the
    // post, the network) does not start the checks again.
    let mut cache = ac.load_cache();
    if cache.tick.checks_started.get(key) == Some(&done.comment_id) {
        return Ok(left(
            key,
            "the checks ran for this done and no verify was written; the interactive coordinator verifies it",
        ));
    }
    let runs = cache.tick.checks_runs.get(key).copied().unwrap_or(0);
    if runs >= MAX_CHECK_RUNS {
        return Ok(left(
            key,
            &format!(
                "the checks ran {runs} times for this ticket; the interactive coordinator decides"
            ),
        ));
    }
    cache
        .tick
        .checks_started
        .insert(key.to_string(), done.comment_id);
    cache.tick.checks_runs.insert(key.to_string(), runs + 1);
    ac.save_cache_required(&mut cache)?;
    let run = super::RunArgs {
        names,
        repo_dir: &c.repo_dir,
        log_root: &c.log_root,
        unattended: true,
        // a typed Gate has no form for a red run
        must_fail_at: None,
    };
    let note = "tick: the Gate names checks only; the tool ran them on a clean checkout";
    match verify_by_tick(ac, key, note, Some(&run)) {
        Ok(v) => Ok(v),
        // a refusal before the run (the setup, the host, an unprotected file) takes the memo
        // back: nothing ran, so the next tick may try again
        Err(CbError::Refused(r)) => {
            if r.rule == ids::CHECK_NOT_RUN
                || r.rule == ids::CHECK_UNKNOWN
                || r.rule == ids::CHECKS_CHANGED
            {
                let mut cache = ac.load_cache();
                cache.tick.checks_started.remove(key);
                cache.tick.checks_runs.insert(key.to_string(), runs);
                ac.save_cache_required(&mut cache)?;
            }
            if r.rule == ids::CHECKS_CHANGED {
                return Ok(checks_wait(key));
            }
            Ok(left(key, &format!("verify refused: {r}")))
        }
        Err(e) => Err(e),
    }
}

/// One Review ticket whose Gate is CI only: the checks of the evidence, then verify and merge.
fn one_ci_only(ac: &mut AgentCtx, t: &Ticket, key: &str) -> CbResult<String> {
    let Some(assignee) = t.agent() else {
        return Ok(left(key, "no assignee"));
    };
    let Some((done, ev)) = latest_done(&t.msgs, assignee) else {
        return Ok(left(key, "no signed done message with evidence"));
    };
    // Rule `protected-path-owner-merge`: the `done` of a PR that changes a protected path has a
    // `protected-paths:` line. The owner merges such a PR; no read is needed. `verify` and
    // `merge` still check the live file list.
    if crate::ticket::kv(&done.body, "protected-paths").is_some() {
        return Ok(left(key, "protected path: the owner merges this PR"));
    }
    // A local gate (`ci_mode: local`) is a judgment of the interactive coordinator.
    if crate::protocol::acts::is_local_gate(&ev) {
        return Ok(left(
            key,
            "the evidence is a local gate ('ci: local-gate'): a local gate is a judgment, so the Gate is not CI only",
        ));
    }
    // spec/agents#headless-coordinator: evidence without a CI run is not CI only.
    if crate::domain::ci::triggers::evidence_has_no_run(&ev.ci) {
        return Ok(left(
            key,
            &format!(
                "the evidence is 'ci: {}': no CI run proves the change, so the Gate is not CI only",
                ev.ci
            ),
        ));
    }
    // A run named by hand (`done --run`) is not CI only either.
    if ev
        .ci_runs
        .as_deref()
        .is_some_and(crate::domain::ci::evaluate::names_runs)
    {
        return Ok(left(
            key,
            "the evidence names a CI run by hand (`named` in its ci-runs line), so the Gate is not CI only",
        ));
    }
    let mut cache = ac.load_cache();
    if cache.tick.tick_requested.get(key) == Some(&done.comment_id) {
        return Ok(left(
            key,
            "a merge attempt asked the dev for a change; waiting for a new done",
        ));
    }
    let mut out = String::new();
    match verify_result(&t.msgs, done, t.issue) {
        Some(true) => {}
        Some(false) => return Ok(left(key, "the verify of the latest done failed")),
        None => {
            let v = match verify_by_tick(ac, key, crate::headless::TICK_CI_NOTE, None) {
                Ok(v) => v,
                Err(CbError::Refused(r)) => return Ok(left(key, &format!("verify refused: {r}"))),
                Err(e) => return Err(e),
            };
            out.push_str(&v);
            if !v.starts_with("verify PASS") {
                return Ok(out);
            }
        }
    }
    merge_step(ac, &mut cache, key, done.comment_id, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::is_in_work;

    #[test]
    fn an_entry_that_holds_something_is_forgotten_only_with_its_ticket() {
        use super::droppable;
        use crate::state::{NOTE_KEEP_SECS, SeenResults};
        let now = 10 * NOTE_KEEP_SECS;
        let old = |e: SeenResults| SeenResults { at: 5, ..e };
        let plain = old(SeenResults::default());
        let left = old(SeenResults {
            left: vec![3],
            ..SeenResults::default()
        });
        let gone = old(SeenResults {
            gone: vec![(3, 7)],
            ..SeenResults::default()
        });
        // an entry that holds nothing goes by its age, whatever the ticket is
        assert!(droppable(&plain, now, false));
        let fresh = SeenResults {
            at: now - 5,
            ..plain.clone()
        };
        assert!(!droppable(&fresh, now, true));
        // one that holds a pass that left Review, or a gone result, never goes by its age
        for e in [&left, &gone] {
            assert!(!droppable(e, now, false));
            // the issue is closed, or the ticket left the board
            assert!(droppable(e, now, true));
        }
    }

    #[test]
    fn the_whole_listing_is_read_on_a_small_board_and_once_in_a_day_on_a_larger_one() {
        use super::whole_read_due;
        use crate::state::TickState;
        let day = "2026-12-15";
        let large = TickState {
            full_read_day: Some(day.into()),
            full_read_items: 101,
            full_read_board: Some("PVT_a".into()),
            digest_day: Some(day.into()),
            ..TickState::default()
        };
        // the one case without the listing
        assert!(!whole_read_due(&large, day, "PVT_a"));
        // an empty state
        assert!(whole_read_due(&TickState::default(), day, "PVT_a"));
        // another day
        assert!(whole_read_due(&large, "2026-12-16", "PVT_a"));
        // the digest of the day is due
        let digest_due = TickState {
            digest_day: Some("2026-12-14".into()),
            ..large.clone()
        };
        assert!(whole_read_due(&digest_due, day, "PVT_a"));
        let no_digest = TickState {
            digest_day: None,
            ..large.clone()
        };
        assert!(whole_read_due(&no_digest, day, "PVT_a"));
        // a board of one listing page
        for items in [0, 1, 100] {
            let small = TickState {
                full_read_items: items,
                ..large.clone()
            };
            assert!(whole_read_due(&small, day, "PVT_a"), "{items}");
        }
        // the state of another board, or of a version that did not note the board
        assert!(whole_read_due(&large, day, "PVT_b"));
        let no_board = TickState {
            full_read_board: None,
            ..large.clone()
        };
        assert!(whole_read_due(&no_board, day, "PVT_a"));
    }

    #[test]
    fn a_ticket_has_ended_with_an_ended_status_a_closed_issue_and_a_judged_done() {
        use super::has_ended;
        use crate::state::StateCache;
        let item = |status: &str, issue: Option<&str>| crate::items::ItemSnapshot {
            id: crate::base::ItemId::from("PVTI_x"),
            updated_at: "2026-12-15T10:00:00Z".into(),
            item_type: "ISSUE".into(),
            project_number: Some(15),
            issue_state: issue.map(str::to_string),
            archived: false,
            fields: [("Status".to_string(), status.to_string())].into(),
        };
        let key = "o/r#7";
        let mut cache = StateCache::default();
        // Dropped needs only the closed issue
        assert!(has_ended(&item("Dropped", Some("CLOSED")), key, &cache));
        assert!(!has_ended(&item("Dropped", Some("OPEN")), key, &cache));
        assert!(!has_ended(&item("Dropped", None), key, &cache));
        // a Status that is not ended never ends the ticket
        for status in ["Review", "In Progress", "Blocked", "Ready", "Backlog", "?"] {
            assert!(
                !has_ended(&item(status, Some("CLOSED")), key, &cache),
                "{status}"
            );
        }
        // Done: only after the owner-route check judged this change of the item
        let done = item("Done", Some("CLOSED"));
        assert!(!has_ended(&done, key, &cache));
        let stamp = crate::clock::parse_ts(&done.updated_at)
            .unwrap()
            .to_string();
        cache
            .owner
            .owner_route_judged
            .insert("PVTI_x".into(), "5".into());
        assert!(
            !has_ended(&done, key, &cache),
            "the stamp of an older change"
        );
        cache
            .owner
            .owner_route_judged
            .insert("PVTI_x".into(), stamp.clone());
        assert!(has_ended(&done, key, &cache));
        // the stamp of a finding that the tick logged counts too
        cache
            .owner
            .owner_route_judged
            .insert("PVTI_x".into(), format!("tick:{stamp}"));
        assert!(has_ended(&done, key, &cache));
        assert!(!has_ended(&item("Done", Some("OPEN")), key, &cache));
    }

    #[test]
    fn a_ticket_in_work_is_in_progress_blocked_ready_or_the_legacy_option() {
        for s in ["In Progress", "Blocked", "Ready", "Needs Human"] {
            assert!(is_in_work(Some(s)), "{s}");
        }
        for s in ["Review", "Done", "Backlog", "?"] {
            assert!(!is_in_work(Some(s)), "{s}");
        }
        assert!(!is_in_work(None));
    }
}
