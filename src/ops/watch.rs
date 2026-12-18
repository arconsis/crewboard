//! `watch` and `poll` (spec/events#watch-semantics, spec/events#polling-and-rate-limits).
//!
//! One cycle: read the registry and every known agent item by id, read the comment feed
//! of every linked repo (ETag), classify every fresh comment, print, and only then move
//! the cursor. A cycle never decides "nothing changed" from the item listing.

use super::{AgentCtx, World, duties, load_world};
use crate::base::BackendError;
use crate::base::TicketRef;
use crate::base::ids;
use crate::base::ignore::best_effort_output;
use crate::board::FieldValue;
use crate::clock::{format_ts, now_epoch, now_ts, parse_ts};
use crate::cursor::Cursor;
use crate::error::{CbError, CbResult};
use crate::events::{
    Classified, Event, EventClass, FilterEnv, Reason, SecurityEvent, classify, copy_map_from,
    event_label, is_selftest_forgery, selftest_pings_from, sort_events,
};
use crate::exit::Exit;
use crate::feed;
use crate::late::liveness::{heartbeat_due, heartbeat_state};
use crate::protocol::replay::COPY_LOOKBACK_SECS;
use crate::registry::CREW_PREFIX;
use crate::rules::fields::Field;
use crate::services::ticket_index::{discover_tickets, read_ticket_rows};
use crate::state::{StateCache, TicketSnap};
use crate::ticket::{find_item_id, ticket_events, verified_messages};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::time::Duration;

/// A used selftest nonce is kept this long (a forgery counts only 10 minutes after its ping).
const SELFTEST_NONCE_KEEP_SECS: i64 = 3600;

/// What one pass over the feeds found.
#[derive(Debug, Default)]
pub struct Collected {
    pub events: Vec<Event>,
    pub security: Vec<SecurityEvent>,
    /// Forged comments of a selftest (spec/messages#selftest). Counted and shown, never an alarm,
    /// never reported to the owner, and they do not make a cycle "non-empty".
    pub selftest_forgeries: Vec<SecurityEvent>,
    pub foreign: usize,
    /// Every comment version that was looked at: `(id, updated epoch)`.
    pub handled: Vec<(u64, i64)>,
    /// Approved agents that are not trusted (item key differs, item unreadable, ...).
    pub trust_problems: Vec<String>,
    /// The agents that left as the log says ([`World::left_as_logged`]). The text output has no
    /// WARNING for their trust problem; `trust_problems` and the JSON output keep it.
    pub left: Vec<String>,
    /// The ticket snapshot to store once the events are printed (spec/events#watch-semantics).
    pub next_snaps: BTreeMap<String, TicketSnap>,
    /// The tickets that this cycle read, by id (the duties need them).
    pub rows: Vec<crate::ticket::TicketRow>,
    /// The `notes-not-checked` events of the duties, reported to the owner: settled once they
    /// are printed (`own_notes::settle_not_checked`).
    pub not_checked: Vec<super::own_notes::NotChecked>,
}

impl Collected {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.security.is_empty()
    }

    /// The trust problems that the text output names: all but those of an agent that left as
    /// the log says. A normal leave is no problem (the rule of the text of `status`); a left
    /// agent whose State was set back is not in `left`, so its problem stays.
    fn trust_warnings(&self) -> impl Iterator<Item = &String> {
        self.trust_problems
            .iter()
            .filter(|p| !crate::ctx::of_left_agent(&self.left, p))
    }
}

fn all_comments(feeds: &[feed::Feed]) -> Vec<crate::comments::Comment> {
    feeds
        .iter()
        .flat_map(|f| f.comments.iter().cloned())
        .collect()
}

/// Read the comment feed of every linked repo since the cursor (one REST read per repo, or a
/// 304). Keeps only the ETag of the current cursor in `cache`. The read starts
/// [`COPY_LOOKBACK_SECS`] before the cursor, so a fresh copy finds its original in the feed;
/// the callers still skip what the cursor has seen (`Cursor::is_fresh`).
fn read_feeds(ac: &AgentCtx, cursor: &Cursor, cache: &mut StateCache) -> CbResult<Vec<feed::Feed>> {
    let mut feeds = Vec::new();
    let since = cursor.since() - COPY_LOOKBACK_SECS;
    for repo in &ac.ctx.cfg.repos {
        let key = format!("feed:{repo}:{since}");
        let etag = cache.poll.etags.get(&key).cloned();
        let feed = feed::feed_since(
            ac.ctx.client(),
            repo,
            since,
            etag.as_deref(),
            &ac.ctx.cfg.maintainers().named_set(),
        )?;
        if let Some(e) = &feed.etag {
            // Old keys of earlier cursors are dead weight; keep only the current one.
            cache
                .poll
                .etags
                .retain(|k, _| !k.starts_with(&format!("feed:{repo}:")));
            cache.poll.etags.insert(key, e.clone());
        }
        feeds.push(feed);
    }
    Ok(feeds)
}

