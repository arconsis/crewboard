//! `status` (basic, spec/cli#commands, spec/board#item-ids-are-the-source-of-truth): agents with
//! state and heartbeat age, items that are known by id but missing from the item listing, foreign
//! comment count, rate limit.

use super::agent_row::{AgentRow, caps_of_row, declared_tags, tier_of, version_of};
use super::review_wait::ReviewWait;
use super::{AgentCtx, Backend, Ctx, Global, load_world, resolve_board_config};
use crate::backend::identity::Identity;
use crate::clock::{fmt_age, format_ts, now_epoch, parse_ts};
use crate::comments::Comment;
use crate::config::BoardConfig;
use crate::error::CbResult;
use crate::events::{is_foreign, security_scan};
use crate::feed;
use crate::owner_cmd::role_name;
use crate::registry::{CREW_PREFIX, Trust};
use crate::rules::fields::Field;
use crate::rules::status::Status;
use crate::services::ticket_index::{discover_tickets, read_ticket_rows_and_closed};
use crate::state::StateCache;
use crate::state::TicketIndex;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The liveness word of the agent of a ticket that it can still lose: `late` or `dead`, and only
/// while the ticket is one a derived reassign returns (a legacy `Needs Human` reads as Blocked).
fn agent_problem(word: String, status: Option<&str>) -> Option<String> {
    (word == "late" || word == "dead")
        .then_some(word)
        .filter(|_| status.is_some_and(crate::late::liveness::reassignable_status))
}

/// The warnings about Ready tickets: a paused agent holds Ready tickets that nothing starts, and
/// a Ready ticket has no Agent (an older `reassign` left it so; a ticket in Ready has an agent
/// now). Pure.
pub fn ready_warnings(rows: &[AgentRow], tickets: &[TicketLine]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rows {
        let keys: Vec<String> = tickets
            .iter()
            .filter(|t| t.agent.as_deref() == Some(r.name.as_str()))
            .filter(|t| Status::Ready.is(t.status.as_deref()))
            .map(|t| t.key.clone())
            .collect();
        if r.state.as_deref() == Some("paused") && !keys.is_empty() {
            out.push(crate::late::liveness::paused_ready_text(&r.name, &keys));
        }
    }
    for t in tickets {
        if Status::Ready.is(t.status.as_deref()) && t.agent.is_none() {
            out.push(format!(
                "warning: {} is Ready without an Agent (an older reassign left it so): `crewboard assign {} --to <agent>`",
                t.key, t.key
            ));
        }
    }
    out
}

/// One ticket as the board shows it, with the liveness of its agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketLine {
    pub key: String,
    pub item_id: crate::base::ItemId,
    pub status: Option<String>,
    pub agent: Option<String>,
    /// The optional `Order` field: the position in the queue of the agent.
    pub order: Option<i64>,
    /// Seconds since the last change of the item on the board.
    pub age: Option<i64>,
    /// `stale` or `dead`: the agent of this ticket does not answer (a stale ticket).
    pub agent_problem: Option<String>,
    /// The PR of the ticket was merged without a passed `verify` of crewboard.
    pub merged_without_verify: bool,
    /// A Review ticket with a signed `done`: since when it waits for `verify`.
    pub review_wait: Option<ReviewWait>,
    /// A Review ticket whose latest `done` passed `verify` on the current PR head and waits for
    /// its merge: the time of that verify (Unix seconds).
    pub verified_waiting_since: Option<i64>,
    /// What the signed log shows, when the board `Status` contradicts it (a Done without proof is
    /// detected here, not prevented). `None`: the board agrees with the log, or the log
    /// says nothing.
    pub log_status: Option<String>,
    /// Blocked or Review with an open question to the owner and an open issue: the signed `ts`
    /// of that question (Unix seconds, `crate::ticket::owner_wait`).
    pub owner_wait_since: Option<i64>,
    /// The issue of the ticket is closed.
    pub issue_closed: bool,
    /// The board item of a ticket that did not end (the issue is open, the Status is not an
    /// end state) is archived: every write to it fails, and `tick` does not see the ticket.
    pub archived_open: bool,
}

/// The tickets whose board `Status` the signed log does not support, as `(ticket, board status,
/// status of the log)`. The same judgement as the `field-mismatch` of `audit`
/// (`ticket::log::status_contradicts`).
pub fn log_mismatches(tickets: &[TicketLine]) -> Vec<(&str, &str, &str)> {
    tickets
        .iter()
        .filter_map(|t| {
            Some((
                t.key.as_str(),
                t.status.as_deref().unwrap_or("empty"),
                t.log_status.as_deref()?,
            ))
        })
        .collect()
}

/// The keys of the tickets of `agent` that are In Progress, in key order. "Busy" is derived from
/// the board, not from the agent State (spec/board#lifecycle). Pure.
pub fn in_progress_keys(rows: &[crate::ticket::TicketRow], agent: &str) -> Vec<String> {
    let mut keys: Vec<String> = rows
        .iter()
        .filter(|r| r.is_agent(agent) && r.in_status(Status::InProgress))
        .map(|r| r.key())
        .collect();
    keys.sort();
    keys
}

/// The word of the text output: `busy <key>` (`busy <k1>, <k2>` for an old board), else empty.
fn busy_text(r: &AgentRow) -> String {
    if r.busy.is_empty() {
        String::new()
    } else {
        format!("busy {}  ", r.busy.join(", "))
    }
}

/// Agents that hold more than one ticket In Progress (spec/tickets#status-flow-and-writers):
/// `(agent, keys)` in agent order. The rule is one per agent; this state comes from
/// old boards and from a stale State. Pure.
pub fn multiple_in_progress(tickets: &[TicketLine]) -> Vec<(String, Vec<String>)> {
    let mut by: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for t in tickets {
        if Status::InProgress.is(t.status.as_deref())
            && let Some(a) = t.agent.as_deref()
        {
            by.entry(a.to_string()).or_default().push(t.key.clone());
        }
    }
    by.into_iter().filter(|(_, k)| k.len() > 1).collect()
}

/// One foreign comment (spec/messages#untrusted-input): its author is neither the owner nor, for a
/// comment with a crew header, the agent account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignComment {
    /// `owner/repo#n`.
    pub issue: String,
    pub comment_id: u64,
    pub url: String,
    pub author: String,
    pub created_at: String,
    /// Why it is foreign: `crew-header-by-foreign-author` (it wears a crew header),
    /// `headerless-crew-account-comment` (the agent account posts without a header: it is no
    /// owner message and no signed message) or `headerless-foreign-author`.
    pub reason: &'static str,
}

impl ForeignComment {
    pub fn to_json(&self) -> Value {
        json!({"issue": self.issue, "comment_id": self.comment_id, "url": self.url,
               "author": self.author, "created_at": self.created_at, "reason": self.reason})
    }
}

/// The foreign comments among `comments`, in feed order.
pub fn foreign_comments(
    comments: &[Comment],
    cfg: &BoardConfig,
    trust: &Trust,
) -> Vec<ForeignComment> {
    comments
        .iter()
        .filter(|c| is_foreign(c, cfg, trust))
        .map(|c| ForeignComment {
            issue: format!("{}#{}", c.repo, c.issue),
            comment_id: c.id,
            url: c.url.clone(),
            author: c.author.clone(),
            created_at: c.created.clone(),
            reason: if c.body.starts_with(CREW_PREFIX) {
                "crew-header-by-foreign-author"
            } else if trust.knows_login(&c.author) {
                "headerless-crew-account-comment"
            } else {
                "headerless-foreign-author"
            },
        })
        .collect()
}

/// Items named by id (the registry) that the item listing does not return.
pub fn missing_from_listing(
    known: &[crate::base::ItemId],
    listed: &[crate::base::ItemId],
) -> Vec<crate::base::ItemId> {
    let set: BTreeSet<&crate::base::ItemId> = listed.iter().collect();
    let mut m: Vec<crate::base::ItemId> =
        known.iter().filter(|k| !set.contains(k)).cloned().collect();
    m.sort();
    m.dedup();
    m
}

/// `e2e,x86-builds tier:high`, or `-`.
pub fn tags_text(r: &AgentRow) -> String {
    let mut v = declared_tags(r).join(",");
    if let Some(t) = tier_of(r) {
        if !v.is_empty() {
            v.push(' ');
        }
        v.push_str(&format!("tier:{t}"));
    }
    if v.is_empty() { "-".to_string() } else { v }
}

/// True if the last `start` of this agent failed the toolchain check
/// (spec/agents#toolchain-check-of-start).
pub fn toolchain_unreachable(r: &AgentRow) -> bool {
    caps_of_row(r)
        .facts
        .iter()
        .any(|t| t == super::profile::TOOLCHAIN_FLAG)
}

pub fn heartbeat_age(hb: Option<&str>, now: i64) -> Option<i64> {
    hb.and_then(parse_ts).map(|t| now - t)
}

/// One row per agent of the registry, with its derived liveness (the `agents` of `status --json`).
fn build_rows(ctx: &Ctx, world: &super::World, now: i64) -> Vec<AgentRow> {
    let interval = ctx.hb_interval;
    let mut rows = Vec::new();
    for e in world.reg.agents.values() {
        let item = e.join.as_ref().and_then(|j| world.items.get(&j.item_id));
        let (_, _, live) = crate::ctx::agent_liveness(world, &e.name, now, interval);
        let failing = crate::ctx::agent_wake_failing(world, &e.name);
        let hb = item
            .and_then(|i| i.get(Field::Heartbeat))
            .map(str::to_string);
        rows.push(AgentRow {
            name: e.name.clone(),
            approved: e.approved(),
            rejected: e.rejected,
            trusted: world.trust.get(&e.name).is_some(),
            role: e.approval.as_ref().map(|a| role_name(a.role).to_string()),
            state: item.and_then(|i| i.get(Field::State)).map(str::to_string),
            heartbeat_age: heartbeat_age(hb.as_deref(), now),
            heartbeat: hb,
            runtime: item.and_then(|i| i.get(Field::Runtime)).map(str::to_string),
            host: item.and_then(|i| i.get(Field::Host)).map(str::to_string),
            item_id: e.join.as_ref().map(|j| j.item_id.clone()),
            login: e.login().map(str::to_string),
            capabilities: item
                .and_then(|i| i.get(super::profile::FIELD))
                .map(str::to_string),
            liveness: if e.approved() {
                crate::late::liveness::shown_word(&live, failing.as_ref()).to_string()
            } else {
                "-".to_string()
            },
            wake_failing: failing.filter(|_| e.approved()),
            busy: Vec::new(),
        });
    }
    rows
}

/// The context, the cache and the extra item ids of the board that `status` reads. A joined
/// agent gives its own config (and, with `with_diff`, the diff of its copy of the board config
/// against the default branch: one read); without an agent config the owner's resolution is used.
fn open_board(g: &Global, with_diff: bool) -> CbResult<Opened> {
    match AgentCtx::load(g) {
        Ok(ac) => {
            let cache = ac.load_cache();
            let extra = vec![ac.agent.item_id.clone()];
            let board_diff = with_diff.then(|| super::board_refresh::differs(&ac));
            Ok(Opened {
                ctx: ac.ctx,
                cache,
                extra,
                board_diff,
            })
        }
        Err(_) => {
            let cfg = resolve_board_config(g)?;
            let ctx = Ctx::load(Backend::agent()?, cfg, g.dir()?)?;
            Ok(Opened {
                ctx,
                cache: StateCache::default(),
                extra: vec![],
                board_diff: None,
            })
        }
    }
}

struct Opened {
    ctx: Ctx,
    cache: StateCache,
    extra: Vec<crate::base::ItemId>,
    /// For a joined agent: the copy of the board config against the default branch.
    board_diff: Option<Result<Option<String>, String>>,
}

/// The agent rows of the board and nothing else (three reads of GitHub): what `status --json`
/// prints under `agents`. The board check of `crewboard lock` asks for it in process.
pub fn agent_rows(g: &Global) -> CbResult<Vec<AgentRow>> {
    let Opened {
        ctx,
        mut cache,
        extra,
        ..
    } = open_board(g, false)?;
    let world = load_world(&ctx, &extra, &mut cache)?;
    Ok(build_rows(&ctx, &world, now_epoch()))
}

/// Everything `status` reads from the board and the feed. `status --queue` stops here.
struct Snapshot {
    ctx: Ctx,
    world: super::World,
    board_diff: Option<Result<Option<String>, String>>,
    now: i64,
    rows: Vec<AgentRow>,
    trows: Vec<crate::ticket::TicketRow>,
    tickets: Vec<TicketLine>,
    /// Items that the board lists.
    listed: usize,
    /// Items known by id but absent from the (eventually consistent) listing.
    missing: Vec<crate::base::ItemId>,
    /// Agent items that are archived on the board: the listing leaves them out, the read by id
    /// has them.
    archived: Vec<crate::base::ItemId>,
    /// How the feed was read.
    feed: FeedState,
    /// The whole feed of every repo.
    comments: Vec<Comment>,
    late: LateView,
    /// `owner_wait_days` of AUTHORITY.md (the default when the file cannot be read).
    owner_wait_days: u32,
    /// Why `owner_wait_days` is the default although the file may set it: the file could not be
    /// read or its front matter is bad (one line).
    owner_wait_note: Option<String>,
    foreign_list: Vec<ForeignComment>,
    security_list: Vec<crate::events::SecurityEvent>,
}