/// The events that `done` treats as unread (spec/events#event-checkpoints-and-done): verified
/// messages and owner comments for this agent that are newer than its event cursor. It is the feed
/// read of `poll --quiet` without the ticket reads, the duties and the heartbeat, and it writes and
/// saves nothing: not the cursor, not the ETags. `extra` is the ticket that `done` names; it counts
/// as the agent's own although the cache may not know it yet. `Ok(None)`: the agent has no readable
/// cursor, so it never watched and there is nothing to compare with.
pub fn unread_for_done(
    ac: &AgentCtx,
    world: &World,
    extra: (&str, u64),
) -> CbResult<Option<Vec<Event>>> {
    let me = ac.name.to_string();
    let cache = ac.load_cache();
    let board_cursor = world
        .items
        .get(&ac.agent.item_id)
        .and_then(|i| i.get(Field::Cursor));
    let stored = if ac.ctx.cd.is_headless()? {
        cache.poll.local_cursor.as_deref().or(board_cursor)
    } else {
        board_cursor
    };
    let Some(cursor) = stored.and_then(|t| Cursor::decode(t).ok()) else {
        return Ok(None);
    };
    let my_role = world.trust.get(&me).map(|t| t.role);
    let mut my_tickets: HashSet<TicketRef> = cache
        .index
        .tickets
        .iter()
        .filter(|(_, item)| {
            cache
                .index
                .ticket_snaps
                .get(*item)
                .is_some_and(|s| s.agent.as_deref() == Some(me.as_str()))
        })
        .filter_map(|(k, _)| TicketRef::parse(k))
        .collect();
    my_tickets.insert(TicketRef::new(extra.0, extra.1));
    let mut scratch = cache.clone();
    let feeds = read_feeds(ac, &cursor, &mut scratch)?;
    let (copies, _) = copy_map_from(
        &all_comments(&feeds),
        &ac.ctx.cfg,
        &world.trust,
        crate::protocol::replay::Seen::with_firsts(cache.signatures.firsts()),
    );
    let env = FilterEnv {
        cfg: &ac.ctx.cfg,
        me: &ac.name,
        my_role,
        trust: &world.trust,
        my_tickets: &my_tickets,
        copies: &copies,
    };
    let reg = &ac.ctx.cfg;
    let me_coordinator = my_role == Some(crate::rules::Role::Coordinator);
    // `take` prints the messages before its own ack and marks them read
    // (spec/events#unread-messages-on-a-ticket): on the ticket of the `done`, everything up to the
    // agent's own ack is read. Its ack is in the feed when it is newer than the cursor.
    let on_ticket: Vec<_> = feeds
        .iter()
        .flat_map(|f| f.comments.iter())
        .filter(|c| c.issue == extra.1 && crate::base::same_repo(&c.repo, extra.0))
        .cloned()
        .collect();
    let seen_upto = crate::unread::own_ack_watermark(
        &verified_messages(&on_ticket, &ac.ctx.cfg, &world.trust),
        &me,
    );
    let mut out = Vec::new();
    for c in feeds.iter().flat_map(|f| f.comments.iter()) {
        if c.issue == extra.1 && crate::base::same_repo(&c.repo, extra.0) && c.id <= seen_upto {
            continue;
        }
        if !cursor.is_fresh(c.id, c.updated_epoch) {
            continue;
        }
        let Classified::Deliver(e) = classify(c, &env) else {
            continue;
        };
        let from_coordinator = world
            .trust
            .get(&e.from)
            .is_some_and(|t| t.role == crate::rules::Role::Coordinator);
        if matches!(e.class, EventClass::Message | EventClass::Owner)
            && !is_liveness_traffic(&e, reg, me_coordinator, from_coordinator)
        {
            out.push(*e);
        }
    }
    sort_events(&mut out);
    Ok(Some(out))
}

/// Read the feeds and classify. Writes nothing to GitHub.
///
/// Order: read every feed; learn new ticket item ids from fresh signed info comments
/// (spec/board#item-ids-are-the-source-of-truth); read all known tickets by id; classify; compare
/// the tickets with the last snapshot.
///
/// `actors`: read the issue timeline for a status change that no crewboard message explains
/// (spec/events#status-changes-by-github-automation). Only a cycle that prints its events and
/// stores the snapshot passes `true`: a peek computes the same events again at each call.
pub fn collect(
    ac: &AgentCtx,
    world: &World,
    cursor: &Cursor,
    cache: &mut StateCache,
    actors: bool,
) -> CbResult<Collected> {
    let me = ac.name.to_string();
    let my_role = world.trust.get(&me).map(|t| t.role);
    let mut out = Collected {
        trust_problems: world.trust.problems.clone(),
        left: world
            .left_as_logged()
            .into_iter()
            .map(str::to_string)
            .collect(),
        ..Collected::default()
    };
    let feeds = read_feeds(ac, cursor, cache)?;
    // A ticket announced since the last cycle: learn its item id from the signed comment.
    for f in &feeds {
        for c in &f.comments {
            if cursor.is_fresh(c.id, c.updated_epoch)
                && c.body.starts_with(CREW_PREFIX)
                && c.body.contains("item=PVTI_")
                && let Some(id) = find_item_id(&verified_messages(
                    std::slice::from_ref(c),
                    &ac.ctx.cfg,
                    &world.trust,
                ))
            {
                cache
                    .index
                    .tickets
                    .insert(format!("{}#{}", c.repo, c.issue), id.to_string());
            }
        }
    }
    let rows = read_ticket_rows(&ac.ctx.reader(), &mut cache.index.tickets)?;
    let my_tickets: HashSet<TicketRef> = rows
        .iter()
        .filter(|r| r.is_agent(me.as_str()))
        .map(crate::ticket::TicketRow::tref)
        .collect();
    // The whole feed window (fresh or not): the genuine selftest pings to judge forgeries, and
    // the earlier comments to find copies. The copy set starts from the memory of this host, so
    // a copy whose original was deleted or is outside the window is a copy too; the first uses
    // of this read go into the memory.
    let now = now_epoch();
    let all = all_comments(&feeds);
    let memory = crate::protocol::replay::Seen::with_firsts(cache.signatures.firsts());
    let status_memory = memory.clone();
    let (copies, firsts) = copy_map_from(&all, &ac.ctx.cfg, &world.trust, memory.clone());
    cache.signatures.record(
        firsts.firsts(),
        |id| all.iter().find(|c| c.id == id).map(|c| c.created_epoch),
        now,
    );
    let env = FilterEnv {
        cfg: &ac.ctx.cfg,
        me: &ac.name,
        my_role,
        trust: &world.trust,
        my_tickets: &my_tickets,
        copies: &copies,
    };
    let pings = selftest_pings_from(&all, &ac.ctx.cfg, &world.trust, memory);
    cache
        .selftest
        .selftest_used
        .retain(|_, (_, at)| *at > now - SELFTEST_NONCE_KEEP_SECS);
    for feed in &feeds {
        for c in &feed.comments {
            if !cursor.is_fresh(c.id, c.updated_epoch) {
                continue;
            }
            out.handled.push((c.id, c.updated_epoch));
            match classify(c, &env) {
                Classified::Deliver(e) => out.events.push(*e),
                Classified::Security(mut s) => {
                    if is_selftest_forgery(c, &s, &pings, &mut cache.selftest.selftest_used) {
                        s.reason = Reason::SelftestForgery;
                        out.selftest_forgeries.push(*s);
                    } else {
                        out.security.push(*s);
                    }
                }
                Classified::Foreign => out.foreign += 1,
                Classified::Skip(_) => {}
            }
        }
    }
    let (mut tev, next) = ticket_events(
        &me,
        my_role == Some(crate::rules::Role::Coordinator),
        &rows,
        &cache.index.ticket_snaps,
        &now_ts(),
    );
    if actors {
        mark_automation(ac, world, &feeds, cursor, &mut tev, &status_memory);
    }
    out.events.extend(tev);
    out.next_snaps = next;
    // Pings of the coordinator and the pongs that answer them are liveness traffic: the duties
    // answer and count them, the model is not woken for them.
    let reg = &ac.ctx.cfg;
    let me_coordinator = my_role == Some(crate::rules::Role::Coordinator);
    out.events.retain(|e| {
        let from_coordinator = world
            .trust
            .get(&e.from)
            .is_some_and(|t| t.role == crate::rules::Role::Coordinator);
        !is_liveness_traffic(e, reg, me_coordinator, from_coordinator)
    });
    out.rows = rows;
    sort_events(&mut out.events);
    Ok(out)
}