/// The late waits of every ticket and agent, with the GitHub reads they cost.
struct LateView {
    waits: Vec<crate::late::Late>,
    expect: crate::late::Expect,
    reads: u32,
    coordinator_late: bool,
}

/// What `status` reads in addition for the full output: the PR column, the option count and
/// the rate limits.
struct Extras {
    pr_entries: Vec<(String, String, Option<super::pr_state::PrView>)>,
    many: Vec<(String, Vec<String>)>,
    agent_options: usize,
    option_warning: Option<String>,
    core: crate::backend::identity::RateLimit,
    gql: crate::backend::identity::RateLimit,
}

/// The tickets: the local index plus the open `crew:work` issues, each read by id. Sets `busy`
/// on the agent rows and returns the ticket rows with one board line per ticket.
fn read_tickets(
    ctx: &Ctx,
    world: &super::World,
    cache: &StateCache,
    rows: &mut [AgentRow],
    now: i64,
) -> CbResult<(Vec<crate::ticket::TicketRow>, Vec<TicketLine>)> {
    let mut tmp = StateCache {
        index: TicketIndex {
            tickets: cache.index.tickets.clone(),
            ..TicketIndex::default()
        },
        ..StateCache::default()
    };
    discover_tickets(&ctx.reader(), &world.trust, &mut tmp.index)?;
    let crate::services::ticket_index::TicketRead {
        rows: trows,
        closed,
        archived,
    } = read_ticket_rows_and_closed(&ctx.reader(), &mut tmp.index.tickets)?;
    for r in rows.iter_mut() {
        r.busy = in_progress_keys(&trows, &r.name);
    }
    let word_of = |name: &str| {
        rows.iter()
            .find(|r| r.name == name)
            .map(|r| r.liveness.clone())
    };
    let mut tickets: Vec<TicketLine> = trows
        .iter()
        .map(|t| TicketLine {
            key: t.key(),
            item_id: t.item_id.clone(),
            status: t.status_str().map(str::to_string),
            agent: t.agent.clone(),
            order: t.order,
            age: t.updated.map(|u| now - u),
            agent_problem: t
                .agent
                .as_deref()
                .and_then(word_of)
                .and_then(|w| agent_problem(w, t.status_str())),
            merged_without_verify: false,
            review_wait: None,
            verified_waiting_since: None,
            log_status: None,
            owner_wait_since: None,
            issue_closed: closed.contains(t.item_id.as_str()),
            archived_open: archived.contains(t.item_id.as_str())
                && !closed.contains(t.item_id.as_str())
                && !t
                    .status_str()
                    .and_then(Status::parse_board)
                    .is_some_and(Status::ended),
        })
        .collect();
    tickets.sort_by(|a, b| a.key.cmp(&b.key));
    Ok((trows, tickets))
}

/// Per ticket: the board `Status` against the signed log, a PR merged without a passed verify,
/// and how long a Review ticket has waited for verify. The comments are read already; a note
/// on the ticket needs no read, a Review ticket costs one PR GET.
fn mark_ticket_proof(
    ctx: &Ctx,
    world: &super::World,
    tickets: &mut [TicketLine],
    comments: &[Comment],
    now: i64,
) {
    for t in tickets {
        let Some((repo, n)) = t.key.rsplit_once('#') else {
            continue;
        };
        let own: Vec<Comment> = comments
            .iter()
            .filter(|c| {
                n.parse::<u64>().ok() == Some(c.issue) && crate::base::same_repo(&c.repo, repo)
            })
            .cloned()
            .collect();
        let msgs = crate::ticket::verified_messages(&own, &ctx.cfg, &world.trust);
        let log = crate::ticket::log::fold_ticket(&msgs);
        if crate::ticket::log::status_contradicts(&log, t.status.as_deref()) {
            t.log_status = Some(log.status.describe());
        }
        // a closed issue waits for no one (the digest skips it too)
        t.owner_wait_since = crate::ticket::owner_wait::owner_wait_since(
            &msgs,
            t.status.as_deref().and_then(Status::parse_board),
            t.agent.as_deref(),
        )
        .filter(|_| !t.issue_closed);
        t.merged_without_verify = super::tickets::merged_unverified::status_marked(
            ctx,
            t.status.as_deref(),
            t.agent.as_deref(),
            &msgs,
        );
        // How long a Review ticket has waited for verify: from the latest `done` of its agent.
        if Status::Review.is(t.status.as_deref())
            && let Some(agent) = t.agent.as_deref()
            && let Some((m, _)) = crate::ticket::latest_done(&msgs, agent)
        {
            t.review_wait = Some(ReviewWait::new(m.created, now));
        }
    }
}

/// How the feed of this call was read, over all repos (spec/events#the-local-copy-of-the-feed).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedState {
    /// `Some`: the comments of a repo came from its local copy plus the changes; the time is
    /// the oldest start of a full read among those copies. `None`: every repo was read in full.
    pub cached_full_at: Option<i64>,
    /// A copy that was not usable or not written, one line per repo.
    pub notes: Vec<String>,
}

impl FeedState {
    fn add(&mut self, repo: &str, feed: &feed::WholeFeed) {
        if let Some(t) = feed.cached_full_at {
            self.cached_full_at = Some(self.cached_full_at.map_or(t, |old| old.min(t)));
        }
        if let Some(n) = &feed.note {
            self.notes.push(format!("{repo}: {n}"));
        }
    }

    /// The line of the text output: where the comments come from, and how to read all again.
    pub fn line(&self) -> String {
        let mut s = match self.cached_full_at {
            Some(t) => format!(
                "feed: cached; last full read {}. A comment that was deleted after that time can still count; `crewboard status --full` reads all comments again",
                format_ts(t)
            ),
            None => "feed: read in full from GitHub".to_string(),
        };
        for n in &self.notes {
            s.push_str(&format!(" ({n})"));
        }
        s.push('\n');
        s
    }

    fn to_json(&self) -> Value {
        json!({"cached": self.cached_full_at.is_some(),
               "last_full_read": self.cached_full_at.map(format_ts),
               "notes": self.notes})
    }
}

/// Reads the board, the tickets and the feed. `full`: the feed comes from GitHub in full; else
/// from the local copy of each repo plus the changes, when the copy is usable.
fn read_snapshot(g: &Global, full: bool) -> CbResult<Snapshot> {
    let Opened {
        ctx,
        mut cache,
        extra,
        board_diff,
    } = open_board(g, true)?;
    let world = load_world(&ctx, &extra, &mut cache)?;
    let now = now_epoch();
    let mut rows = build_rows(&ctx, &world, now);
    let (trows, mut tickets) = read_tickets(&ctx, &world, &cache, &mut rows, now)?;
    let known: Vec<crate::base::ItemId> = rows.iter().filter_map(|r| r.item_id.clone()).collect();
    let listed = ctx.board.list_item_ids(ctx.client())?;
    // An archived item is not in the listing on purpose: the read by id says so, and such an
    // item is not missing.
    let (archived, missing): (Vec<_>, Vec<_>) = missing_from_listing(&known, &listed)
        .into_iter()
        .partition(|id| world.items.get(id).is_some_and(|i| i.archived));
    let mut comments: Vec<Comment> = Vec::new();
    let mut feed_state = FeedState::default();
    let state_dir = ctx.cd.state_dir();
    for repo in &ctx.cfg.repos {
        let copy = crate::state::feed_copy::path_of(&state_dir, repo);
        let read = feed::whole_feed(
            ctx.client(),
            repo,
            copy.as_deref(),
            full,
            &ctx.cfg.maintainers().named_set(),
        )?;
        feed_state.add(repo, &read);
        comments.extend(read.comments);
    }
    // Late work (spec/events#stale-work): the late waits of every ticket, with the GitHub reads
    // they cost.
    let found = super::late::status_late(&ctx, &world, &trows, &comments, now);
    for t in &mut tickets {
        if let Some((_, since)) = found
            .verified
            .iter()
            .find(|(id, _)| *id == t.item_id.as_str())
        {
            t.verified_waiting_since = Some(*since);
        }
    }
    let late = LateView {
        coordinator_late: crate::late::coordinator_is_late(&found.waits),
        waits: found.waits,
        expect: found.expect,
        reads: found.reads,
    };
    mark_ticket_proof(&ctx, &world, &mut tickets, &comments, now);
    // A warning only: a file that cannot be read gives the default and a note (the late scan
    // read it already, so this costs no read).
    let (owner_wait_days, owner_wait_note) = match crate::ctx::load_authority(&ctx) {
        Ok(a) => (a.owner_wait_days, None),
        Err(e) => (
            crate::authority::DEFAULT_OWNER_WAIT_DAYS,
            Some(
                e.to_string()
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            ),
        ),
    };
    let foreign_list = foreign_comments(&comments, &ctx.cfg, &world.trust);
    // Foreign comments and security events come from the whole feed.
    let security_list = security_scan(&comments, &ctx.cfg, &world.trust);
    Ok(Snapshot {
        ctx,
        world,
        board_diff,
        now,
        rows,
        trows,
        tickets,
        listed: listed.len(),
        missing,
        archived,
        comments,
        feed: feed_state,
        late,
        owner_wait_days,
        owner_wait_note,
        foreign_list,
        security_list,
    })
}

/// The tickets whose question to the owner is open `owner_wait_days` or more, as
/// `(ticket key, days)`: the longest wait first.
fn owner_overdue(snap: &Snapshot) -> Vec<(String, i64)> {
    let waits: Vec<(String, i64)> = snap
        .tickets
        .iter()
        .filter_map(|t| Some((t.key.clone(), t.owner_wait_since?)))
        .collect();
    crate::ticket::owner_wait::overdue(&waits, snap.now, snap.owner_wait_days)
}

/// The reads that only the full output needs.
fn read_extras(snap: &Snapshot) -> CbResult<Extras> {
    let ctx = &snap.ctx;
    // The PR column: the `done` messages come from the feed read above.
    let mut pr_entries: Vec<(String, String, Option<super::pr_state::PrView>)> = Vec::new();
    for t in &snap.trows {
        let (Some(st), Some(agent)) = (t.status_str(), t.agent.as_deref()) else {
            continue;
        };
        if !super::pr_state::wants_pr(Some(st)) {
            continue;
        }
        let view = super::pr_state::done_pr(
            &snap.comments,
            &ctx.cfg,
            &snap.world.trust,
            &t.repo,
            t.issue,
            agent,
        )
        .map(|(repo, n, ci_none)| {
            let c = ctx.client();
            super::pr_state::with_declared_none(super::pr_state::read_pr(c, c, &repo, n), ci_none)
        });
        pr_entries.push((t.key(), st.to_string(), view));
    }
    let many = multiple_in_progress(&snap.tickets);
    // spec/board#option-limit: the options came with the board load, no extra read
    let agent_options = ctx
        .board
        .has_field(Field::Agent)
        .map_or(0, |f| f.options.len());
    let option_warning = crate::rules::options::agent_options_warning(agent_options);
    let core = ctx.client().budget("core")?;
    let gql = ctx.client().budget("graphql")?;
    Ok(Extras {
        pr_entries,
        many,
        agent_options,
        option_warning,
        core,
        gql,
    })
}

/// One finding of `status --check`, also an entry of `problems` in `status --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// A stable word for scripts: `agent-late`, `agent-wake-failing`, `agent-dead`,
    /// `agent-untrusted`,
    /// `agent-version-too-old`, `agent-toolchain-unreachable`, `trust-problem`,
    /// `agent-options-near-limit`, `registry-foreign-comments`, `owner-answers-overdue`,
    /// `registry-near-limit`, `agent-item-archived`, `ticket-item-archived` or
    /// `version-too-old`.
    pub kind: &'static str,
    /// One line: what is wrong, and the fix or the command that shows more.
    pub text: String,
}

impl Problem {
    fn new(kind: &'static str, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    fn to_json(&self) -> Value {
        json!({"kind": self.kind, "text": self.text})
    }
}