/// Does a fresh comment carry a message that counts? `issue_comments`: every comment of one
/// issue in the feed window, fresh (`is_fresh`) or not. The earlier comments feed only the copy
/// rule (the window of `copy_map`, with the readers' rules of [`verified_messages`]): a fresh
/// byte-equal copy of an older message is a copy, and it explains nothing.
fn explained_by_fresh_message(
    issue_comments: &[crate::comments::Comment],
    cfg: &crate::config::BoardConfig,
    trust: &crate::registry::Trust,
    memory: &crate::protocol::replay::Seen,
    is_fresh: impl Fn(&crate::comments::Comment) -> bool,
) -> bool {
    let fresh: HashSet<u64> = issue_comments
        .iter()
        .filter(|c| is_fresh(c))
        .map(|c| c.id)
        .collect();
    crate::ticket::verified_messages_from(issue_comments, cfg, trust, memory.clone())
        .iter()
        .any(|m| fresh.contains(&m.comment_id))
}

/// Mark a `status-changed` event that GitHub automation made
/// (spec/events#status-changes-by-github-automation). A fresh signed crewboard message on the
/// same ticket explains the change: no call. Else one timeline read of that one issue. A read
/// error leaves the event as it is; the cycle does not fail.
fn mark_automation(
    ac: &AgentCtx,
    world: &World,
    feeds: &[feed::Feed],
    cursor: &Cursor,
    events: &mut [Event],
    memory: &crate::protocol::replay::Seen,
) {
    use crate::builtin_workflows::{AUTOMATION_MARK, automation_changed_status};
    for e in events.iter_mut().filter(|e| e.kind == "status-changed") {
        let window: Vec<_> = feeds
            .iter()
            .flat_map(|f| f.comments.iter())
            .filter(|c| c.issue == e.issue && crate::base::same_repo(&c.repo, &e.repo))
            .cloned()
            .collect();
        if explained_by_fresh_message(&window, &ac.ctx.cfg, &world.trust, memory, |c| {
            cursor.is_fresh(c.id, c.updated_epoch)
        }) {
            continue;
        }
        match automation_changed_status(ac.ctx.client(), &e.repo, e.issue) {
            Ok(Some(true)) => e.body = format!("{} {AUTOMATION_MARK}", e.body),
            Ok(_) => {}
            Err(err) => eprintln!(
                "crewboard: cannot read the timeline of {}#{} ({err}); the status change is not marked",
                e.repo, e.issue
            ),
        }
    }
}

/// Pings of the coordinator and the pongs that answer them are liveness traffic (heartbeats
/// must not burn model tokens). The duties answer and count them;
/// no event reaches the model.
pub fn is_liveness_traffic(
    e: &Event,
    cfg: &crate::config::BoardConfig,
    me_coordinator: bool,
    from_coordinator: bool,
) -> bool {
    let in_registry = e.class == EventClass::Message && cfg.is_registry(&e.repo, e.issue);
    in_registry && ((e.kind == "ping" && from_coordinator) || (e.kind == "pong" && me_coordinator))
}

/// Human-readable output of one cycle.
pub fn render_human(c: &Collected, me: &str, cursor_after: &str) -> String {
    let mut s = format!(
        "crewboard: {} event(s), {} security event(s) for {me}; {} foreign comment(s) dropped; cursor {cursor_after}\n",
        c.events.len(),
        c.security.len(),
        c.foreign
    );
    for (i, e) in c.events.iter().enumerate() {
        s.push_str(&format!(
            "\n== [{}] {} ==\nfrom: {}{}  to: {}  kind: {}  re: {}\nwhere: {}#{}{}\nts: {}\nurl: {}\n\n{}\n",
            i + 1,
            event_label(e),
            e.from,
            if e.verified { " (verified)" } else { "" },
            e.to,
            e.kind,
            e.re,
            e.repo,
            e.issue,
            if matches!(e.class, EventClass::Ticket | EventClass::Liveness) {
                " (board)".to_string()
            } else {
                format!(" comment {}", e.comment_id)
            },
            e.ts,
            e.url,
            e.body.trim_end()
        ));
    }
    for p in c.trust_warnings() {
        s.push_str(&format!("\nWARNING: trust problem: {p}\n"));
    }
    if !c.selftest_forgeries.is_empty() {
        s.push_str(&format!(
            "\nselftest-forgery: {} forged comment(s) of a selftest ignored (not an alarm, not reported)\n",
            c.selftest_forgeries.len()
        ));
    }
    for x in &c.security {
        s.push('\n');
        s.push_str(&x.render());
    }
    s
}

pub fn render_json(c: &Collected, cursor_after: &str, polls: u64, last_ok: &str) -> String {
    json!({
        "status": if c.is_empty() { "no-events" } else { "events" },
        "events": c.events,
        "security": c.security,
        "selftest_forgeries": c.selftest_forgeries.len(),
        "foreign_dropped": c.foreign,
        "trust_problems": c.trust_problems,
        "cursor": cursor_after,
        "polls": polls,
        "last_ok": last_ok,
    })
    .to_string()
}