/// The agents that `status` marks: late, dead, approved but not trusted, or with an unreachable
/// toolchain; and the agents whose last `join`, `start` or heartbeat ran a crewboard below `min`
/// (the `min_version` of the board). An agent that does not run (liveness `-`) is not late. An agent
/// below the minimum is refused at every command, so it goes late and dead: the line names the
/// update, not a restart. Pure.
pub fn agent_problems(rows: &[AgentRow], min: Option<&str>) -> Vec<Problem> {
    let mut out = Vec::new();
    for r in rows {
        let seen = r.heartbeat_age.map_or("no heartbeat".to_string(), |a| {
            format!("last heartbeat {} ago", fmt_age(a))
        });
        let below = r.approved
            && r.liveness != "-"
            && min
                .zip(version_of(r))
                .is_some_and(|(min, v)| crate::config::version::is_older(&v, min) == Some(true));
        if below {
            out.push(Problem::new(
                "agent-version-too-old",
                format!(
                    "agent {} runs crewboard {}, below min_version {}: the person who runs its host runs `crewboard update` there, then starts the agent again",
                    r.name,
                    version_of(r).unwrap_or_default(),
                    min.unwrap_or_default()
                ),
            ));
        }
        if toolchain_unreachable(r) && r.approved && r.liveness != "-" {
            out.push(Problem::new(
                "agent-toolchain-unreachable",
                format!(
                    "agent {} cannot run the build tools of the repo (toolchain unreachable at its last `start`): fix the tools or the PATH on its host and start it again; `crewboard doctor --setup` as that agent names the tool",
                    r.name
                ),
            ));
        }
        match r.liveness.as_str() {
            _ if below => {}
            "late" => out.push(Problem::new(
                "agent-late",
                format!(
                    "agent {} is late ({seen}): check its host; `crewboard status` shows its tickets",
                    r.name
                ),
            )),
            "failing" => out.push(Problem::new(
                "agent-wake-failing",
                format!(
                    "agent {} is failing ({}; {seen}): its scheduled wakes fail, so it does not see its tickets. The person who runs its host reads wake.log there and repairs the runtime",
                    r.name,
                    r.wake_failing
                        .map_or_else(|| "wake failing".to_string(), |w| w.text())
                ),
            )),
            "dead" => out.push(Problem::new(
                "agent-dead",
                format!(
                    "agent {} is dead ({seen}): start it again on its host, or end it with `crewboard stop --agent {} --force`",
                    r.name, r.name
                ),
            )),
            _ => {}
        }
        if trust_word(r) == "UNTRUSTED" {
            out.push(Problem::new(
                "agent-untrusted",
                format!(
                    "agent {} is approved but UNTRUSTED: `crewboard status` names the trust problem",
                    r.name
                ),
            ));
        }
    }
    out
}

/// The agents that left as the log says ([`crate::ctx::World::left_as_logged`], the rule that
/// the text of `watch` uses too).
fn gone(snap: &Snapshot) -> BTreeSet<&str> {
    snap.world.left_as_logged()
}

/// True for the trust problem of an agent of `gone`.
fn of_gone(gone: &BTreeSet<&str>, problem: &str) -> bool {
    crate::ctx::of_left_agent(gone, problem)
}

/// The agents that the default text of `status` counts and does not list
/// ([`hidden_agents`]). `--all` lists every agent: the set is empty then.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Hidden {
    /// The names of the agents that are not listed.
    pub names: BTreeSet<String>,
    /// How many of them left as the log says.
    pub left: usize,
    /// How many of them the owner rejected.
    pub rejected: usize,
    /// For each of them the id of the registry comment that ended it (its left marker or its
    /// reject). A comment with a lower id is from before the agent went.
    pub went: std::collections::BTreeMap<String, u64>,
}

impl Hidden {
    fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// True for an `unknown-sender` event that says only that its sender is gone: the sender is
    /// an agent that the text does not list, and the comment is from before that agent went.
    /// An event from after that time is listed: somebody still uses the name.
    fn folds(&self, x: &crate::events::SecurityEvent) -> bool {
        x.reason == crate::events::Reason::UnknownSender
            && x.claimed_from
                .as_deref()
                .and_then(|n| self.went.get(n))
                .is_some_and(|at| x.comment_id < *at)
    }

    /// The line after the agent rows, or `None` when every agent is listed.
    fn line(&self) -> Option<String> {
        let n = self.names.len();
        (n > 0).then(|| {
            format!(
                "  gone: {n} agent{} (left {}, rejected {}); show them with --all\n",
                if n == 1 { "" } else { "s" },
                self.left,
                self.rejected
            )
        })
    }

    fn to_json(&self) -> Value {
        json!({"count": self.names.len(), "left": self.left, "rejected": self.rejected,
               "names": self.names})
    }
}

/// The age in days from which the default text of `status` counts a security event and an ended
/// ticket and does not list them.
pub const RECENT_DAYS: i64 = 14;
const RECENT_SECS: i64 = RECENT_DAYS * 86_400;

/// How many security events of the last [`RECENT_DAYS`] days, and how many tickets without a
/// finding that ended in that time, the default text of `status` lists: the newest ones. It
/// counts the others.
pub const LIST_CAP: usize = 20;

/// Security events that the default text counts and does not list: the old ones
/// ([`old_events`]), or the ones over the cap ([`capped_events`]).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OldEvents {
    /// The number of events by kind (`unknown-sender`, ...).
    pub by_kind: std::collections::BTreeMap<&'static str, usize>,
    /// The creation times of the oldest and of the newest of them (Unix seconds).
    pub range: Option<(i64, i64)>,
}

impl OldEvents {
    pub fn count(&self) -> usize {
        self.by_kind.values().sum()
    }

    fn add(&mut self, kind: &'static str, at: i64) {
        *self.by_kind.entry(kind).or_insert(0) += 1;
        self.range = Some(self.range.map_or((at, at), |(a, b)| (a.min(at), b.max(at))));
    }

    /// The count line `<head>: <kinds> (<days>)`: the kinds with the most events first, then
    /// the days of the oldest and of the newest event. `None` without an event.
    fn line(&self, head: &str) -> Option<String> {
        let (from, to) = self.range?;
        let mut kinds: Vec<(&str, usize)> = self.by_kind.iter().map(|(k, n)| (*k, *n)).collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{k} {n}")).collect();
        let day = |t: i64| format_ts(t)[..10].to_string();
        let days = if day(from) == day(to) {
            day(from)
        } else {
            format!("{} to {}", day(from), day(to))
        };
        Some(format!(
            "  {head}: {} ({days}); show them with --all\n",
            kinds.join(", ")
        ))
    }

    /// The line of the events that are counted for their age.
    fn old_line(&self) -> Option<String> {
        self.line(&format!("older than {RECENT_DAYS} days"))
    }

    /// The line of the events of the last days that are over the cap of the list.
    fn more_line(&self) -> Option<String> {
        self.line(&format!(
            "and {} more of the last {RECENT_DAYS} days",
            self.count()
        ))
    }

    fn to_json(&self) -> Value {
        json!({"days": RECENT_DAYS, "count": self.count(), "by_kind": self.by_kind,
               "oldest": self.range.map(|r| format_ts(r.0)),
               "newest": self.range.map(|r| format_ts(r.1))})
    }
}

/// The creation time of a security event when the default text counts the event for its age:
/// the comment is older than [`RECENT_DAYS`] days at `now`. `None` (the event is listed) for a
/// younger event, for an event without a readable time, and at any age for the event of an
/// owner comment that somebody else edited: that comment stays void until the owner posts it
/// again (`SecurityEvent::voids_owner_comment`). Every other kind is the
/// record of a comment that was refused once and that nothing waits for. Pure.
pub fn old_event_time(x: &crate::events::SecurityEvent, now: i64) -> Option<i64> {
    parse_ts(&x.created_at).filter(|t| now - t > RECENT_SECS && !x.voids_owner_comment())
}

/// The events of `list` that the default text counts for their age. Pure.
pub fn old_events(list: &[crate::events::SecurityEvent], now: i64) -> OldEvents {
    let mut out = OldEvents::default();
    for x in list {
        if let Some(at) = old_event_time(x, now) {
            out.add(x.reason.as_str(), at);
        }
    }
    out
}

/// Of the events that are neither old nor of a gone agent (`rest`, in the order of the list):
/// the ones that the default text lists, and the count of the others. The text lists the
/// [`LIST_CAP`] newest events (by the time of the comment, then by its id), in the order of
/// `rest`. An event that is listed at any age (an owner comment that somebody else edited) and
/// an event without a readable time are always listed and do not count against the cap. Pure.
pub fn capped_events(
    rest: Vec<&crate::events::SecurityEvent>,
) -> (Vec<&crate::events::SecurityEvent>, OldEvents) {
    let time = |x: &crate::events::SecurityEvent| {
        parse_ts(&x.created_at).filter(|_| !x.voids_owner_comment())
    };
    let mut timed: Vec<(i64, u64)> = rest
        .iter()
        .filter_map(|x| Some((time(x)?, x.comment_id)))
        .collect();
    timed.sort_unstable_by(|a, b| b.cmp(a));
    // the oldest event that is still listed
    let Some(&last) = timed
        .get(LIST_CAP.saturating_sub(1))
        .filter(|_| timed.len() > LIST_CAP)
    else {
        return (rest, OldEvents::default());
    };
    let mut more = OldEvents::default();
    let mut listed = Vec::new();
    for x in rest {
        match time(x) {
            Some(at) if (at, x.comment_id) < last => more.add(x.reason.as_str(), at),
            _ => listed.push(x),
        }
    }
    (listed, more)
}

/// Where the default text of `status` puts a ticket ([`ticket_fold`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketFold {
    /// Always listed: the ticket has not ended, or `status` has a finding about it, or its age
    /// cannot be read.
    Listed,
    /// Ended in the last [`RECENT_DAYS`] days without a finding: listed up to [`LIST_CAP`].
    Recent,
    /// Ended more than [`RECENT_DAYS`] days ago: counted.
    Old,
}

/// Where the default text puts the ticket `t`. A ticket is [`TicketFold::Old`] when it is Done
/// or Dropped and its item on the board did not change for more than [`RECENT_DAYS`] days. A
/// ticket whose board Status the signed log does not support and a ticket that a late wait
/// names (`late`) stay listed at any age. A ticket merged without a passed verify stays listed
/// while it is young; an old one is counted, and the count line says how many
/// (the note never goes away, so it cannot keep a ticket in the list for ever). Pure.
pub fn ticket_fold(t: &TicketLine, late: &BTreeSet<&str>) -> TicketFold {
    let ended = t
        .status
        .as_deref()
        .and_then(Status::parse)
        .is_some_and(Status::ended);
    let finding = t.log_status.is_some()
        || t.agent_problem.is_some()
        || t.review_wait.is_some()
        || t.verified_waiting_since.is_some()
        || t.owner_wait_since.is_some()
        || t.archived_open
        || late.contains(t.key.as_str());
    match t.age {
        Some(age) if ended && !finding => {
            if age > RECENT_SECS {
                TicketFold::Old
            } else if t.merged_without_verify {
                TicketFold::Listed
            } else {
                TicketFold::Recent
            }
        }
        _ => TicketFold::Listed,
    }
}

/// What the default text of `status` counts and does not list. `--all` lists everything.
#[derive(Debug, Default)]
struct Folds {
    /// The agents that are gone.
    hidden: Hidden,
    /// False with `--all`: no security event and no ended ticket is counted for its age or
    /// for the cap of the list.
    by_age: bool,
}

/// What [`hidden_agents`] reads besides the agent rows.
pub struct HiddenInput<'a> {
    /// The agents that left as the log says ([`crate::ctx::World::left_as_logged`]).
    pub left: &'a BTreeSet<&'a str>,
    pub tickets: &'a [TicketLine],
    /// The trust problems of the board (`Trust::problems`).
    pub trust_problems: &'a [String],
    /// The agents that a late wait names.
    pub late: &'a BTreeSet<&'a str>,
    /// The age in seconds from which a heartbeat is dead.
    pub dead_after: i64,
}

/// The agents that are gone and need nothing from the owner: the default text counts them. An
/// agent is gone when it left as the log says (a signed left marker, and the State `left` or no
/// readable item) or when the owner rejected it. A left agent whose State was set back is not
/// gone. An agent that is gone stays in the list while one of these holds:
///
/// - a ticket that has not ended (not Done, not Dropped) names it as its agent
/// - its heartbeat is younger than the dead limit (something may still run under its name, or
///   it went only a moment ago)
/// - a late wait names it
/// - it is rejected and a trust problem names it
///
/// Pure.
pub fn hidden_agents(rows: &[AgentRow], inp: &HiddenInput<'_>) -> Hidden {
    let mut out = Hidden::default();
    for r in rows {
        let name = r.name.as_str();
        let left = inp.left.contains(name);
        if !left && !r.rejected {
            continue;
        }
        let holds_ticket = inp.tickets.iter().any(|t| {
            t.agent.as_deref() == Some(name)
                && !t
                    .status
                    .as_deref()
                    .and_then(Status::parse)
                    .is_some_and(Status::ended)
        });
        let fresh = r.heartbeat_age.is_some_and(|a| a < inp.dead_after);
        // the one trust problem of an agent that left as the log says is that it left
        let trust_problem = !left
            && inp
                .trust_problems
                .iter()
                .any(|p| crate::ctx::of_left_agent([name], p));
        if holds_ticket || fresh || inp.late.contains(name) || trust_problem {
            continue;
        }
        if left {
            out.left += 1;
        } else {
            out.rejected += 1;
        }
        out.names.insert(r.name.clone());
    }
    out
}

/// [`hidden_agents`] of this read.
fn hidden(snap: &Snapshot) -> Hidden {
    let late: BTreeSet<&str> = snap
        .late
        .waits
        .iter()
        .filter_map(|l| match &l.subject {
            crate::late::Subject::Agent { name, .. } => Some(name.as_str()),
            crate::late::Subject::Ticket { .. } => None,
        })
        .collect();
    let mut out = hidden_agents(
        &snap.rows,
        &HiddenInput {
            left: &gone(snap),
            tickets: &snap.tickets,
            trust_problems: &snap.world.trust.problems,
            late: &late,
            dead_after: crate::late::liveness::DEAD_INTERVALS * snap.ctx.hb_interval,
        },
    );
    for e in snap.world.reg.agents.values() {
        if !out.has(&e.name) {
            continue;
        }
        // the end of the last span (the first of marker and reject); an agent that was never
        // approved has no span, and its reject ended it
        let ended = e.spans.last().and_then(|s| s.to).or(match e.departure {
            Some(
                crate::registry::Departure::Left(at) | crate::registry::Departure::Rejected(at),
            ) => Some(at),
            _ => None,
        });
        if let Some(at) = ended {
            out.went.insert(e.name.clone(), at);
        }
    }
    out
}

/// The mark of an open ticket whose board item is archived.
fn archived_ticket_text(t: &TicketLine) -> String {
    format!(
        "the board item {} of this open ticket is archived: every write to it fails, and `tick` does not see the ticket. {}",
        t.item_id,
        crate::board::ARCHIVED_FIX
    )
}

/// One problem for each agent whose board item is archived and that did not leave and was not
/// rejected: its heartbeat and every other write to its item fail.
fn archived_agent_problems(snap: &Snapshot) -> Vec<Problem> {
    let gone = gone(snap);
    snap.rows
        .iter()
        .filter(|r| r.item_id.as_ref().is_some_and(|i| snap.archived.contains(i)))
        .filter(|r| {
            !(r.rejected || r.state.as_deref() == Some("left") || gone.contains(r.name.as_str()))
        })
        .map(|r| {
            Problem::new(
                "agent-item-archived",
                format!(
                    "agent {}: its board item {} is archived, so its heartbeat and every other write to the item fail. {}",
                    r.name,
                    r.item_id.as_ref().map_or("", |i| i.as_str()),
                    crate::board::ARCHIVED_FIX
                ),
            )
        })
        .collect()
}

/// The problems of the health check: what `status` already knows and marks, and nothing else.
/// No read of GitHub.
fn problems(snap: &Snapshot) -> Vec<Problem> {
    let cfg = &snap.ctx.cfg;
    let gone = gone(snap);
    let here: Vec<AgentRow> = snap
        .rows
        .iter()
        .filter(|r| !gone.contains(r.name.as_str()))
        .cloned()
        .collect();
    let mut out = agent_problems(&here, cfg.min_version.as_deref());
    // spec/board#option-limit: the options came with the board load
    let options = snap
        .ctx
        .board
        .has_field(Field::Agent)
        .map_or(0, |f| f.options.len());
    if let Some(w) = crate::rules::options::agent_options_warning(options) {
        out.push(Problem::new("agent-options-near-limit", w));
    }
    for p in &snap.world.trust.problems {
        if !of_gone(&gone, p) {
            out.push(Problem::new("trust-problem", format!("trust problem: {p}")));
        }
    }
    let in_registry = snap
        .foreign_list
        .iter()
        .filter(|f| {
            f.issue
                .rsplit_once('#')
                .is_some_and(|(repo, n)| n.parse().is_ok_and(|n| cfg.is_registry(repo, n)))
        })
        .count();
    if in_registry > 0 {
        out.push(Problem::new(
            "registry-foreign-comments",
            format!(
                "{in_registry} foreign comment(s) in the registry of {}: `crewboard status --verbose` lists them",
                cfg.main_repo()
            ),
        ));
    }
    let overdue = crate::ticket::owner_wait::labelled(&owner_overdue(snap), cfg.repos.len() == 1);
    if let Some(l) = crate::ticket::owner_wait::overdue_line(&overdue, snap.owner_wait_days) {
        out.push(Problem::new(
            "owner-answers-overdue",
            format!("{}: answer in a comment on the ticket", l.trim_end()),
        ));
    }
    out.extend(archived_agent_problems(snap));
    for t in snap.tickets.iter().filter(|t| t.archived_open) {
        out.push(Problem::new(
            "ticket-item-archived",
            format!("ticket {}: {}", t.key, archived_ticket_text(t)),
        ));
    }
    if let Some(w) = cfg.registry_warning() {
        out.push(Problem::new("registry-near-limit", w));
    }
    if let Some(what) = cfg.too_old() {
        out.push(Problem::new(
            "version-too-old",
            format!("{what}. Fix: {}", crate::config::version::TOO_OLD_FIX),
        ));
    }
    out
}

/// `status --check`: the same read as `status`, then only the problems, one line each, and a
/// refusal `status-check-failed` (exit 2) when there is one; else one `ok` line. A failed read
/// keeps its own error (exit 3 or 4), so a job can tell "GitHub is down" from "the crew is
/// unhealthy". With `json_out` the text is the full `status --json`, which has `problems`.
pub fn check(g: &Global, json_out: bool) -> (String, CbResult<()>) {
    // the exit code decides for a script: the feed comes from GitHub, never from the copy
    let read = read_snapshot(g, true).and_then(|snap| {
        let text = if json_out {
            Some(render_json(&snap, &read_extras(&snap)?, false))
        } else {
            None
        };
        Ok((snap, text))
    });
    let (snap, json_text) = match read {
        Ok(r) => r,
        Err(e) => return (String::new(), Err(e)),
    };
    let found = problems(&snap);
    let text = json_text.unwrap_or_else(|| {
        if found.is_empty() {
            format!(
                "ok: no problem on the board of {} ({} agent(s), {} ticket(s))\n",
                snap.ctx.cfg.initiative,
                snap.rows.len(),
                snap.tickets.len()
            )
        } else {
            found.iter().map(|p| format!("{}\n", p.text)).collect()
        }
    });
    if found.is_empty() {
        return (text, Ok(()));
    }
    (
        text,
        Err(crate::error::CbError::refused(
            crate::base::ids::STATUS_CHECK_FAILED,
            format!(
                "{} problem(s) on the board of {}; each line names the fix or the command that shows more",
                found.len(),
                snap.ctx.cfg.initiative
            ),
        )),
    )
}

/// What the text of `status` shows.
#[derive(Debug, Clone, Copy, Default)]
pub struct View {
    /// `--verbose`: list each foreign comment.
    pub verbose: bool,
    /// `--all`: list also the agents that are gone and every line about them, each old
    /// security event and each ticket that ended long ago.
    pub all: bool,
    /// `--full`: read the whole feed from GitHub, not the local copy.
    pub full: bool,
}

pub fn run(g: &Global, json_out: bool, view: View, queue: bool) -> CbResult<String> {
    let snap = read_snapshot(g, view.full)?;
    if queue && !json_out {
        return Ok(queue_text(&snap));
    }
    let extras = read_extras(&snap)?;
    Ok(if json_out {
        render_json(&snap, &extras, queue)
    } else {
        let folds = if view.all {
            Folds::default()
        } else {
            Folds {
                hidden: hidden(&snap),
                by_age: true,
            }
        };
        render_text(&snap, &extras, view.verbose, &folds)
    })
}

fn heading(ctx: &Ctx) -> String {
    format!(
        "initiative {} - project {} of {}\n\n",
        ctx.cfg.initiative, ctx.cfg.project_number, ctx.cfg.project_owner
    )
}

/// `--queue`: per agent the In Progress ticket and the Ready queue in order.
fn queue_text(snap: &Snapshot) -> String {
    let queues = super::queue::build(&snap.rows, &snap.trows);
    let unassigned = super::queue::unassigned_ready(&snap.trows);
    let imbalance = super::queue::imbalance_note(&queues);
    format!(
        "{}{}",
        heading(&snap.ctx),
        super::queue::render(
            &queues,
            &unassigned,
            imbalance.as_deref(),
            snap.ctx.board.has_field(Field::Order).is_some()
        )
    )
}

fn agents_json(rows: &[AgentRow]) -> Vec<Value> {
    rows.iter()
        .map(|r| {
            json!({"name": r.name, "approved": r.approved, "rejected": r.rejected, "trusted": r.trusted, "role": r.role,
                   "state": r.state, "heartbeat": r.heartbeat, "heartbeat_age_s": r.heartbeat_age,
                   "liveness": r.liveness, "in_progress": r.busy,
                   "wake_failing": r.wake_failing.map(|w| w.to_json()),
                   "runtime": r.runtime, "host": r.host, "item_id": r.item_id, "login": r.login,
                   "tags": declared_tags(r), "tier": tier_of(r), "capabilities": r.capabilities,
                   "crewboard_version": version_of(r),
                   "toolchain_unreachable": toolchain_unreachable(r)})
        })
        .collect()
}

fn tickets_json(tickets: &[TicketLine], verify_limit: i64) -> Vec<Value> {
    tickets
        .iter()
        .map(|t| {
            json!({"ticket": t.key, "item_id": t.item_id, "status": t.status,
        "agent": t.agent, "order": t.order, "age_s": t.age, "agent_problem": t.agent_problem,
        "merged_without_verify": t.merged_without_verify, "log_status": t.log_status,
        "review_wait_s": t.review_wait.map(|w| w.waited),
        "review_done_at": t.review_wait.map(|w| format_ts(w.since)),
        "verified_waiting_since": t.verified_waiting_since.map(format_ts),
        "owner_wait_since": t.owner_wait_since.map(format_ts),
        "waiting_for_verify": t.verified_waiting_since.is_none()
            && t.review_wait.is_some_and(|w| w.is_over(verify_limit))})
        })
        .collect()
}

fn security_json(list: &[crate::events::SecurityEvent]) -> Vec<Value> {
    list.iter()
        .map(|s| {
            json!({
        "kind": s.reason.as_str(), "url": s.url, "claimed_from": s.claimed_from,
        "issue": format!("{}#{}", s.repo, s.issue), "comment_id": s.comment_id,
        "author": s.author, "created_at": s.created_at, "detail": s.detail})
        })
        .collect()
}

fn render_json(snap: &Snapshot, ex: &Extras, queue: bool) -> String {
    let Snapshot {
        ctx,
        world,
        rows,
        tickets,
        late,
        now,
        ..
    } = snap;
    let queue_json = queue.then(|| {
        let queues = super::queue::build(rows, &snap.trows);
        let unassigned = super::queue::unassigned_ready(&snap.trows);
        let imbalance = super::queue::imbalance_note(&queues);
        let mut q = super::queue::to_json(&queues, &unassigned, imbalance.as_deref());
        q["board_has_order_field"] = json!(ctx.board.has_field(Field::Order).is_some());
        q
    });
    let verify_limit = late.expect.verify;
    let mut out = json!({
        "initiative": ctx.cfg.initiative,
        "project": ctx.cfg.project_number,
        "board_config_differs": snap.board_diff.as_ref().and_then(|d| d.as_ref().ok()).map(Option::is_some),
        "heartbeat_interval_s": ctx.hb_interval,
        "agents": agents_json(rows),
        "gone_agents": hidden(snap).to_json(),
        "tickets": tickets_json(tickets, verify_limit),
        "owner_answers_overdue": {"days": snap.owner_wait_days, "note": snap.owner_wait_note,
            "tickets": owner_overdue(snap).iter().map(|(t, d)| json!({"ticket": t, "days": d})).collect::<Vec<_>>()},
        "status_log_mismatches": log_mismatches(tickets).iter().map(|(k, b, l)| json!({
            "ticket": k, "board_status": b, "log_status": l})).collect::<Vec<_>>(),
        "late": late.waits.iter().map(|l| l.to_json(&late.expect, late.coordinator_late, *now)).collect::<Vec<_>>(),
        "late_github_reads": late.reads,
        "ready_warnings": ready_warnings(rows, tickets),
        "multiple_in_progress": ex.many.iter().map(|(a, k)| json!({"agent": a, "tickets": k})).collect::<Vec<_>>(),
        "pull_requests": ex.pr_entries.iter().filter_map(|(k, s, v)| v.as_ref().map(|v| super::pr_state::to_json(k, s, v))).collect::<Vec<_>>(),
        "items_known_by_id_missing_from_listing": snap.missing,
        "items_listed": snap.listed,
        "agent_options": {"count": ex.agent_options, "limit": crate::rules::options::OPTION_LIMIT,
                          "warning": ex.option_warning},
        "unreadable_item_ids": world.unreadable,
        "foreign_comments": snap.foreign_list.len(),
        "security_event_count": snap.security_list.len(),
        "security_event_list": security_json(&snap.security_list),
        "old_security_events": old_events(&snap.security_list, *now).to_json(),
        "foreign_comment_list": snap.foreign_list.iter().map(ForeignComment::to_json).collect::<Vec<_>>(),
        "comments_scanned": snap.comments.len(),
        "feed": snap.feed.to_json(),
        "trust_problems": world.trust.problems,
        "registry_notes": world.reg.notes,
        "registry": registry_json(&snap.ctx.cfg),
        "crewboard_version": crate::config::version::BINARY,
        "min_version": ctx.cfg.min_version,
        "problems": problems(snap).iter().map(Problem::to_json).collect::<Vec<_>>(),
        "maintainers": maintainers_json(&snap.ctx.cfg.maintainers()),
        "rate_limit": {"core": {"remaining": ex.core.remaining, "limit": ex.core.limit},
                       "graphql": {"remaining": ex.gql.remaining, "limit": ex.gql.limit}},
    });
    if let Some(q) = queue_json {
        out["queue"] = q;
    }
    out.to_string() + "\n"
}