/// The line that every "no events" and every error prints (spec/cli#exit-codes).
pub fn status_line(cursor: &str, polls: u64, last_ok: Option<&str>) -> String {
    format!(
        "cursor={cursor} polls={polls} last_ok={}",
        last_ok.unwrap_or("never")
    )
}

#[derive(Debug, Clone, Copy)]
pub struct PollOpts {
    pub json: bool,
    /// Peek: report, but do not print events and do not move the cursor.
    pub quiet: bool,
    pub reset_cursor: bool,
    /// Write no heartbeat in this cycle. The wake wrapper asks for it while its wake command
    /// fails: an agent that polls but cannot work must not look alive
    /// (spec/board#heartbeat-interval).
    pub hold_heartbeat: bool,
}

/// Result of one cycle.
#[derive(Debug)]
pub struct CycleOut {
    pub exit: Exit,
    /// For `NoEvents`: the line to print (cursor, polls, last ok time). The caller prints
    /// it, so that a watch loop prints one line at the end and not one per cycle.
    pub no_events_line: Option<String>,
}

/// The state of the agent: a departed agent stops (exit 2, not "no events"), and a running one
/// writes its heartbeat once per interval (spec/board#fields), also when paused or draining: a
/// paused agent is alive. The registry log decides who departed: its marker or a reject ends
/// the agent; State `left` stops the loop only when the log stops the agent too (the owner's
/// `/crew stop` of a forced stop). A State `left` alone (a hand edit) does not stop it.
fn check_state_and_heartbeat(
    ac: &AgentCtx,
    world: &World,
    me: &str,
    my_item: &crate::items::ItemSnapshot,
    now: i64,
    hold_heartbeat: bool,
) -> CbResult<()> {
    let state = my_item.get(Field::State);
    let departure = world.reg.agents.get(me).and_then(|e| e.departure);
    match departure {
        Some(d) if d.ended() => {
            return Err(CbError::refused(
                ids::AGENT_LEFT,
                format!(
                    "the registry log ended {me}: it {}; stop this loop",
                    d.reason()
                ),
            ));
        }
        Some(d) if state == Some("left") => {
            return Err(CbError::refused(
                ids::AGENT_LEFT,
                format!(
                    "{me} has left (State left; the log: it {}); stop this loop",
                    d.reason()
                ),
            ));
        }
        None if state == Some("left") => eprintln!(
            "crewboard: {me} is left on the board, but the registry log has no stop of it; the log decides, so this loop goes on"
        ),
        _ => {}
    }
    if !hold_heartbeat
        && state.is_some_and(heartbeat_state)
        && heartbeat_due(
            my_item.get(Field::Heartbeat).and_then(parse_ts),
            now,
            ac.ctx.hb_interval,
        )
    {
        ac.write_own(Field::Heartbeat, FieldValue::Text(&format_ts(now)))?;
        super::version_fact::refresh(ac, my_item);
    }
    if !hold_heartbeat
        && my_item
            .get(Field::Doing)
            .is_some_and(|d| d.starts_with(WAKE_FAILING))
    {
        restore_doing(ac, world)?;
    }
    Ok(())
}

/// The start of the `Doing` value that the wake wrapper writes while its wake command fails
/// (spec/board#fields).
const WAKE_FAILING: &str = "wake failing:";

/// The wake command works again: `Doing` gets the value that `take` and `done` write, the key of
/// the agent's ticket In Progress, or `idle` when it has none.
fn restore_doing(ac: &AgentCtx, world: &World) -> CbResult<()> {
    let me = ac.name.as_str();
    let rows = super::lifecycle::my_rows(ac, world)?;
    let doing = rows
        .iter()
        .find(|r| r.is_agent(me) && r.in_status(crate::rules::status::Status::InProgress))
        .map_or_else(|| "idle".to_string(), |r| r.key());
    ac.write_own(Field::Doing, FieldValue::Text(&doing))
}

/// Where this cycle starts reading.
struct CursorRead {
    cursor: Cursor,
    /// A headless config dir (spec/agents#headless-coordinator) shares the agent item with the
    /// interactive session. It reads and moves its own cursor in the state cache and never
    /// writes the board field.
    headless: bool,
    /// The cursor of the state cache (headless only).
    local: Option<String>,
    /// No cursor was stored at all.
    unset: bool,
}

/// The cursor of this cycle. The first cycle of a headless dir starts from the board value (read,
/// not written), so no old history floods in.
fn read_cursor(
    ac: &AgentCtx,
    cache: &StateCache,
    my_item: &crate::items::ItemSnapshot,
    opts: PollOpts,
    now: i64,
) -> CbResult<CursorRead> {
    let headless = ac.ctx.cd.is_headless()?;
    let board_cursor = my_item.get(Field::Cursor);
    let local = if headless {
        cache.poll.local_cursor.clone()
    } else {
        None
    };
    let stored = if headless {
        local.as_deref().or(board_cursor)
    } else {
        board_cursor
    };
    let cursor = match stored {
        None => Cursor::at(now),
        Some(t) => match Cursor::decode(t) {
            Ok(c) => c,
            Err(e) if opts.reset_cursor => {
                eprintln!("crewboard: {e}; reset to now");
                Cursor::at(now)
            }
            Err(e) => {
                return Err(CbError::config(format!(
                    "{e}; fix the Cursor field of the agent item or run with --reset-cursor"
                )));
            }
        },
    };
    let unset = stored.is_none();
    Ok(CursorRead {
        cursor,
        headless,
        local,
        unset,
    })
}