/// The first lines of the text output: the board, then the identity and config notes.
fn header_text(snap: &Snapshot, hidden: &Hidden) -> String {
    let ctx = &snap.ctx;
    let all = snap.rows.len();
    let count = if hidden.names.is_empty() {
        all.to_string()
    } else {
        format!("{} of {all}", all - hidden.names.len())
    };
    let mut s = format!(
        "initiative {} - project {} of {}\n\nagents ({count}):\n",
        ctx.cfg.initiative, ctx.cfg.project_number, ctx.cfg.project_owner,
    );
    if ctx.cfg.insecure_one_account {
        s.insert_str(
            s.find('\n').map_or(0, |i| i + 1),
            "identity: ONE ACCOUNT (insecure)\n",
        );
    }
    if let Some(line) = maintainers_line(&ctx.cfg.maintainers()) {
        s.insert_str(s.find('\n').map_or(0, |i| i + 1), &format!("{line}\n"));
    }
    match &snap.board_diff {
        Some(Ok(Some(line))) => {
            s.insert_str(s.find('\n').map_or(0, |i| i + 1), &format!("{line}\n"))
        }
        Some(Err(note)) => s.insert_str(s.find('\n').map_or(0, |i| i + 1), note),
        _ => {}
    }
    s
}

/// The line of the maintainer group (spec/security-details#maintainers): why the list does not count, or the
/// logins that count besides the root owner. `None` for the root owner alone, as on a board
/// without the list.
fn maintainers_line(g: &crate::config::Group) -> Option<String> {
    if !g.has_others() {
        return None;
    }
    let active: Vec<&str> = g.active(now_epoch()).map(|m| m.login.as_str()).collect();
    let mut line = format!("maintainers: {} (root owner)", g.root());
    for l in active {
        line.push_str(&format!(", {l}"));
    }
    let removed: Vec<String> = g
        .removed(now_epoch())
        .map(|m| format!("{} (until {})", m.login, format_ts(m.until.unwrap_or(0))))
        .collect();
    if !removed.is_empty() {
        line.push_str(&format!("; removed: {}", removed.join(", ")));
    }
    Some(line)
}

/// `maintainers` of the JSON output: the root owner, the open stretches and the ended ones.
fn maintainers_json(g: &crate::config::Group) -> Value {
    json!({
        "root": g.root(),
        "active": g.active(now_epoch()).map(|m| json!({"login": m.login, "id": m.id, "since": format_ts(m.since)})).collect::<Vec<_>>(),
        "removed": g.removed(now_epoch()).map(|m| json!({"login": m.login, "until": m.until.map(format_ts)})).collect::<Vec<_>>(),
    })
}

fn agents_text(snap: &Snapshot, hidden: &Hidden, s: &mut String) {
    let interval = snap.ctx.hb_interval;
    let gone = gone(snap);
    for r in snap.rows.iter().filter(|r| !hidden.has(&r.name)) {
        // an agent that left as the log says is `left`, not UNTRUSTED: nothing is wrong with it
        let trust = if gone.contains(r.name.as_str()) {
            "left"
        } else {
            trust_word(r)
        };
        s.push_str(&format!(
            "  {:<22} {:<9} role={:<11} state={:<9} {}liveness={:<6} heartbeat={}{}  crewboard={}  tags={}  login={}\n",
            r.name,
            trust,
            r.role.as_deref().unwrap_or("-"),
            r.state.as_deref().unwrap_or("?"),
            busy_text(r),
            r.liveness,
            r.heartbeat.as_deref().unwrap_or("none"),
            r.heartbeat_age
                .map(|a| format!(" ({a}s ago)"))
                .unwrap_or_default(),
            version_of(r).as_deref().unwrap_or("?"),
            tags_text(r),
            r.login.as_deref().unwrap_or("-")
        ));
        if let Some(w) = r.wake_failing.filter(|_| r.liveness == "failing") {
            s.push_str(&format!(
                "    note: {} (its scheduled wakes fail: read wake.log on its host and repair the runtime)\n",
                w.text()
            ));
        }
        if toolchain_unreachable(r) {
            s.push_str("    note: toolchain unreachable at the last `start` (the agent cannot run the build tools of the repo); do not assign build tickets to it\n");
        }
    }
    if let Some(line) = hidden.line() {
        s.push_str(&line);
    }
    s.push_str(&format!(
        "\n(heartbeat interval {interval} s: late after {} s, dead after {} s)\n",
        crate::late::liveness::LATE_INTERVALS * interval,
        crate::late::liveness::DEAD_INTERVALS * interval
    ));
}

/// The text after a Review ticket: a verified one waits for its merge, the others for `verify`.
fn review_text(t: &TicketLine, verify_limit: i64, now: i64) -> String {
    if let Some(since) = t.verified_waiting_since {
        return format!(
            "  verified, waiting for merge since {} ({})",
            format_ts(since),
            fmt_age((now - since).max(0))
        );
    }
    t.review_wait
        .map(|w| w.text(verify_limit))
        .unwrap_or_default()
}

/// `Done <n>, Dropped <n>` of `list`. A Status with tickets that were merged without a passed
/// verify says how many.
fn ended_counts(list: &[&TicketLine]) -> String {
    let part = |st: Status| {
        let of: Vec<_> = list.iter().filter(|t| st.is(t.status.as_deref())).collect();
        let unverified = of.iter().filter(|t| t.merged_without_verify).count();
        let note = if unverified > 0 {
            format!(
                " ({unverified} {})",
                super::tickets::merged_unverified::MARKER
            )
        } else {
            String::new()
        };
        format!("{} {}{note}", st.name(), of.len())
    };
    format!("{}, {}", part(Status::Done), part(Status::Dropped))
}

/// The line after the ticket rows: the ended tickets that the text counts for their age.
fn old_ended_line(old: &[&TicketLine]) -> Option<String> {
    (!old.is_empty()).then(|| {
        format!(
            "  ended more than {RECENT_DAYS} days ago: {}; show them with --all\n",
            ended_counts(old)
        )
    })
}

/// The line of the tickets that ended in the last days and are over the cap of the list.
fn more_ended_line(more: &[&TicketLine]) -> Option<String> {
    (!more.is_empty()).then(|| {
        format!(
            "  and {} more that ended in the last {RECENT_DAYS} days: {}; show them with --all\n",
            more.len(),
            ended_counts(more)
        )
    })
}

/// The tickets of the default text: the ones that are listed (in the order of `tickets`), the
/// ended tickets of the last days over the cap, and the ones that ended long ago. Of the
/// [`TicketFold::Recent`] tickets the [`LIST_CAP`] with the latest change are listed. Pure.
pub fn folded_tickets<'a>(
    tickets: &'a [TicketLine],
    late: &BTreeSet<&str>,
) -> (
    Vec<&'a TicketLine>,
    Vec<&'a TicketLine>,
    Vec<&'a TicketLine>,
) {
    let mut recent: Vec<(i64, &str)> = tickets
        .iter()
        .filter(|t| ticket_fold(t, late) == TicketFold::Recent)
        .map(|t| (t.age.unwrap_or(0), t.key.as_str()))
        .collect();
    recent.sort_unstable();
    let kept: BTreeSet<&str> = recent.iter().take(LIST_CAP).map(|(_, k)| *k).collect();
    let (mut shown, mut more, mut old) = (Vec::new(), Vec::new(), Vec::new());
    for t in tickets {
        match ticket_fold(t, late) {
            TicketFold::Old => old.push(t),
            TicketFold::Recent if !kept.contains(t.key.as_str()) => more.push(t),
            _ => shown.push(t),
        }
    }
    (shown, more, old)
}

fn tickets_text(snap: &Snapshot, ex: &Extras, by_age: bool, s: &mut String) {
    let verify_limit = snap.late.expect.verify;
    let late: BTreeSet<&str> = snap
        .late
        .waits
        .iter()
        .filter_map(|l| match &l.subject {
            crate::late::Subject::Ticket { key, .. } => Some(key.as_str()),
            crate::late::Subject::Agent { .. } => None,
        })
        .collect();
    // An ended ticket that did not change for long is counted, and so is an ended ticket of
    // the last days over the cap.
    let (shown, more, old) = if by_age {
        folded_tickets(&snap.tickets, &late)
    } else {
        (snap.tickets.iter().collect(), Vec::new(), Vec::new())
    };
    let all = snap.tickets.len();
    let count = if shown.len() == all {
        all.to_string()
    } else {
        format!("{} of {all}", shown.len())
    };
    s.push_str(&format!("\ntickets ({count}):\n"));
    for t in shown {
        s.push_str(&format!(
            "  {:<34} {:<12} {:<22} {:<3} age {:<5}{}\n",
            t.key,
            t.status.as_deref().unwrap_or("?"),
            t.agent.as_deref().unwrap_or("-"),
            t.order.map_or("-".to_string(), |o| o.to_string()),
            t.age.map_or("?".to_string(), fmt_age),
            t.agent_problem
                .as_ref()
                .map(|p| format!("  [agent is {p}]"))
                .unwrap_or_default()
                + &review_text(t, verify_limit, snap.now)
        ));
        if t.merged_without_verify {
            s.push_str(&format!(
                "    ! {}\n",
                super::tickets::merged_unverified::MARKER
            ));
        }
        if t.archived_open {
            s.push_str(&format!("    ! {}\n", archived_ticket_text(t)));
        }
    }
    for line in [more_ended_line(&more), old_ended_line(&old)]
        .into_iter()
        .flatten()
    {
        s.push_str(&line);
    }
    // The board Status against the signed log. Done without proof is detected here, not
    // prevented: a holder of the agent token can write the field.
    let mismatches = log_mismatches(&snap.tickets);
    s.push_str(&format!(
        "board against signed log: {} mismatch(es) (a Status that no signed message supports; a Done without proof is detected, not prevented)\n",
        mismatches.len()
    ));
    for (key, board, log) in &mismatches {
        s.push_str(&format!(
            "  ! {key}: board Status is {board}, the signed log shows {log}\n"
        ));
    }
    // A warning only: the owner's queue, no Status change and no write.
    let one_repo = snap.ctx.cfg.repos.len() == 1;
    let overdue = crate::ticket::owner_wait::labelled(&owner_overdue(snap), one_repo);
    if let Some(l) = crate::ticket::owner_wait::overdue_line(&overdue, snap.owner_wait_days) {
        s.push_str(&format!("! {l}"));
    }
    if let Some(why) = &snap.owner_wait_note {
        s.push_str(&format!(
            "! owner_wait_days: {} could not be used ({why}); the overdue owner answers use {} days. Fix: correct {} on the default branch\n",
            snap.ctx.cfg.authority, snap.owner_wait_days, snap.ctx.cfg.authority
        ));
    }
    for w in ready_warnings(&snap.rows, &snap.tickets) {
        s.push_str(&format!("! {w}\n"));
    }
    for (agent, keys) in &ex.many {
        s.push_str(&format!(
            "! {agent} has {} tickets In Progress: {} (one per agent: park or finish all but one)\n",
            keys.len(),
            keys.join(", ")
        ));
    }
}

fn late_text(snap: &Snapshot, s: &mut String) {
    let late = &snap.late;
    s.push_str(&format!(
        "late: {} ({} GitHub read(s) for them)\n",
        late.waits.len(),
        late.reads
    ));
    for l in &late.waits {
        s.push_str(&l.status_line(&late.expect, late.coordinator_late, snap.now));
    }
}

/// The text of a list of item ids: the ids that no hidden agent owns through `shape`, then the
/// count of the others. Empty for an empty list.
fn ids_text(
    ids: &[crate::base::ItemId],
    of_hidden: &BTreeSet<&crate::base::ItemId>,
    shape: impl Fn(String) -> String,
) -> String {
    let shown: Vec<&str> = ids
        .iter()
        .filter(|i| !of_hidden.contains(i))
        .map(|i| i.as_str())
        .collect();
    let folded = ids.len() - shown.len();
    let mut s = if shown.is_empty() {
        String::new()
    } else {
        shape(shown.join(", "))
    };
    if folded > 0 {
        s.push_str(&format!(
            " ({}{folded} of gone agents; show them with --all)",
            if shown.is_empty() { "" } else { "and " }
        ));
    }
    s
}