/// The duties (spec/board#fields, spec/board#lifecycle, spec/messages#signature) and the late
/// work (spec/events#stale-work): derived from the board, so a peek may run them too. Their
/// events and ticket snapshots join the collected ones.
fn run_duties(
    ac: &AgentCtx,
    world: &World,
    collected: &mut Collected,
    cache: &mut StateCache,
    now: i64,
) -> CbResult<Vec<Event>> {
    let me = ac.name.to_string();
    let mut duty = duties::agent_duties(ac, world, &collected.rows, now)?;
    if crate::ctx::is_coordinator(world, &me) {
        let d = duties::coordinator_duties(
            ac,
            world,
            &collected.rows,
            &collected.security,
            cache,
            now,
        )?;
        duty.events.extend(d.events);
        duty.snaps.extend(d.snaps);
        collected.security.extend(d.security);
        collected.not_checked.extend(d.not_checked);
    } else {
        duty.events.extend(duties::orphan_security_duty(
            ac,
            world,
            &collected.security,
        )?);
    }
    // one event per wait and head SHA
    duty.events
        .extend(super::late::duty(ac, world, &collected.rows, cache, now));
    for (item, snap) in &duty.snaps {
        collected.next_snaps.insert(item.clone(), snap.clone());
    }
    Ok(duty.events)
}

/// Adds the events of the duties. A peek prints nothing, so what the duties found is kept for the
/// next real cycle; a real cycle also delivers what a peek kept.
fn merge_duty_events(
    collected: &mut Collected,
    duty_events: Vec<Event>,
    cache: &mut StateCache,
    quiet: bool,
) {
    if quiet {
        // A `notes-not-checked` event is not kept: the peek leaves the note memory as it was, so
        // the next real cycle raises it again, and a kept copy would show it twice.
        let (again, keep): (Vec<Event>, Vec<Event>) = duty_events
            .into_iter()
            .partition(|e| e.kind == super::own_notes::NOT_CHECKED);
        for e in keep {
            if !cache.liveness.deferred.contains(&e) {
                cache.liveness.deferred.push(e);
            }
        }
        collected
            .events
            .extend(cache.liveness.deferred.iter().cloned());
        collected.events.extend(again);
    } else {
        collected
            .events
            .extend(std::mem::take(&mut cache.liveness.deferred));
        collected.events.extend(duty_events);
    }
    sort_events(&mut collected.events);
}

/// Prints the events (a peek prints one line). The cursor moves only after the output is out
/// (spec/events#watch-semantics).
fn print_events(
    out: &mut dyn Write,
    collected: &Collected,
    me: &str,
    next_text: &str,
    polls: u64,
    last_ok: &str,
    opts: PollOpts,
) -> CbResult<()> {
    if opts.quiet {
        best_effort_output(writeln!(
            out,
            "events pending: {} event(s), {} security event(s); {}",
            collected.events.len(),
            collected.security.len(),
            status_line(next_text, polls, Some(last_ok))
        ));
        best_effort_output(out.flush());
        return Ok(());
    }
    let text = if opts.json {
        render_json(collected, next_text, polls, last_ok) + "\n"
    } else {
        render_human(collected, me, next_text)
            + &format!("\n{}\n", status_line(next_text, polls, Some(last_ok)))
    };
    out.write_all(text.as_bytes())
        .and_then(|_| out.flush())
        .map_err(|e| CbError::config(format!("cannot write output: {e}")))
}

/// Stores the new cursor of a real cycle: in the state cache for a headless dir, else in the
/// `Cursor` field of the agent item.
fn store_cursor(
    ac: &AgentCtx,
    cache: &mut StateCache,
    read: &CursorRead,
    next: &Cursor,
    next_text: &str,
) -> CbResult<()> {
    if read.headless {
        if *next != read.cursor || read.local.is_none() {
            cache.poll.local_cursor = Some(next_text.to_string());
        }
    } else if *next != read.cursor || read.unset {
        ac.write_own(Field::Cursor, FieldValue::Text(next_text))?;
    }
    Ok(())
}

/// The "no events" answer of a cycle.
fn no_events_line(
    collected: &Collected,
    cursor: &Cursor,
    polls: u64,
    last_ok: &str,
    json_out: bool,
) -> String {
    if json_out {
        json!({"status":"no-events","events":[],"security":[],"foreign_dropped":collected.foreign,
               "cursor":cursor.encode(),"polls":polls,"last_ok":last_ok})
        .to_string()
    } else {
        format!(
            "no events: {} (foreign comments dropped this cycle: {}; trust problems: {})",
            status_line(&cursor.encode(), polls, Some(last_ok)),
            collected.foreign,
            collected.trust_warnings().count()
        )
    }
}