/// The findings of the feed and the board: missing items, foreign comments, security events.
fn findings_text(snap: &Snapshot, verbose: bool, folds: &Folds, s: &mut String) {
    let hidden = &folds.hidden;
    // the item ids of the agents that the text does not list: counted, not listed
    let of_hidden: BTreeSet<&crate::base::ItemId> = snap
        .rows
        .iter()
        .filter(|r| hidden.has(&r.name))
        .filter_map(|r| r.item_id.as_ref())
        .collect();
    let missing = &snap.missing;
    s.push_str(&format!(
        "\nitems known by id but missing from the item listing: {}{}\n(listing returned {} items; the listing is eventually consistent)\n",
        missing.len(),
        ids_text(missing, &of_hidden, |ids| format!(" [{ids}]")),
        snap.listed
    ));
    if !snap.archived.is_empty() {
        s.push_str(&format!(
            "archived agent items (not in the listing, read by id): {}{}\n",
            snap.archived.len(),
            ids_text(&snap.archived, &of_hidden, |ids| format!(" [{ids}]")),
        ));
        for p in archived_agent_problems(snap) {
            s.push_str(&format!("  ! {}\n", p.text));
        }
    }
    // A command that stopped half way (reassign, assign) can leave a Backlog ticket that still
    // names an agent. No agent works on it; `assign` overwrites the Agent.
    let half: Vec<String> = snap
        .trows
        .iter()
        .filter(|r| r.in_status(Status::Backlog))
        .filter_map(|r| r.agent.as_ref().map(|a| format!("{} ({a})", r.key())))
        .collect();
    if !half.is_empty() {
        s.push_str(&format!(
            "tickets in Backlog that still name an agent (a command stopped half way): {}\n  fix: crewboard assign <ticket> --to <agent>; the coordinator also clears it when the agent is dead or stopped\n",
            half.join(", ")
        ));
    }
    if !snap.world.unreadable.is_empty() {
        s.push_str(&format!(
            "item ids that cannot be read at all:{}\n",
            ids_text(&snap.world.unreadable, &of_hidden, |ids| format!(" {ids}"))
        ));
    }
    let foreign = snap.foreign_list.len();
    s.push_str(&format!(
        "foreign comments: {foreign} (of {} comments scanned)\n",
        snap.comments.len()
    ));
    s.push_str(&snap.feed.line());
    s.push_str(&format!(
        "security events: {} (comments that claim to be crew messages but are not valid; selftest forgeries excluded)\n",
        snap.security_list.len()
    ));
    // An old event is counted by kind. Each event is in one count line at most: the age goes
    // first. Of the others, an `unknown-sender` event from before its agent went says only
    // that the agent is gone: counted. Of the rest the newest are listed, and the others are
    // counted by kind after the list.
    let mut old = OldEvents::default();
    let mut rest = Vec::new();
    for x in &snap.security_list {
        match old_event_time(x, snap.now).filter(|_| folds.by_age) {
            Some(at) => old.add(x.reason.as_str(), at),
            None => rest.push(x),
        }
    }
    if let Some(line) = old.old_line() {
        s.push_str(&line);
    }
    let (folded, listed): (Vec<_>, Vec<_>) = rest.into_iter().partition(|x| hidden.folds(x));
    if !folded.is_empty() {
        s.push_str(&format!(
            "  unknown-sender of gone agents, from before they went: {}; show them with --all\n",
            folded.len()
        ));
    }
    let (listed, more) = if folds.by_age {
        capped_events(listed)
    } else {
        (listed, OldEvents::default())
    };
    for x in listed {
        s.push_str(&format!(
            "  {} {}#{} comment {} by {} claiming from={} at {}\n    {}\n",
            x.reason.as_str(),
            x.repo,
            x.issue,
            x.comment_id,
            x.author,
            x.claimed_from.as_deref().unwrap_or("(unreadable)"),
            x.created_at,
            x.url
        ));
    }
    if let Some(line) = more.more_line() {
        s.push_str(&line);
    }
    if verbose {
        for f in &snap.foreign_list {
            s.push_str(&format!(
                "  {} comment {} by {} at {}: {}\n    {}\n",
                f.issue, f.comment_id, f.author, f.created_at, f.reason, f.url
            ));
        }
    } else if foreign > 0 {
        s.push_str("  (run `crewboard status --verbose` to list them)\n");
    }
}

/// The registry chain of this read (spec/board#registry-chain): the issues, the comment count of
/// the current one against the limit of GitHub, and the warning near the limit.
fn registry_json(cfg: &crate::config::BoardConfig) -> serde_json::Value {
    let chain = cfg.registry_chain.get();
    let cur = chain.as_ref().and_then(|c| c.current());
    json!({
        "issues": chain.as_ref().map_or_else(|| vec![cfg.registry_issue], |c| c.issues()),
        "current": cfg.registry_shown(),
        "comments": cur.map(|l| l.comments),
        "limit": chain.as_ref().map(|c| c.limits.full),
        "warning": cfg.registry_warning(),
    })
}

fn render_text(snap: &Snapshot, ex: &Extras, verbose: bool, folds: &Folds) -> String {
    let hidden = &folds.hidden;
    let mut s = header_text(snap, hidden);
    agents_text(snap, hidden, &mut s);
    if let Some(w) = &ex.option_warning {
        s.push_str(&format!("! {w}\n"));
    }
    tickets_text(snap, ex, folds.by_age, &mut s);
    late_text(snap, &mut s);
    s.push_str(&super::pr_state::render_block(&ex.pr_entries));
    findings_text(snap, verbose, folds, &mut s);
    let gone = gone(snap);
    for p in snap
        .world
        .trust
        .problems
        .iter()
        .filter(|p| !of_gone(&gone, p))
    {
        s.push_str(&format!("trust problem: {p}\n"));
    }
    // a note that starts with the name of an agent is about its item (`ctx::load_world`)
    let (folded, notes): (Vec<_>, Vec<_>) = snap
        .world
        .reg
        .notes
        .iter()
        .partition(|n| crate::ctx::of_left_agent(&hidden.names, n));
    for n in notes {
        s.push_str(&format!("registry note: {n}\n"));
    }
    if !folded.is_empty() {
        s.push_str(&format!(
            "registry notes of gone agents: {}; show them with --all\n",
            folded.len()
        ));
    }
    if let Some(w) = snap.ctx.cfg.registry_warning() {
        s.push_str(&format!("! {w}\n"));
    }
    s.push_str(&format!(
        "rate limit: REST {}/{} left, GraphQL {}/{} left\n",
        ex.core.remaining, ex.core.limit, ex.gql.remaining, ex.gql.limit
    ));
    s
}