/// One cycle. Events are printed to `out` (before the cursor moves).
pub fn cycle(
    ac: &AgentCtx,
    cache: &mut StateCache,
    opts: PollOpts,
    out: &mut dyn Write,
) -> CbResult<CycleOut> {
    let me = ac.name.to_string();
    let item_id = ac.agent.item_id.clone();
    let world = load_world(&ac.ctx, std::slice::from_ref(&item_id), cache)?;
    let my_item = world.items.get(&item_id).ok_or_else(|| {
        CbError::config(format!(
            "the agent item {item_id} of {me} is not readable by id; was it deleted?"
        ))
    })?;
    let now = now_epoch();
    cache.index.drop_foreign(&ac.ctx.cfg.repos);
    // A ticket command may have posted a note since this copy read the state file.
    cache.refresh_notes(&ac.state_path());
    cache.notes.drop_foreign(&ac.ctx.cfg.repos);
    if !cache.index.tickets_scanned {
        discover_tickets(&ac.ctx.reader(), &world.trust, &mut cache.index)?;
    }
    // The model of a wake in a headless config dir writes no heartbeat of the coordinator: the
    // heartbeat says that the interactive coordinator is there (spec/agents#the-model-wake).
    let hold_heartbeat =
        opts.hold_heartbeat || (crate::headless::in_wake_child() && ac.ctx.cd.is_headless()?);
    check_state_and_heartbeat(ac, &world, &me, my_item, now, hold_heartbeat)?;
    let read = read_cursor(ac, cache, my_item, opts, now)?;
    let cursor = &read.cursor;
    let etags_before = cache.poll.etags.clone();
    let snaps_before = cache.index.ticket_snaps.clone();
    let notes_before = cache.notes.clone();
    let mut collected = collect(ac, &world, cursor, cache, !opts.quiet)?;
    // The duties of the cycle (owner commands, the leave of a draining agent, notes to the
    // owner) are not work of the model: the write cap of a wake neither counts nor refuses them,
    // so an owner's `/crew pause` still takes effect at the cap.
    let duty_events =
        crate::github::write_cap::uncounted(|| run_duties(ac, &world, &mut collected, cache, now))?;
    merge_duty_events(&mut collected, duty_events, cache, opts.quiet);
    if opts.quiet {
        // A peek reports and changes nothing that a later real cycle depends on: a deleted
        // note that it counted is raised again by the next real cycle.
        cache.index.ticket_snaps = snaps_before;
        cache.notes = notes_before;
    }
    if opts.quiet && !collected.is_empty() {
        // A peek leaves the events pending. An ETag saved now would make the next read a
        // 304 ("nothing changed") and hide them: the quiet poll must not poison the cache.
        cache.poll.etags = etags_before;
    }
    let next = cursor.advance(&collected.handled);
    let next_text = next.encode();
    cache.poll.polls += 1;
    let polls = cache.poll.polls;
    let last_ok = now_ts();
    if !collected.is_empty() {
        print_events(out, &collected, &me, &next_text, polls, &last_ok, opts)?;
    }
    if !opts.quiet {
        // Printed, and reported by the duties (a failed report failed the cycle before the
        // print): a deleted note of this coordinator is forgotten only now, and a ticket that is
        // not checked as before changes the note memory only now.
        super::own_notes::settle(&mut cache.notes, &collected.security);
        super::own_notes::settle_not_checked(&mut cache.notes, &collected.not_checked, now);
    }
    if !opts.quiet {
        store_cursor(ac, cache, &read, &next, &next_text)?;
    }
    if !opts.quiet && !read.headless && crate::ctx::is_coordinator(&world, &me) {
        // The label follows the open question: one list per repo, at most every 5 minutes. Only
        // the coordinator's real cycle runs it: a peek must not write, and a headless watch
        // writes no ticket (spec/agents#headless-coordinator).
        for w in super::needs_owner_sync::run(ac, &world, &collected.rows, cache, now) {
            eprintln!("{w}");
        }
    }
    if !opts.quiet {
        cache.index.ticket_snaps = collected.next_snaps.clone();
    }
    cache.poll.last_ok = Some(last_ok.clone());
    cache.poll.last_cursor = Some(if opts.quiet {
        cursor.encode()
    } else {
        next_text.clone()
    });
    // The cursor and the nonce record must reach the disk: a lost save would deliver the same
    // events at every poll and forget used nonces. The events are out already (`print_events`
    // above), so a caller that keeps them loses none when this save fails.
    ac.save_cache_required(cache)?;
    if collected.is_empty() {
        let line = no_events_line(&collected, cursor, polls, &last_ok, opts.json);
        Ok(CycleOut {
            exit: Exit::NoEvents,
            no_events_line: Some(line),
        })
    } else {
        Ok(CycleOut {
            exit: Exit::Ok,
            no_events_line: None,
        })
    }
}

/// One real cycle for a caller that must keep the events before the cursor moves (the events
/// file of a wake). `events` gets the text of a poll with events (the events and the status
/// line), written and then flushed, and a failed write or flush fails the cycle before the
/// cursor is stored (see [`cycle`]). A cycle without events writes nothing.
pub fn poll_events(
    ac: &AgentCtx,
    opts: PollOpts,
    events: &mut dyn Write,
) -> Result<Exit, (CbError, String)> {
    let mut cache = ac.load_cache();
    match cycle(ac, &mut cache, opts, events) {
        Ok(c) => Ok(c.exit),
        Err(e) => Err((e, error_line(&cache))),
    }
}

/// Default of `watch --timeout`.
pub const DEFAULT_TIMEOUT: &str = "30m";
/// Default of `watch --interval`.
pub const DEFAULT_INTERVAL: &str = "60s";

/// The timeout and the interval of `watch`: the flag, else the `[loop]` table of the agent
/// config, else the default. A flag always wins.
pub fn loop_durations(
    timeout: Option<&str>,
    interval: Option<&str>,
    cfg: Option<&crate::config::LoopConfig>,
) -> CbResult<(Duration, Duration)> {
    let t = timeout
        .or_else(|| cfg.and_then(|c| c.timeout.as_deref()))
        .unwrap_or(DEFAULT_TIMEOUT);
    let i = interval
        .or_else(|| cfg.and_then(|c| c.interval.as_deref()))
        .unwrap_or(DEFAULT_INTERVAL);
    let parse = |s: &str| crate::clock::parse_duration(s).map_err(CbError::config);
    Ok((parse(t)?, parse(i)?))
}

fn error_line(cache: &StateCache) -> String {
    status_line(
        &cache.last_cursor_hint(),
        cache.poll.polls,
        cache.poll.last_ok.as_deref(),
    )
}

/// `poll`: one cycle. On error: the error and the status line to print with it.
pub fn poll(ac: &AgentCtx, opts: PollOpts, out: &mut dyn Write) -> Result<Exit, (CbError, String)> {
    let mut cache = ac.load_cache();
    match cycle(ac, &mut cache, opts, out) {
        Ok(c) => {
            if let Some(l) = &c.no_events_line {
                best_effort_output(writeln!(out, "{l}"));
                best_effort_output(out.flush());
            }
            Ok(c.exit)
        }
        Err(e) => Err((e, error_line(&cache))),
    }
}