/// The trust column of the text output. `/crew reject` marks the agent rejected in the
/// registry and leaves the item State as it is, so the State column alone cannot show it.
fn trust_word(r: &AgentRow) -> &'static str {
    if r.rejected {
        "REJECTED"
    } else if r.trusted {
        "trusted"
    } else if r.approved {
        "UNTRUSTED"
    } else {
        "pending"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::ItemId;

    #[test]
    fn a_late_or_dead_agent_marks_the_tickets_a_reassign_returns_also_for_the_legacy_status() {
        for status in ["Ready", "In Progress", "Blocked", "Needs Human"] {
            for word in ["late", "dead"] {
                assert_eq!(
                    agent_problem(word.into(), Some(status)).as_deref(),
                    Some(word),
                    "{status} {word}"
                );
            }
        }
        assert_eq!(agent_problem("alive".into(), Some("Blocked")), None);
        for status in ["Review", "Done", "Backlog"] {
            assert_eq!(agent_problem("dead".into(), Some(status)), None, "{status}");
        }
        assert_eq!(agent_problem("dead".into(), None), None);
    }

    #[test]
    fn missing_from_listing_finds_the_absent_ids_and_only_those() {
        let ids = |v: &[&str]| v.iter().map(|s| ItemId::from(*s)).collect::<Vec<_>>();
        let known = ids(&["a", "b", "c"]);
        let listed = ids(&["a", "c", "zzz"]);
        assert_eq!(missing_from_listing(&known, &listed), ids(&["b"]));
        // control: everything listed means nothing missing
        assert!(missing_from_listing(&known, &known).is_empty());
        // an empty listing misses everything (the check can fire)
        assert_eq!(missing_from_listing(&known, &[]).len(), 3);
    }

    fn row(cap: Option<&str>) -> AgentRow {
        AgentRow {
            name: "a@x".into(),
            approved: true,
            rejected: false,
            trusted: true,
            role: Some("dev".into()),
            state: Some("active".into()),
            heartbeat: None,
            heartbeat_age: None,
            runtime: None,
            host: None,
            item_id: None,
            login: None,
            capabilities: cap.map(str::to_string),
            liveness: "alive".into(),
            wake_failing: None,
            busy: Vec::new(),
        }
    }

    fn line(key: &str, status: &str, agent: Option<&str>) -> TicketLine {
        TicketLine {
            key: key.into(),
            item_id: format!("PVTI_{key}").into(),
            status: Some(status.into()),
            agent: agent.map(str::to_string),
            order: None,
            age: None,
            agent_problem: None,
            merged_without_verify: false,
            review_wait: None,
            verified_waiting_since: None,
            log_status: None,
            owner_wait_since: None,
            issue_closed: false,
            archived_open: false,
        }
    }

    #[test]
    fn status_warns_of_ready_tickets_of_a_paused_agent_and_of_a_ready_ticket_without_agent() {
        let mut paused = row(None);
        paused.state = Some("paused".into());
        let tickets = [
            line("o/r#1", "Ready", Some("a@x")),
            line("o/r#2", "In Progress", Some("a@x")),
            line("o/r#3", "Ready", None),
            line("o/r#4", "Backlog", None),
        ];
        let w = ready_warnings(&[paused], &tickets);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("a@x is paused and holds 1 Ready ticket(s): o/r#1"));
        assert!(w[1].contains("o/r#3 is Ready without an Agent"), "{}", w[1]);
        // control: an active agent and a Ready ticket with an agent give no warning
        assert!(ready_warnings(&[row(None)], &tickets[..2]).is_empty());
    }

    #[test]
    fn status_shows_the_declared_tags_and_tier_but_not_the_facts() {
        let r = row(Some(
            "x86-builds e2e tier:high arch:x86_64 os:macos-15 tool:cargo",
        ));
        assert_eq!(declared_tags(&r), ["e2e", "x86-builds"]);
        assert_eq!(tier_of(&r).as_deref(), Some("high"));
        assert_eq!(tags_text(&r), "e2e,x86-builds tier:high");
        // control: an agent with only facts, or no field at all, shows `-`
        assert_eq!(tags_text(&row(Some("arch:arm64 os:macos-15"))), "-");
        assert_eq!(tags_text(&row(None)), "-");
        assert_eq!(tags_text(&row(Some("tier:low"))), "tier:low");
    }

    #[test]
    fn busy_is_derived_from_the_in_progress_tickets_of_the_agent() {
        let t = |n: u64, status: &str, agent: &str| crate::ticket::TicketRow {
            repo: "a/b".into(),
            issue: n,
            item_id: format!("PVTI_{n}").into(),
            status: Some(status.into()),
            agent: Some(agent.into()),
            order: None,
            updated: None,
        };
        let rows = vec![
            t(1, "In Progress", "a@x"),
            t(2, "Ready", "a@x"),
            t(3, "In Progress", "b@x"),
            t(4, "Blocked", "a@x"),
        ];
        assert_eq!(in_progress_keys(&rows, "a@x"), vec!["a/b#1".to_string()]);
        // control: an agent without an In Progress ticket is not busy
        assert!(in_progress_keys(&rows, "c@x").is_empty());
        let busy = AgentRow {
            busy: in_progress_keys(&rows, "a@x"),
            ..row(None)
        };
        assert_eq!(busy_text(&busy), "busy a/b#1  ");
        assert_eq!(busy_text(&row(None)), "");
    }

    #[test]
    fn status_shows_a_rejected_agent_as_rejected() {
        // `/crew reject` marks the agent rejected in the registry; the item State stays.
        let rejected = AgentRow {
            approved: false,
            rejected: true,
            trusted: false,
            ..row(None)
        };
        assert_eq!(trust_word(&rejected), "REJECTED");
        // control: a pending join, an approved agent and an untrusted approved agent
        let pending = AgentRow {
            approved: false,
            trusted: false,
            ..row(None)
        };
        assert_eq!(trust_word(&pending), "pending");
        assert_eq!(trust_word(&row(None)), "trusted");
        let untrusted = AgentRow {
            trusted: false,
            ..row(None)
        };
        assert_eq!(trust_word(&untrusted), "UNTRUSTED");
    }

    #[test]
    fn the_health_check_names_a_failing_agent_with_its_line() {
        let w = crate::late::wake_marker::parse(
            "wake failing: 4 in a row since 2026-12-17T12:59:39Z, last 2026-12-17T13:40:00Z exit 2",
        );
        let failing = AgentRow {
            name: "f@x".into(),
            liveness: "failing".into(),
            wake_failing: w,
            heartbeat_age: Some(1200),
            ..row(None)
        };
        let found = agent_problems(&[failing], None);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, "agent-wake-failing");
        assert!(
            found[0].text.starts_with(
                "agent f@x is failing (wake failing: 4 in a row since 2026-12-17T12:59:39Z, last 2026-12-17T13:40:00Z exit 2; last heartbeat"
            ) && found[0].text.contains("wake.log"),
            "{}",
            found[0].text
        );
    }

    #[test]
    fn the_health_check_names_a_late_a_dead_and_an_untrusted_agent_and_no_other() {
        let with = |name: &str, liveness: &str, trusted: bool| AgentRow {
            name: name.into(),
            liveness: liveness.into(),
            trusted,
            heartbeat_age: Some(7200),
            ..row(None)
        };
        let rows = [
            with("ok@x", "alive", true),
            with("late@x", "late", true),
            with("dead@x", "dead", true),
            with("stopped@x", "-", true),
            with("odd@x", "alive", false),
        ];
        let found = agent_problems(&rows, None);
        let kinds: Vec<&str> = found.iter().map(|p| p.kind).collect();
        assert_eq!(kinds, ["agent-late", "agent-dead", "agent-untrusted"]);
        assert!(
            found[0]
                .text
                .contains("late@x is late (last heartbeat 2h ago)"),
            "{}",
            found[0].text
        );
        assert!(
            found[1]
                .text
                .contains("crewboard stop --agent dead@x --force"),
            "{}",
            found[1].text
        );
        assert!(found[2].text.contains("odd@x"), "{}", found[2].text);
        // control: a pending and a rejected agent are not UNTRUSTED, and a healthy crew is empty
        let pending = AgentRow {
            approved: false,
            trusted: false,
            ..row(None)
        };
        let rejected = AgentRow {
            rejected: true,
            ..pending.clone()
        };
        assert!(agent_problems(&[pending, rejected, row(None)], Some("9.0.0")).is_empty());

        // an agent whose last start ran a version below the minimum: the line names the update,
        // and no line tells the owner to start a dead one again
        let old = |liveness: &str| AgentRow {
            name: "old@x".into(),
            liveness: liveness.into(),
            ..row(Some("arch:arm64 crewboard:0.25.0"))
        };
        for liveness in ["alive", "late", "dead"] {
            let found = agent_problems(&[old(liveness)], Some("0.26.0"));
            assert_eq!(found.len(), 1, "{liveness}: {found:?}");
            assert_eq!(found[0].kind, "agent-version-too-old");
            assert!(
                found[0]
                    .text
                    .contains("old@x runs crewboard 0.25.0, below min_version 0.26.0")
                    && found[0].text.contains("crewboard update"),
                "{}",
                found[0].text
            );
        }
        // control: a version that meets the minimum, no minimum, and an agent that does not run
        assert_eq!(
            agent_problems(&[old("dead")], Some("0.25.0"))[0].kind,
            "agent-dead"
        );
        assert!(agent_problems(&[old("alive")], None).is_empty());
        assert!(agent_problems(&[old("-")], Some("0.26.0")).is_empty());
        // an agent with an unreachable toolchain
        let broken = AgentRow {
            name: "tools@x".into(),
            ..row(Some("arch:arm64 toolchain:unreachable"))
        };
        let found = agent_problems(&[broken], None);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, "agent-toolchain-unreachable");
    }

    #[test]
    fn an_agent_that_is_gone_is_hidden_only_when_nothing_about_it_is_open() {
        let dead_after = 3000;
        let gone_row = |name: &str, rejected: bool| AgentRow {
            name: name.into(),
            approved: !rejected,
            rejected,
            trusted: false,
            state: Some(if rejected { "active" } else { "left" }.into()),
            heartbeat_age: Some(dead_after),
            liveness: "-".into(),
            ..row(None)
        };
        let names = |h: &Hidden| h.names.iter().cloned().collect::<Vec<_>>().join(",");
        let left: BTreeSet<&str> = ["left@x", "left-ticket@x", "left-late@x"].into();
        let none = BTreeSet::new();
        let rows = [
            row(None), // a@x: a trusted agent of the crew
            gone_row("left@x", false),
            gone_row("rej@x", true),
            // the left marker is there, but the State was set back: not in `left`
            AgentRow {
                state: Some("active".into()),
                ..gone_row("back@x", false)
            },
            // a join that waits for the owner
            AgentRow {
                approved: false,
                trusted: false,
                name: "pending@x".into(),
                ..row(None)
            },
            gone_row("left-ticket@x", false),
            gone_row("rej-ticket@x", true),
            AgentRow {
                heartbeat_age: Some(dead_after - 1),
                ..gone_row("rej-fresh@x", true)
            },
            gone_row("left-late@x", false),
            gone_row("rej-trust@x", true),
            // an ended ticket and no heartbeat at all hide nothing
            AgentRow {
                heartbeat_age: None,
                ..gone_row("rej-done@x", true)
            },
        ];
        let tickets = [
            line("o/r#1", "Backlog", Some("left-ticket@x")),
            line("o/r#2", "Review", Some("rej-ticket@x")),
            line("o/r#3", "Done", Some("rej-done@x")),
            line("o/r#4", "Dropped", Some("left@x")),
            line("o/r#5", "Ready", Some("a@x")),
        ];
        let problems = vec![
            "left@x: the registry log ended this agent (left marker); an item State cannot undo it"
                .to_string(),
            "rej-trust@x: something".to_string(),
            // the name must match whole
            "rej@xy: something".to_string(),
        ];
        let late: BTreeSet<&str> = ["left-late@x"].into();
        let h = hidden_agents(
            &rows,
            &HiddenInput {
                left: &left,
                tickets: &tickets,
                trust_problems: &problems,
                late: &late,
                dead_after,
            },
        );
        assert_eq!(names(&h), "left@x,rej-done@x,rej@x");
        assert_eq!((h.left, h.rejected), (1, 2));
        assert_eq!(
            h.line().as_deref(),
            Some("  gone: 3 agents (left 1, rejected 2); show them with --all\n")
        );
        // a ticket without a Status that the board knows counts as open
        let mut odd = line("o/r#9", "Somewhere", Some("rej@x"));
        let h = hidden_agents(
            &rows[..3],
            &HiddenInput {
                left: &left,
                tickets: std::slice::from_ref(&odd),
                trust_problems: &[],
                late: &none,
                dead_after,
            },
        );
        assert_eq!(names(&h), "left@x");
        assert_eq!(
            h.line().as_deref(),
            Some("  gone: 1 agent (left 1, rejected 0); show them with --all\n")
        );
        odd.status = None;
        let h = hidden_agents(
            &rows[..3],
            &HiddenInput {
                left: &left,
                tickets: std::slice::from_ref(&odd),
                trust_problems: &[],
                late: &none,
                dead_after,
            },
        );
        assert_eq!(names(&h), "left@x");
        // control: a crew without a gone agent hides nothing and has no line
        let h = hidden_agents(
            &rows[..1],
            &HiddenInput {
                left: &none,
                tickets: &tickets,
                trust_problems: &problems,
                late: &none,
                dead_after,
            },
        );
        assert_eq!(h, Hidden::default());
        assert_eq!(h.line(), None);
    }

    #[test]
    fn an_unknown_sender_event_is_counted_only_from_before_its_agent_went() {
        use crate::events::{Reason, SecurityEvent};
        let event = |reason: Reason, from: Option<&str>, id: u64| SecurityEvent {
            reason,
            comment_id: id,
            repo: "o/r".into(),
            issue: 2,
            url: String::new(),
            author: "x".into(),
            created_at: String::new(),
            claimed_from: from.map(str::to_string),
            detail: String::new(),
        };
        let h = Hidden {
            names: ["rej@x".to_string(), "open@x".to_string()].into(),
            rejected: 2,
            // `open@x` has no end in the log that the read found
            went: [("rej@x".to_string(), 50)].into(),
            ..Hidden::default()
        };
        assert!(h.folds(&event(Reason::UnknownSender, Some("rej@x"), 49)));
        // the comment of the reject itself and every later one are listed
        assert!(!h.folds(&event(Reason::UnknownSender, Some("rej@x"), 50)));
        assert!(!h.folds(&event(Reason::UnknownSender, Some("rej@x"), 51)));
        // another reason, another agent, no readable sender
        assert!(!h.folds(&event(Reason::BadSignature, Some("rej@x"), 49)));
        assert!(!h.folds(&event(Reason::ForeignAuthor, Some("rej@x"), 49)));
        assert!(!h.folds(&event(Reason::UnknownSender, Some("a@x"), 49)));
        assert!(!h.folds(&event(Reason::UnknownSender, Some("open@x"), 49)));
        assert!(!h.folds(&event(Reason::UnknownSender, None, 49)));
        // `--all`: nothing is counted
        assert!(!Hidden::default().folds(&event(Reason::UnknownSender, Some("rej@x"), 49)));
    }

    fn event_at(
        reason: crate::events::Reason,
        from: Option<&str>,
        created_at: &str,
    ) -> crate::events::SecurityEvent {
        crate::events::SecurityEvent {
            reason,
            comment_id: 7,
            repo: "o/r".into(),
            issue: 2,
            url: String::new(),
            author: "x".into(),
            created_at: created_at.into(),
            claimed_from: from.map(str::to_string),
            detail: String::new(),
        }
    }

    #[test]
    fn a_security_event_is_counted_for_its_age_only_when_it_is_older_than_the_limit() {
        use crate::events::Reason;
        let now = parse_ts("2026-12-12T12:00:00Z").unwrap();
        let limit = now - RECENT_DAYS * 86_400;
        let at = |t: i64| event_at(Reason::UnknownSender, Some("ghost@x"), &format_ts(t));
        // one second older than the limit is old; the limit itself and every later time are not
        assert_eq!(old_event_time(&at(limit - 1), now), Some(limit - 1));
        assert_eq!(old_event_time(&at(limit), now), None);
        assert_eq!(old_event_time(&at(now), now), None);
        // the comment of a host whose clock runs ahead
        assert_eq!(old_event_time(&at(now + 600), now), None);
        // an event without a readable time is recent
        for bad in ["", "garbage", "2026-10-15"] {
            let x = event_at(Reason::UnknownSender, Some("ghost@x"), bad);
            assert_eq!(old_event_time(&x, now), None, "{bad}");
        }
        // every kind that `status` lists is counted when it is old
        for reason in [
            Reason::BadSignature,
            Reason::Edited,
            Reason::UnknownSender,
            Reason::Malformed,
            Reason::Replayed,
            Reason::ForeignAuthor,
        ] {
            let x = event_at(reason, Some("ghost@x"), "2026-10-15T14:00:00Z");
            assert!(old_event_time(&x, now).is_some(), "{reason:?}");
        }
        // a malformed header has no readable sender: old all the same
        let x = event_at(Reason::Malformed, None, "2026-10-15T14:00:00Z");
        assert!(old_event_time(&x, now).is_some());
    }

    #[test]
    fn an_edited_owner_comment_is_listed_at_any_age() {
        use crate::events::Reason;
        let now = parse_ts("2026-12-12T12:00:00Z").unwrap();
        // an owner comment that somebody else edited: `edited-message` without a sender
        let owner = event_at(Reason::Edited, None, "2026-01-01T00:00:00Z");
        assert!(owner.voids_owner_comment());
        assert_eq!(old_event_time(&owner, now), None);
        assert_eq!(old_events(&[owner], now), OldEvents::default());
        // control: the edited message of an agent of the same day is old
        let agent = event_at(Reason::Edited, Some("a@x"), "2026-01-01T00:00:00Z");
        assert!(!agent.voids_owner_comment());
        assert!(old_event_time(&agent, now).is_some());
    }

    #[test]
    fn old_security_events_are_counted_by_kind_with_the_days_of_the_first_and_the_last() {
        use crate::events::Reason;
        let now = parse_ts("2026-12-12T12:00:00Z").unwrap();
        let list = [
            event_at(Reason::Edited, Some("a@x"), "2026-10-20T08:00:00Z"),
            event_at(Reason::UnknownSender, Some("g@x"), "2026-11-27T23:59:59Z"),
            event_at(Reason::UnknownSender, Some("g@x"), "2026-10-15T13:32:11Z"),
            event_at(Reason::UnknownSender, Some("g@x"), "2026-10-16T00:00:00Z"),
            // recent, without a time, and the owner comment: not counted
            event_at(Reason::UnknownSender, Some("g@x"), "2026-12-10T00:00:00Z"),
            event_at(Reason::BadSignature, Some("g@x"), "?"),
            event_at(Reason::Edited, None, "2026-10-15T00:00:00Z"),
        ];
        let old = old_events(&list, now);
        assert_eq!(old.count(), 4);
        assert_eq!(
            old.old_line().as_deref(),
            Some(
                "  older than 14 days: unknown-sender 3, edited-message 1 (2026-10-15 to 2026-11-27); show them with --all\n"
            )
        );
        let j = old.to_json();
        assert_eq!(j["days"], 14);
        assert_eq!(j["count"], 4);
        assert_eq!(j["by_kind"]["unknown-sender"], 3);
        assert_eq!(j["by_kind"]["edited-message"], 1);
        assert_eq!(j["oldest"], "2026-10-15T13:32:11Z");
        assert_eq!(j["newest"], "2026-11-27T23:59:59Z");
        // two kinds with the same count: in the order of the words; one day: no range
        let same = old_events(
            &[
                event_at(Reason::UnknownSender, Some("g@x"), "2026-10-15T01:00:00Z"),
                event_at(Reason::BadSignature, Some("g@x"), "2026-10-15T02:00:00Z"),
            ],
            now,
        );
        assert_eq!(
            same.old_line().as_deref(),
            Some(
                "  older than 14 days: bad-signature 1, unknown-sender 1 (2026-10-15); show them with --all\n"
            )
        );
        // control: no old event, no line, and a count object with zero
        let none = old_events(&list[4..], now);
        assert_eq!(none.old_line(), None);
        assert_eq!(none.more_line(), None);
        assert_eq!(none.to_json()["count"], 0);
        assert_eq!(none.to_json()["oldest"], Value::Null);
    }

    #[test]
    fn an_ended_ticket_is_counted_only_when_it_is_old_and_has_no_finding() {
        let old_age = RECENT_DAYS * 86_400 + 1;
        let ended = |status: &str| TicketLine {
            age: Some(old_age),
            ..line("o/r#1", status, Some("a@x"))
        };
        let old_ended =
            |t: &TicketLine, late: &BTreeSet<&str>| ticket_fold(t, late) == TicketFold::Old;
        let none = BTreeSet::new();
        assert!(old_ended(&ended("Done"), &none));
        assert!(old_ended(&ended("Dropped"), &none));
        // a ticket that has not ended is listed at any age, also with a Status that the board
        // does not know and without a Status
        for status in [
            "Backlog",
            "Ready",
            "In Progress",
            "Review",
            "Blocked",
            "Needs Human",
            "Somewhere",
        ] {
            assert!(!old_ended(&ended(status), &none), "{status}");
        }
        assert!(!old_ended(
            &TicketLine {
                status: None,
                ..ended("Done")
            },
            &none
        ));
        // the limit itself is recent, and so is a ticket without a readable age
        let recent = TicketLine {
            age: Some(old_age - 1),
            ..ended("Done")
        };
        assert!(!old_ended(&recent, &none));
        assert_eq!(ticket_fold(&recent, &none), TicketFold::Recent);
        assert!(!old_ended(
            &TicketLine {
                age: None,
                ..ended("Dropped")
            },
            &none
        ));
        assert_eq!(
            ticket_fold(
                &TicketLine {
                    age: None,
                    ..ended("Dropped")
                },
                &none
            ),
            TicketFold::Listed
        );
        // each finding keeps an old ended ticket in the list
        let mismatch = TicketLine {
            log_status: Some("In Progress".into()),
            ..ended("Done")
        };
        assert!(!old_ended(&mismatch, &none));
        let unverified = TicketLine {
            merged_without_verify: true,
            ..ended("Done")
        };
        // the note of a merge without a verify never goes away: an old ticket with it is
        // counted, a young one is listed and is not under the cap
        assert!(old_ended(&unverified, &none));
        let young = TicketLine {
            age: Some(old_age - 1),
            ..unverified.clone()
        };
        assert_eq!(ticket_fold(&young, &none), TicketFold::Listed);
        assert_eq!(ticket_fold(&mismatch, &none), TicketFold::Listed);
        let waits = TicketLine {
            owner_wait_since: Some(1),
            ..ended("Dropped")
        };
        assert!(!old_ended(&waits, &none));
        let late: BTreeSet<&str> = ["o/r#1"].into();
        assert!(!old_ended(&ended("Done"), &late));
        // control: a late wait of another ticket
        let other: BTreeSet<&str> = ["o/r#11"].into();
        assert!(old_ended(&ended("Done"), &other));

        let (a, b, c) = (ended("Done"), ended("Done"), ended("Dropped"));
        assert_eq!(
            old_ended_line(&[&a, &b, &c]).as_deref(),
            Some("  ended more than 14 days ago: Done 2, Dropped 1; show them with --all\n")
        );
        assert_eq!(
            old_ended_line(&[&c]).as_deref(),
            Some("  ended more than 14 days ago: Done 0, Dropped 1; show them with --all\n")
        );
        assert_eq!(old_ended_line(&[]), None);
        assert_eq!(
            old_ended_line(&[&a, &unverified, &c]).as_deref(),
            Some(
                "  ended more than 14 days ago: Done 2 (1 merged without verify), Dropped 1; show them with --all\n"
            )
        );
        assert_eq!(
            more_ended_line(&[&a, &c]).as_deref(),
            Some(
                "  and 2 more that ended in the last 14 days: Done 1, Dropped 1; show them with --all\n"
            )
        );
        assert_eq!(more_ended_line(&[]), None);
    }

    #[test]
    fn of_the_tickets_that_ended_lately_the_newest_are_listed_and_the_others_counted() {
        let none = BTreeSet::new();
        let at = |n: usize, status: &str, age: i64| TicketLine {
            age: Some(age),
            ..line(&format!("o/r#{n}"), status, Some("a@x"))
        };
        // 25 tickets that ended lately: #1 is the oldest, #25 the newest
        let mut tickets: Vec<TicketLine> = (1..=25)
            .map(|n| at(n, "Done", 26_000 - n as i64 * 1000))
            .collect();
        // always listed, with no cap: open, with a finding, young with the note
        tickets.push(at(30, "Ready", 5));
        tickets.push(TicketLine {
            log_status: Some("Ready".into()),
            ..at(31, "Done", 99 * 86_400)
        });
        tickets.push(TicketLine {
            merged_without_verify: true,
            ..at(32, "Done", 5)
        });
        // old
        tickets.push(at(33, "Dropped", 15 * 86_400));
        let (shown, more, old) = folded_tickets(&tickets, &none);
        let keys = |v: &[&TicketLine]| v.iter().map(|t| t.key.clone()).collect::<Vec<_>>();
        // the five oldest of the 25 are counted
        assert_eq!(keys(&more), ["o/r#1", "o/r#2", "o/r#3", "o/r#4", "o/r#5"]);
        assert_eq!(keys(&old), ["o/r#33"]);
        assert_eq!(shown.len(), LIST_CAP + 3);
        // the list keeps the order of the tickets
        assert_eq!(shown[0].key, "o/r#6");
        assert_eq!(shown[LIST_CAP - 1].key, "o/r#25");
        assert_eq!(keys(&shown[LIST_CAP..]), ["o/r#30", "o/r#31", "o/r#32"]);
        assert_eq!(shown.len() + more.len() + old.len(), tickets.len());
        // control: at the cap nothing is counted
        let (shown, more, _) = folded_tickets(&tickets[5..], &none);
        assert!(more.is_empty());
        assert_eq!(shown.len(), LIST_CAP + 3);
    }

    #[test]
    fn of_the_recent_security_events_the_newest_are_listed_and_the_others_counted() {
        use crate::events::Reason;
        let t0 = parse_ts("2026-12-04T00:00:00Z").unwrap();
        let ev = |id: u64, reason: Reason, at: i64| crate::events::SecurityEvent {
            comment_id: id,
            ..event_at(reason, Some("g@x"), &format_ts(at))
        };
        // 30 events, one an hour; every tenth is a bad signature. The order of the list is not
        // the order of the time: the newest comes first here.
        let mut list: Vec<_> = (1..=30u64)
            .rev()
            .map(|i| {
                let reason = if i % 10 == 0 {
                    Reason::BadSignature
                } else {
                    Reason::UnknownSender
                };
                ev(i, reason, t0 + i as i64 * 3600)
            })
            .collect();
        // always listed: the owner comment (older than every other event) and an event
        // without a time
        let owner = crate::events::SecurityEvent {
            comment_id: 100,
            ..event_at(Reason::Edited, None, "2026-01-01T00:00:00Z")
        };
        let no_time = crate::events::SecurityEvent {
            comment_id: 101,
            ..event_at(Reason::Malformed, None, "?")
        };
        list.insert(0, owner);
        list.push(no_time);
        let (listed, more) = capped_events(list.iter().collect());
        let ids: Vec<u64> = listed.iter().map(|x| x.comment_id).collect();
        let mut want: Vec<u64> = vec![100];
        want.extend((11..=30u64).rev());
        want.push(101);
        assert_eq!(ids, want);
        assert_eq!(more.count(), 10);
        assert_eq!(listed.len() + more.count(), list.len());
        assert_eq!(
            more.more_line().as_deref(),
            Some(
                "  and 10 more of the last 14 days: unknown-sender 9, bad-signature 1 (2026-12-04); show them with --all\n"
            )
        );
        // two events of the same second: the higher comment id is the newer one
        let same: Vec<_> = (1..=21u64)
            .map(|i| ev(i, Reason::UnknownSender, t0))
            .collect();
        let (listed, more) = capped_events(same.iter().collect());
        assert_eq!(listed.len(), LIST_CAP);
        assert_eq!(listed[0].comment_id, 2);
        assert_eq!(more.count(), 1);
        // control: at the cap nothing is counted
        let (listed, more) = capped_events(same[1..].iter().collect());
        assert_eq!((listed.len(), more.count()), (LIST_CAP, 0));
        assert_eq!(more.more_line(), None);
    }

    #[test]
    fn item_ids_of_hidden_agents_are_counted_after_the_other_ids() {
        let ids = |v: &[&str]| v.iter().map(|s| ItemId::from(*s)).collect::<Vec<_>>();
        let all = ids(&["a", "g1", "b", "g2"]);
        let (g1, g2) = (ItemId::from("g1"), ItemId::from("g2"));
        let hidden: BTreeSet<&ItemId> = [&g1, &g2].into();
        let none = BTreeSet::new();
        let list = |ids: String| format!(" [{ids}]");
        assert_eq!(
            ids_text(&all, &hidden, list),
            " [a, b] (and 2 of gone agents; show them with --all)"
        );
        assert_eq!(
            ids_text(&ids(&["g1"]), &hidden, list),
            " (1 of gone agents; show them with --all)"
        );
        // control: `--all` (nothing hidden) and an empty list
        assert_eq!(ids_text(&all, &none, list), " [a, g1, b, g2]");
        assert_eq!(ids_text(&[], &hidden, list), "");
    }

    #[test]
    fn the_version_of_an_agent_is_the_crewboard_fact_of_its_last_start() {
        let r = row(Some("arch:arm64 os:macos-15 crewboard:0.26.0 tool:git"));
        assert_eq!(version_of(&r).as_deref(), Some("0.26.0"));
        // the fact is no tag
        assert!(declared_tags(&r).is_empty());
        // control: an agent of a build without the fact, and one without the field
        assert_eq!(version_of(&row(Some("arch:arm64 tool:crewboard"))), None);
        assert_eq!(version_of(&row(None)), None);
    }

    #[test]
    fn status_shows_the_toolchain_note_only_for_the_flagged_agent() {
        assert!(toolchain_unreachable(&row(Some(
            "arch:arm64 toolchain:unreachable"
        ))));
        assert!(!toolchain_unreachable(&row(Some("arch:arm64 tool:cargo"))));
        assert!(!toolchain_unreachable(&row(None)));
    }

    #[test]
    fn heartbeat_age_is_now_minus_heartbeat() {
        let t = parse_ts("2026-10-15T14:05:00Z").unwrap();
        assert_eq!(
            heartbeat_age(Some("2026-10-15T14:05:00Z"), t + 90),
            Some(90)
        );
        assert_eq!(heartbeat_age(Some("garbage"), t), None);
        assert_eq!(heartbeat_age(None, t), None);
    }

    #[test]
    fn foreign_comments_are_listed_with_every_field_and_a_reason() {
        use crate::comments::tests::comment;
        use crate::registry::tests::{join_comment, owner};
        let cfg = crate::registry::tests::crew_cfg(Some("crew-bot"));
        // an approved agent that acts as crew-bot: its account is known
        let k = crate::protocol::signature::generate_key().unwrap();
        let mut join = join_comment(1, "x@y", &k, "PVTI_x");
        join.author = "crew-bot".into();
        let reg = crate::registry::resolve(&cfg, &[join, owner(2, "/crew approve x@y")]);
        let trust = crate::registry::build_trust(&reg, &Default::default(), 15);
        let crew_header =
            format!("{CREW_PREFIX}v=1 from=x@y to=all kind=info re=none ts=t sig=AA -->\nx");
        let comments = vec![
            comment(1, "owner-login", "owner comment"),
            comment(2, "mallory", "hello"),
            comment(3, "crew-bot", "headerless by the agent account"),
            comment(4, "mallory", &crew_header),
            comment(5, "crew-bot", &crew_header),
        ];
        let list = foreign_comments(&comments, &cfg, &trust);
        let ids: Vec<u64> = list.iter().map(|f| f.comment_id).collect();
        assert_eq!(ids, [2, 3, 4]);
        // control: without the approval, crew-bot is no agent account
        let none = Trust::default();
        let ids: Vec<u64> = foreign_comments(&comments, &cfg, &none)
            .iter()
            .map(|f| f.comment_id)
            .collect();
        assert_eq!(ids, [2, 3, 4, 5]);
        let reasons: Vec<&str> = list.iter().map(|f| f.reason).collect();
        assert_eq!(
            reasons,
            [
                "headerless-foreign-author",
                "headerless-crew-account-comment",
                "crew-header-by-foreign-author"
            ]
        );
        let j = list[0].to_json();
        assert_eq!(j["issue"], "example-org/app#2");
        assert_eq!(j["comment_id"], 2);
        assert_eq!(j["author"], "mallory");
        assert_eq!(j["created_at"], "2026-10-15T14:00:00Z");
        assert_eq!(j["reason"], "headerless-foreign-author");
        assert!(j["url"].as_str().unwrap().ends_with("#issuecomment-2"));
    }

    #[test]
    fn no_foreign_comment_gives_an_empty_list() {
        use crate::comments::tests::comment;
        let cfg = crate::registry::tests::cfg();
        let comments = vec![
            comment(1, "owner-login", "owner"),
            comment(2, "owner-login", "x"),
        ];
        assert!(foreign_comments(&comments, &cfg, &Trust::default()).is_empty());
        assert!(foreign_comments(&[], &cfg, &Trust::default()).is_empty());
    }

    #[test]
    fn ages_are_short_and_never_negative() {
        assert_eq!(fmt_age(0), "0s");
        assert_eq!(fmt_age(119), "119s");
        assert_eq!(fmt_age(120), "2m");
        assert_eq!(fmt_age(7199), "119m");
        assert_eq!(fmt_age(7200), "2h");
        assert_eq!(fmt_age(172_800), "2d");
        // the board clock may run a little ahead of this host
        assert_eq!(fmt_age(-5), "0s");
    }
}