/// `watch`: cycles until there are events or the timeout is over. A GitHub or network error
/// is retried twice (a line for each retry goes to `notice`); then it is exit 3 with the
/// status line. A rate limit error is exit 3 at once: it names its wait, and a cycle before
/// that time only sends requests that GitHub refuses. A timeout after a cycle that failed is
/// exit 3 too, never "no events": a watcher that cannot see events never returns 1. A rule
/// refusal is exit 2 at once.
#[allow(
    clippy::disallowed_methods,
    reason = "real elapsed time of the watch loop, which runs for real"
)]
pub fn watch(
    ac: &AgentCtx,
    timeout: Duration,
    interval: Duration,
    opts: PollOpts,
    out: &mut dyn Write,
    notice: &mut dyn Write,
) -> Result<Exit, (CbError, String)> {
    let mut cache = ac.load_cache();
    let start = std::time::Instant::now();
    let mut consecutive_errors = 0;
    loop {
        // the error of this cycle, when it failed and may be tried again
        let failed = match cycle(ac, &mut cache, opts, out) {
            Ok(c) if c.exit == Exit::Ok => return Ok(Exit::Ok),
            Ok(_) => {
                consecutive_errors = 0;
                None
            }
            Err(CbError::Network(e))
                if !matches!(e, BackendError::Auth(_))
                    && e.rate_limit_wait().is_none()
                    && consecutive_errors < 2 =>
            {
                consecutive_errors += 1;
                Some(CbError::Network(e))
            }
            Err(e) => return Err((e, error_line(&cache))),
        };
        if start.elapsed() + interval > timeout {
            // no time for one more cycle: the last one failed, so this is no "no events"
            if let Some(e) = failed {
                return Err((e, error_line(&cache)));
            }
            let line = if opts.json {
                json!({"status":"no-events","events":[],"security":[],"polls":cache.poll.polls,
                       "last_ok":cache.poll.last_ok,"cursor":cache.last_cursor_hint(),"timeout":true})
                .to_string()
            } else {
                format!(
                    "no events: timeout after {}s; {}",
                    start.elapsed().as_secs(),
                    error_line(&cache)
                )
            };
            writeln!(out, "{line}").ok();
            out.flush().ok();
            return Ok(Exit::NoEvents);
        }
        if let Some(e) = &failed {
            best_effort_output(writeln!(
                notice,
                "crewboard: transient error ({e}); retrying"
            ));
        }
        // an edit of AUTHORITY.md by the owner reaches the next cycle
        ac.ctx.forget_authority();
        crate::clock::pause(interval);
    }
}

#[cfg(test)]
mod tests {
    use crate::config::LoopConfig;

    #[test]
    fn a_fresh_copy_of_an_older_message_does_not_explain_a_status_change() {
        use crate::items::ItemSnapshot;
        use crate::protocol::names::Kind;
        use crate::protocol::signature::generate_key;
        use crate::registry::tests::{cfg, join_comment, owner, pub_line, signed};
        use crate::registry::{build_trust, resolve};
        use std::collections::HashMap;
        let k = generate_key().unwrap();
        let cfg = cfg();
        let reg = resolve(
            &cfg,
            &[
                join_comment(1, "claude@a", &k, "PVTI_a"),
                owner(2, "/crew approve claude@a role=coordinator"),
            ],
        );
        let item = ItemSnapshot {
            archived: false,
            id: "PVTI_a".into(),
            updated_at: "2026-10-15T14:00:00Z".into(),
            item_type: "DRAFT_ISSUE".into(),
            project_number: Some(15),
            issue_state: None,
            fields: [
                ("Key".to_string(), pub_line(&k, "claude@a")),
                ("State".to_string(), "active".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let trust = build_trust(&reg, &HashMap::from([("PVTI_a".into(), item)]), 15);
        let original = signed(
            10,
            "owner-login",
            &k,
            "claude@a",
            "hermes@b",
            Kind::Info,
            "moved",
        );
        let mut copy = original.clone();
        copy.id = 11;
        copy.created_epoch += 60;
        copy.updated_epoch += 60;
        let fresh_from = |id: u64| move |c: &crate::comments::Comment| c.id >= id;
        let none = crate::protocol::replay::Seen::default();
        // the original was deleted, but this host remembers it: the copy explains nothing
        let (_, remembered) = crate::events::copy_map_from(
            std::slice::from_ref(&original),
            &cfg,
            &trust,
            none.clone(),
        );
        let only_copy = [copy.clone()];
        assert!(!explained_by_fresh_message(
            &only_copy,
            &cfg,
            &trust,
            &remembered,
            fresh_from(11)
        ));
        let window = [original.clone(), copy];
        // only the copy is fresh: it explains nothing, so the timeline is read
        assert!(!explained_by_fresh_message(
            &window,
            &cfg,
            &trust,
            &none,
            fresh_from(11)
        ));
        // the reader of the fresh comments alone (before the fix) took the copy for a message
        assert!(explained_by_fresh_message(
            &window[1..],
            &cfg,
            &trust,
            &none,
            fresh_from(11)
        ));
        // control: a fresh genuine message explains the change
        assert!(explained_by_fresh_message(
            &window,
            &cfg,
            &trust,
            &none,
            fresh_from(10)
        ));
        assert!(explained_by_fresh_message(
            &[original],
            &cfg,
            &trust,
            &none,
            fresh_from(10)
        ));
    }

    #[test]
    fn watch_durations_come_from_the_flag_then_the_loop_table_then_the_default() {
        let cfg = LoopConfig {
            interval: Some("20s".into()),
            timeout: Some("10m".into()),
            log: None,
        };
        let secs = |t: (Duration, Duration)| (t.0.as_secs(), t.1.as_secs());
        // defaults
        assert_eq!(secs(loop_durations(None, None, None).unwrap()), (1800, 60));
        // the table
        assert_eq!(
            secs(loop_durations(None, None, Some(&cfg)).unwrap()),
            (600, 20)
        );
        // a flag wins over the table, key by key
        assert_eq!(
            secs(loop_durations(Some("1m"), None, Some(&cfg)).unwrap()),
            (60, 20)
        );
        assert_eq!(
            secs(loop_durations(None, Some("5s"), Some(&cfg)).unwrap()),
            (600, 5)
        );
        // a table with one key leaves the other at its default
        let half = LoopConfig {
            timeout: Some("5m".into()),
            ..LoopConfig::default()
        };
        assert_eq!(
            secs(loop_durations(None, None, Some(&half)).unwrap()),
            (300, 60)
        );
        // an unparsable flag is an error
        assert!(loop_durations(Some("soon"), None, Some(&cfg)).is_err());
    }

    use super::*;

    fn ev(kind: &str, class: EventClass, issue: u64) -> Event {
        Event {
            class,
            comment_id: 1,
            repo: "a/b".into(),
            issue,
            url: String::new(),
            author: "o".into(),
            from: "c@x".into(),
            to: "d@x".into(),
            kind: kind.into(),
            re: "none".into(),
            ts: String::new(),
            verified: true,
            body: String::new(),
        }
    }

    #[test]
    fn ping_and_pong_are_silent_and_a_real_message_is_not() {
        let cfg = crate::config::BoardConfig::parse(
            "initiative = \"x\"\nproject_owner = \"a\"\nproject_number = 1\nrepos = [\"a/b\"]\nowner_login = \"a\"\nregistry_issue = 2\n",
        )
        .unwrap();
        let reg = &cfg;
        // ping from the coordinator in the registry issue: silent
        assert!(is_liveness_traffic(
            &ev("ping", EventClass::Message, 2),
            reg,
            false,
            true
        ));
        // pong: silent for the coordinator, delivered to nobody else anyway
        assert!(is_liveness_traffic(
            &ev("pong", EventClass::Message, 2),
            reg,
            true,
            false
        ));
        assert!(!is_liveness_traffic(
            &ev("pong", EventClass::Message, 2),
            reg,
            false,
            false
        ));
        // a ping from a dev, a ping in a ticket, and every other kind reach the model
        assert!(!is_liveness_traffic(
            &ev("ping", EventClass::Message, 2),
            reg,
            false,
            false
        ));
        assert!(!is_liveness_traffic(
            &ev("ping", EventClass::Message, 9),
            reg,
            false,
            true
        ));
        for k in [
            "report",
            "request",
            "done",
            "info",
            "question",
            "agent-dead",
        ] {
            assert!(
                !is_liveness_traffic(&ev(k, EventClass::Message, 2), reg, true, true),
                "{k}"
            );
        }
        assert!(!is_liveness_traffic(
            &ev("ping", EventClass::Liveness, 2),
            reg,
            true,
            true
        ));
    }

    fn sample() -> Collected {
        use crate::events::Reason;
        Collected {
            events: vec![Event {
                class: EventClass::Message,
                comment_id: 7,
                repo: "a/b".into(),
                issue: 2,
                url: "https://x/7".into(),
                author: "owner".into(),
                from: "claude@a".into(),
                to: "hermes@b".into(),
                kind: "report".into(),
                re: "none".into(),
                ts: "2026-10-15T14:05:00Z".into(),
                verified: true,
                body: "hello".into(),
            }],
            security: vec![SecurityEvent {
                reason: Reason::BadSignature,
                comment_id: 8,
                repo: "a/b".into(),
                issue: 2,
                url: "https://x/8".into(),
                author: "owner".into(),
                created_at: "2026-10-15T14:00:00Z".into(),
                claimed_from: Some("claude@a".into()),
                detail: "bad".into(),
            }],
            foreign: 2,
            handled: vec![],
            trust_problems: vec!["x@y: Key field differs".into()],
            ..Collected::default()
        }
    }

    #[test]
    fn human_output_marks_verified_senders_and_refused_comments() {
        let t = render_human(&sample(), "hermes@b", "c1 ts=x seen=");
        assert!(t.contains("from: claude@a (verified)"));
        assert!(t.contains("SECURITY EVENT: bad-signature"));
        assert!(t.contains("NOT delivered"));
        assert!(t.contains("WARNING: trust problem: x@y"));
        assert!(t.contains("2 foreign comment(s) dropped"));
        // an unverified-looking event would not carry the marker
        let mut c = sample();
        c.events[0].verified = false;
        assert!(!render_human(&c, "hermes@b", "c").contains("(verified)"));
    }

    #[test]
    fn the_text_has_no_warning_for_an_agent_that_left_as_the_log_says() {
        let problem = "x@y: the registry log ended this agent (left marker)";
        let mut c = sample();
        c.trust_problems = vec![problem.into(), "z@y: Key field differs".into()];
        // x@y left with a signed marker and its State is `left`: no WARNING for it
        c.left = vec!["x@y".into()];
        let t = render_human(&c, "hermes@b", "c1");
        assert!(!t.contains("WARNING: trust problem: x@y"), "{t}");
        assert!(t.contains("WARNING: trust problem: z@y"), "{t}");
        let cursor = Cursor::at(0);
        let line = no_events_line(&c, &cursor, 1, "t", false);
        assert!(line.ends_with("trust problems: 1)"), "{line}");
        // the JSON output is the same as before: it keeps both problems
        let v: serde_json::Value = serde_json::from_str(&render_json(&c, "c1", 1, "t")).unwrap();
        assert_eq!(v["trust_problems"].as_array().map(Vec::len), Some(2), "{v}");
        assert_eq!(v["trust_problems"][0], problem);
        assert!(v.get("left").is_none(), "{v}");
        // control: a left agent whose State was set back is not in `left`: the WARNING stays
        c.left.clear();
        let t = render_human(&c, "hermes@b", "c1");
        assert!(
            t.contains(&format!("WARNING: trust problem: {problem}")),
            "{t}"
        );
        let line = no_events_line(&c, &cursor, 1, "t", false);
        assert!(line.ends_with("trust problems: 2)"), "{line}");
        // control: a name that is only the start of another name hides nothing
        c.left = vec!["x@".into()];
        assert_eq!(c.trust_warnings().count(), 2);
    }

    #[test]
    fn json_output_is_valid_and_says_events_or_no_events() {
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&sample(), "c1", 3, "t")).unwrap();
        assert_eq!(v["status"], "events");
        assert_eq!(v["events"][0]["comment_id"], 7);
        assert_eq!(v["security"][0]["reason"], "bad_signature");
        assert_eq!(v["polls"], 3);
        let empty = Collected::default();
        assert!(empty.is_empty());
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&empty, "c1", 1, "t")).unwrap();
        assert_eq!(v["status"], "no-events");
        // a security event alone is not "no events"
        let only_security = Collected {
            security: sample().security,
            ..Collected::default()
        };
        assert!(!only_security.is_empty());
    }

    #[test]
    fn no_events_line_always_carries_cursor_polls_and_last_ok() {
        let l = status_line(
            "c1 ts=2026-10-15T14:05:00Z seen=",
            7,
            Some("2026-10-15T14:06:00Z"),
        );
        assert!(
            l.contains("cursor=c1 ts=")
                && l.contains("polls=7")
                && l.contains("last_ok=2026-10-15T14:06:00Z")
        );
        assert!(status_line("c", 0, None).contains("last_ok=never"));
    }
}
