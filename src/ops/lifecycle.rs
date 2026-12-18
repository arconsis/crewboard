//! `pause`, `resume`, `stop` (spec/board#lifecycle) and the owner commands `/crew pause|resume|stop
//! <name>`.
//!
//! The `State` of an agent is written by the agent itself (spec/board#fields). An owner command is
//! an owner comment in the registry issue; the agent it names reads it in its next `watch` or
//! `poll`, applies it, and answers with a signed `kind=ack` (`re` = the owner's comment). The
//! ack is the record that the command was applied, so it is applied once, and the board alone
//! (no local file) tells what is still pending.
//!
//! - `pause`: `active` or `working` -> `paused`. The agent finishes its current step and takes
//!   nothing new; `assign` and `take` refuse it. It keeps its heartbeat and answers pings.
//! - `resume`: `paused` -> `active`. A pause by the owner is lifted only by the owner.
//! - `stop`: a working agent releases first (`working` -> `active`), then `active` or `paused`
//!   -> `draining`. The coordinator returns the agent's open tickets to `Backlog` with a comment
//!   (reason: stopping); when none is left the agent becomes `left`. A stop that finds no open
//!   ticket ends in `left` at once.

use super::say::send_signed;
use super::tickets::{load_world_cached, me_of};
use super::{AgentCtx, Global, World, resolve_board_config};
use crate::base::ids;
use crate::board::FieldValue;
use crate::clock::now_ts;
use crate::comments::Comment;
use crate::ctx::{registry_late_msgs, registry_msgs};
use crate::error::{CbError, CbResult};
use crate::late::liveness::reassignable_parsed;
use crate::owner_cmd::{self, OwnerCommand, Verb};
use crate::protocol::names::{Kind, Re, To};
use crate::registry::CREW_PREFIX;
use crate::rules::fields::Field;
use crate::rules::lifecycle::{State, Who, check_lifecycle, check_resume};
use crate::services::ticket_index::{discover_tickets, read_ticket_rows};
use crate::ticket::{Sender, TicketRow, VMsg};

/// The lifecycle commands of the maintainers (spec/security-details#maintainers) in the registry comments, in
/// comment order. A command counts when its author is a maintainer at its `created_at`; a pause
/// or a stop also from a person whose stretch ended. Only the author may have edited it.
pub fn owner_commands(
    registry_comments: &[Comment],
    cfg: &crate::config::BoardConfig,
) -> Vec<(u64, OwnerCommand)> {
    let group = cfg.maintainers();
    let mut v: Vec<(u64, OwnerCommand)> = registry_comments
        .iter()
        .filter(|c| !c.body.starts_with(CREW_PREFIX))
        .filter(|c| c.untrusted_owner_edit().is_none())
        .filter_map(|c| {
            let standing = crate::registry::standing_of(&group, c);
            match owner_cmd::parse(&c.body) {
                Ok(Some(cmd)) => match owner_cmd::lifecycle_of(&cmd) {
                    Some((Verb::Resume | Verb::Pause | Verb::Stop, _)) if standing.grants() => {
                        Some((c.id, cmd))
                    }
                    _ => None,
                },
                _ => None,
            }
        })
        .collect();
    v.sort_by_key(|(id, _)| *id);
    v
}

/// Did the owner pause this agent, and not resume it since?
pub fn owner_paused(cmds: &[(u64, OwnerCommand)], me: &str) -> bool {
    matches!(owner_cmd::latest_verb_for(cmds, me), Some((_, Verb::Pause)))
}

/// Owner commands for `me` that no ack of `me` answers yet. The acks are read from the verified
/// registry messages and from `late`, the ones that fail only the replay window
/// (`ctx::registry_late_msgs`): an ack that GitHub stamped late was posted all the same. An ack
/// answers the command whose comment id it names, in any registry issue of the chain
/// (`is_registry`): the ack of a command of a frozen issue is in the current issue.
pub fn pending_commands(
    cmds: &[(u64, OwnerCommand)],
    registry_msgs: &[VMsg],
    late: &[VMsg],
    is_registry: impl Fn(u64) -> bool,
    me: &str,
) -> Vec<(u64, Verb)> {
    cmds.iter()
        .filter_map(|(id, c)| {
            let (v, n) = owner_cmd::lifecycle_of(c)?;
            (n.as_str() == me).then_some((*id, v))
        })
        .filter(|(id, _)| {
            !registry_msgs.iter().chain(late).any(|m| {
                m.kind == Some(Kind::Ack)
                    && matches!(&m.sender, Sender::Agent { name, .. } if name == me)
                    && matches!(m.re, Re::Comment { issue, comment }
                        if comment == *id && is_registry(issue))
            })
        })
        .collect()
}

fn set_state(ac: &AgentCtx, s: State) -> CbResult<()> {
    ac.write_own_state(s)
}

fn set_doing(ac: &AgentCtx, text: &str) -> CbResult<()> {
    ac.write_own(Field::Doing, FieldValue::Text(text))
}

/// A signed notice in the registry issue (the audit trail of departures,
/// spec/board#registry-issue). It goes to the coordinator; the coordinator itself writes to the
/// owner.
fn notice(ac: &AgentCtx, world: &World, text: &str) -> CbResult<()> {
    let me_coordinator = world
        .trust
        .get(ac.name.as_str())
        .is_some_and(|t| t.role == crate::rules::Role::Coordinator);
    send_signed(
        ac,
        ac.ctx.main_repo(),
        ac.ctx.cfg.registry_post()?,
        if me_coordinator {
            To::Owner
        } else {
            To::Coordinator
        },
        Kind::Info,
        Re::None,
        text,
        &now_ts(),
    )?;
    Ok(())
}

/// `pause`. Returns the new state and the text for the user.
pub fn pause(
    ac: &AgentCtx,
    world: &World,
    state: Option<State>,
    who: Who,
) -> CbResult<(State, String)> {
    check_lifecycle(state, State::Paused, who)?;
    set_state(ac, State::Paused)?;
    notice(
        ac,
        world,
        &format!(
            "{} is paused: it finishes its current step and takes nothing new.",
            ac.name
        ),
    )?;
    Ok((
        State::Paused,
        format!(
            "{} paused (was {}); it takes nothing new, finishes its current step, and keeps its heartbeat\n",
            ac.name,
            state.map_or("?", State::name)
        ),
    ))
}

/// `resume`.
pub fn resume(
    ac: &AgentCtx,
    world: &World,
    state: Option<State>,
    who: Who,
    owner_paused: bool,
) -> CbResult<(State, String)> {
    check_resume(who, owner_paused)?;
    check_lifecycle(state, State::Active, who)?;
    set_state(ac, State::Active)?;
    ac.write_own(Field::Heartbeat, FieldValue::Text(&now_ts()))?;
    notice(ac, world, &format!("{} resumed.", ac.name))?;
    Ok((
        State::Active,
        format!("{} resumed: State active\n", ac.name),
    ))
}

/// Open tickets of this agent that the coordinator returns to `Backlog` when it stops.
pub fn open_tickets<'a>(rows: &'a [TicketRow], me: &str) -> Vec<&'a TicketRow> {
    rows.iter()
        .filter(|r| r.is_agent(me))
        .filter(|r| r.status_board().is_some_and(reassignable_parsed))
        .collect()
}

/// `stop`: release, drain, and leave if nothing is open. Idempotent: a draining agent that
/// calls it again only finishes.
pub fn stop(
    ac: &AgentCtx,
    world: &World,
    state: Option<State>,
    who: Who,
    rows: &[TicketRow],
) -> CbResult<(State, String)> {
    let mut out = String::new();
    let mut state = state;
    if state == Some(State::Approved) {
        // spec/board#lifecycle: an approved agent that never started leaves directly. It holds
        // no ticket and posted no heartbeat, so there is nothing to drain.
        return finish(ac, world, state, who);
    }
    if state != Some(State::Draining) {
        check_lifecycle(state, State::Draining, who)?;
        set_state(ac, State::Draining)?;
        set_doing(ac, "draining")?;
        out.push_str(&format!(
            "{} draining (was {})\n",
            ac.name,
            state.map_or("?", State::name)
        ));
        state = Some(State::Draining);
    } else {
        out.push_str(&format!("{} is draining already\n", ac.name));
    }
    let open = open_tickets(rows, ac.name.as_str());
    let list: Vec<String> = open
        .iter()
        .map(|r| format!("{} ({})", r.key(), r.status_str().unwrap_or("?")))
        .collect();
    // The signed notice is the stop in the registry log: the coordinator returns the tickets of
    // an agent that the log stops, never of a board State `draining` alone.
    notice(
        ac,
        world,
        &crate::protocol::acts::stopping_body(
            ac.name.as_str(),
            &if list.is_empty() {
                "none".to_string()
            } else {
                list.join(", ")
            },
        ),
    )?;
    if open.is_empty() {
        let (s, t) = finish(ac, world, state, who)?;
        out.push_str(&t);
        return Ok((s, out));
    }
    out.push_str(&format!(
        "waiting for the coordinator to return {} open ticket(s) to Backlog: {}\nrun `crewboard stop` (or `watch`/`poll`) again after that: the agent then becomes left\n",
        open.len(),
        list.join(", ")
    ));
    Ok((State::Draining, out))
}

/// `draining` -> `left`. The agent first signs the marker `lifecycle: left` in the registry
/// issue: it ends the span in which the agent may speak (spec/identity#trust-at-signing-time),
/// and counts itself. If the post fails, the State stays `draining`: no marker, no `left`.
fn finish(
    ac: &AgentCtx,
    world: &World,
    state: Option<State>,
    who: Who,
) -> CbResult<(State, String)> {
    check_lifecycle(state, State::Left, who)?;
    notice(
        ac,
        world,
        &crate::protocol::acts::left_body(ac.name.as_str()),
    )?;
    set_state(ac, State::Left)?;
    set_doing(ac, "left")?;
    Ok((State::Left, format!("{} left (State left)\n", ac.name)))
}

/// In a `watch`/`poll` cycle: a draining agent that holds no open ticket any more leaves. Only
/// when the registry log stops it (its own signed notice, the owner's `/crew stop`): a board
/// State `draining` alone (a hand edit) must not make the agent end its own span.
pub fn finish_draining(
    ac: &AgentCtx,
    world: &World,
    state: Option<State>,
    rows: &[TicketRow],
) -> CbResult<Option<String>> {
    if state != Some(State::Draining) || !open_tickets(rows, ac.name.as_str()).is_empty() {
        return Ok(None);
    }
    let me = ac.name.as_str();
    if world.reg.agents.get(me).and_then(|e| e.departure).is_none() {
        eprintln!(
            "crewboard: {me} is draining on the board, but the registry log has no stop of it; it does not leave. `crewboard stop` signs the stop, or set the State back"
        );
        return Ok(None);
    }
    let (_, text) = finish(ac, world, state, Who::SelfAgent)?;
    Ok(Some(text))
}

/// The own tickets of this agent, read by id.
pub(crate) fn my_rows(ac: &AgentCtx, world: &World) -> CbResult<Vec<TicketRow>> {
    rows_of(ac, world, ac.name.as_str())
}

/// The tickets of the agent `agent`, read by id. The coordinator reads those of a dev agent
/// with it; `my_rows` is the case `agent` = the caller.
pub(crate) fn rows_of(ac: &AgentCtx, world: &World, agent: &str) -> CbResult<Vec<TicketRow>> {
    Ok(ticket_rows(ac, world)?
        .into_iter()
        .filter(|r| r.is_agent(agent))
        .collect())
}

/// Every ticket of the board that the local index knows, read by id: the rows of [`rows_of`]
/// before the filter by agent. `assign` reads them once for the end of the queue and for its
/// path check.
pub(crate) fn ticket_rows(ac: &AgentCtx, world: &World) -> CbResult<Vec<TicketRow>> {
    let mut cache = ac.load_cache();
    cache.index.drop_foreign(&ac.ctx.cfg.repos);
    if !cache.index.tickets_scanned {
        discover_tickets(&ac.ctx.reader(), &world.trust, &mut cache.index)?;
    }
    // A ticket assigned after the last scan is announced by a signed info comment. `watch`
    // learns it from the feed; a command that runs between two polls must do the same, or it
    // misses the fresh ticket (the item listing lags and is never used for this).
    let since = world
        .items
        .get(&ac.agent.item_id)
        .and_then(|i| i.get(Field::Cursor))
        .and_then(|c| crate::cursor::Cursor::decode(c).ok())
        .map(|c| c.since());
    if let Some(since) = since {
        for repo in &ac.ctx.cfg.repos {
            let feed = crate::feed::feed_since(
                ac.ctx.client(),
                repo,
                since,
                None,
                &ac.ctx.cfg.maintainers().named_set(),
            )?;
            for (k, id) in
                crate::ticket::announced_item_ids(&feed.comments, &ac.ctx.cfg, &world.trust)
            {
                cache.index.tickets.insert(k, id);
            }
        }
    }
    let rows = read_ticket_rows(&ac.ctx.reader(), &mut cache.index.tickets)?;
    ac.save_cache(&mut cache);
    Ok(rows)
}

/// The command line `crewboard pause|resume|stop` of an agent.
pub fn run_agent(ac: &AgentCtx, verb: Verb) -> CbResult<String> {
    let world = load_world_cached(ac)?;
    let me = me_of(ac, &world)?;
    let cmds = owner_commands(&world.registry_comments, &ac.ctx.cfg);
    let (_, text) = match verb {
        Verb::Pause => pause(ac, &world, me.state, Who::SelfAgent)?,
        Verb::Resume => resume(
            ac,
            &world,
            me.state,
            Who::SelfAgent,
            owner_paused(&cmds, ac.name.as_str()),
        )?,
        Verb::Stop => {
            let rows = my_rows(ac, &world)?;
            stop(ac, &world, me.state, Who::SelfAgent, &rows)?
        }
    };
    Ok(text)
}

/// `heartbeat`: one heartbeat now (`watch` and `poll` also write them). Refused for an agent
/// that does not run (requested, approved, left): it has nothing to say.
pub fn heartbeat(ac: &AgentCtx) -> CbResult<String> {
    let world = load_world_cached(ac)?;
    me_of(ac, &world)?;
    let state = world
        .items
        .get(&ac.agent.item_id)
        .and_then(|i| i.get(Field::State))
        .unwrap_or("?");
    if !crate::late::liveness::heartbeat_state(state) {
        return Err(CbError::refused(
            ids::HEARTBEAT_NOT_RUNNING,
            format!(
                "{} is in State '{state}': only a running agent writes heartbeats",
                ac.name
            ),
        ));
    }
    let now = now_ts();
    ac.write_own(Field::Heartbeat, FieldValue::Text(&now))?;
    let mut out = format!(
        "heartbeat {now} (interval {} s: late after {} s)\n",
        ac.ctx.hb_interval,
        crate::late::liveness::LATE_INTERVALS * ac.ctx.hb_interval
    );
    if let Some(v) = world
        .items
        .get(&ac.agent.item_id)
        .and_then(|i| super::version_fact::refresh(ac, i))
    {
        out.push_str(&format!("crewboard version on the board: {v}\n"));
    }
    Ok(out)
}

/// Write the field `Doing` of the agent's own item, as the wake wrapper does while its wake
/// command fails (spec/board#fields). Only a running agent writes it: the `Doing` of an agent
/// that left or paused stays as its command wrote it.
pub fn wake_doing(ac: &AgentCtx, text: &str) -> CbResult<()> {
    let world = load_world_cached(ac)?;
    me_of(ac, &world)?;
    let state = world
        .items
        .get(&ac.agent.item_id)
        .and_then(|i| i.get(Field::State))
        .unwrap_or("?");
    if !crate::late::liveness::heartbeat_state(state) {
        return Err(CbError::refused(
            ids::HEARTBEAT_NOT_RUNNING,
            format!(
                "{} is in State '{state}': only a running agent writes Doing from its wake",
                ac.name
            ),
        ));
    }
    set_doing(ac, text)
}

/// Apply the owner's commands that name this agent and have no ack yet. Each is answered with
/// a signed ack (also when it is refused by the lifecycle: the owner reads why). Returns the
/// lines for the cycle output and the state afterwards.
pub fn apply_owner_commands(
    ac: &AgentCtx,
    world: &World,
    state: Option<State>,
    rows: &[TicketRow],
) -> CbResult<(Vec<String>, Option<State>)> {
    let msgs = registry_msgs(ac, world);
    let late = registry_late_msgs(ac, world);
    let cmds = owner_commands(&world.registry_comments, &ac.ctx.cfg);
    let cfg = &ac.ctx.cfg;
    let pending = pending_commands(
        &cmds,
        &msgs,
        &late,
        |issue| cfg.is_registry(cfg.main_repo(), issue),
        ac.name.as_str(),
    );
    let mut lines = Vec::new();
    let mut state = state;
    for (id, verb) in pending {
        let result = match verb {
            Verb::Pause => pause(ac, world, state, Who::Owner),
            // the owner's resume lifts the owner's pause, so `owner_paused` is false here
            Verb::Resume => resume(ac, world, state, Who::Owner, false),
            Verb::Stop => stop(ac, world, state, Who::Owner, rows),
        };
        let (answer, line) = match result {
            Ok((s, text)) => {
                state = Some(s);
                (
                    format!(
                        "applied: /crew {} {}\nState now {}",
                        verb.word(),
                        ac.name,
                        s.name()
                    ),
                    format!(
                        "owner command /crew {} applied: {}",
                        verb.word(),
                        text.trim_end()
                    ),
                )
            }
            Err(CbError::Refused(r)) => (
                format!("refused: /crew {} {}\n{r}", verb.word(), ac.name),
                format!("owner command /crew {} refused: {r}", verb.word()),
            ),
            Err(e) => return Err(e),
        };
        // the ack goes to the current registry issue and names the issue of the command, which
        // may be a frozen one
        let command_issue = world
            .registry_comments
            .iter()
            .find(|c| c.id == id)
            .map_or_else(|| cfg.registry_shown(), |c| c.issue);
        send_signed(
            ac,
            ac.ctx.main_repo(),
            cfg.registry_post()?,
            To::Owner,
            Kind::Ack,
            Re::Comment {
                issue: command_issue,
                comment: id,
            },
            &answer,
            &now_ts(),
        )?;
        lines.push(line);
    }
    Ok((lines, state))
}

/// `crewboard pause|resume|stop --agent <name>` with the owner's token: post the owner command.
/// The text of `agent-not-approved`: what the state is, and for an agent that waits for its
/// approval the command of the owner. Pure.
fn not_approved_text(name: &str, rejected: bool, initiative: &str) -> String {
    if rejected {
        format!("{name} is not an approved agent: the owner rejected it")
    } else {
        format!(
            "{name} is not an approved agent; the owner runs: crewboard approve {name} --initiative {initiative} (add --role coordinator for the coordinator)"
        )
    }
}

pub fn run_owner(g: &Global, verb: Verb, agent: &str) -> CbResult<String> {
    let name = crate::protocol::names::AgentName::parse(agent)?;
    let cfg = resolve_board_config(g)?;
    let backend = super::Backend::owner()?;
    let ctx = super::Ctx::load(backend, cfg, g.dir()?)?;
    let world = super::load_world(&ctx, &[], &mut crate::state::StateCache::default())?;
    super::require_maintainer(&ctx, "may command another agent")?;
    let entry = world.reg.agents.get(name.as_str()).ok_or_else(|| {
        CbError::refused(
            ids::NO_JOIN_REQUEST,
            format!("{name} has no valid join request in the registry issue"),
        )
    })?;
    if !entry.approved() {
        return Err(CbError::refused(
            ids::AGENT_NOT_APPROVED,
            not_approved_text(name.as_str(), entry.rejected, &ctx.cfg.initiative),
        ));
    }
    let text = format!("/crew {} {name}", verb.word());
    let (id, url, _) = super::registry_post::post_owner_command(&ctx, &text)?;
    Ok(format!(
        "owner command posted: {text} (comment {id}, {url})\n{name} applies it at its next `watch` or `poll` and answers with a signed ack\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comments::tests::comment;

    #[test]
    fn an_agent_that_waits_for_its_approval_gets_the_command_of_the_owner() {
        assert_eq!(
            not_approved_text("claude@a", false, "demo"),
            "claude@a is not an approved agent; the owner runs: crewboard approve claude@a --initiative demo (add --role coordinator for the coordinator)"
        );
        // a rejected name is final: no approve command
        assert_eq!(
            not_approved_text("claude@a", true, "demo"),
            "claude@a is not an approved agent: the owner rejected it"
        );
    }

    fn cmds(texts: &[(u64, &str)]) -> Vec<(u64, OwnerCommand)> {
        let cs: Vec<Comment> = texts
            .iter()
            .map(|(i, t)| comment(*i, "owner-login", t))
            .collect();
        owner_commands(&cs, &crate::registry::tests::cfg())
    }

    #[test]
    fn only_lifecycle_commands_of_the_owner_are_collected_in_comment_order() {
        let mut cs = vec![
            comment(30, "owner-login", "/crew stop a@x"),
            comment(10, "owner-login", "/crew pause a@x"),
            comment(20, "owner-login", "/crew approve b@x"),
            comment(25, "owner-login", "just text"),
            comment(26, "owner-login", "/crew pause"),
        ];
        // a stranger's command and a header comment are not the owner's command
        cs.push(comment(11, "mallory", "/crew stop b@x"));
        cs.push(comment(
            12,
            "owner-login",
            "<!-- crew v=1 -->\n/crew stop b@x",
        ));
        let got = owner_commands(&cs, &crate::registry::tests::cfg());
        let ids: Vec<u64> = got.iter().map(|(i, _)| *i).collect();
        assert_eq!(ids, vec![10, 30]);
    }

    #[test]
    fn an_owner_pause_holds_until_the_owner_resumes() {
        assert!(owner_paused(&cmds(&[(1, "/crew pause a@x")]), "a@x"));
        assert!(!owner_paused(
            &cmds(&[(1, "/crew pause a@x"), (2, "/crew resume a@x")]),
            "a@x"
        ));
        assert!(owner_paused(
            &cmds(&[
                (1, "/crew pause a@x"),
                (2, "/crew resume a@x"),
                (3, "/crew pause a@x")
            ]),
            "a@x"
        ));
        // another agent's pause is not mine; nothing at all is no hold
        assert!(!owner_paused(&cmds(&[(1, "/crew pause b@x")]), "a@x"));
        assert!(!owner_paused(&[], "a@x"));
    }

    #[test]
    fn a_command_is_pending_until_the_agent_acks_exactly_that_comment() {
        let c = cmds(&[
            (10, "/crew pause a@x"),
            (20, "/crew pause b@x"),
            (30, "/crew resume a@x"),
        ]);
        let ack = |id: u64, name: &str, re_comment: u64| VMsg {
            ts: String::new(),
            comment_id: id,
            created: 0,
            sender: Sender::Agent {
                name: name.into(),
                role: crate::rules::Role::Dev,
            },
            to: "owner".into(),
            kind: Some(Kind::Ack),
            re: Re::Comment {
                issue: 2,
                comment: re_comment,
            },
            body: String::new(),
        };
        // the registry issues of the chain: the first one and the current one
        let reg = |issue: u64| issue == 2 || issue == 7;
        let p = pending_commands(&c, &[], &[], reg, "a@x");
        assert_eq!(p, vec![(10, Verb::Pause), (30, Verb::Resume)]);
        // an ack of a@x for 10 leaves 30; an ack of b@x for 30 or in another issue counts for nothing
        let acks = vec![ack(100, "a@x", 10), ack(101, "b@x", 30)];
        assert_eq!(
            pending_commands(&c, &acks, &[], reg, "a@x"),
            vec![(30, Verb::Resume)]
        );
        let mut wrong_issue = ack(102, "a@x", 30);
        wrong_issue.re = Re::Comment {
            issue: 9,
            comment: 30,
        };
        assert_eq!(
            pending_commands(&c, &[wrong_issue], &[], reg, "a@x").len(),
            2,
            "an ack in another issue answers nothing"
        );
        // both acked: nothing is pending
        let all = vec![ack(100, "a@x", 10), ack(103, "a@x", 30)];
        assert!(pending_commands(&c, &all, &[], reg, "a@x").is_empty());
        // an ack that fails only the replay window answers its command too
        assert_eq!(
            pending_commands(
                &c,
                &[ack(100, "a@x", 10)],
                &[ack(103, "a@x", 30)],
                reg,
                "a@x"
            ),
            Vec::new()
        );
        // an ack in the current issue of the chain answers a command of the frozen issue
        let mut moved = ack(105, "a@x", 30);
        moved.re = Re::Comment {
            issue: 7,
            comment: 30,
        };
        assert_eq!(
            pending_commands(&c, &[ack(100, "a@x", 10), moved], &[], reg, "a@x"),
            Vec::new()
        );
        // the ack must be from the agent itself and kind=ack
        let mut not_ack = ack(104, "a@x", 10);
        not_ack.kind = Some(Kind::Info);
        assert_eq!(pending_commands(&c, &[not_ack], &[], reg, "a@x").len(), 2);
    }

    #[test]
    fn open_tickets_are_the_ones_a_coordinator_can_return() {
        let row = |n: u64, status: &str, agent: &str| TicketRow {
            updated: None,
            repo: "a/b".into(),
            issue: n,
            item_id: format!("PVTI_{n}").into(),
            status: Some(status.into()),
            agent: Some(agent.into()),
            order: None,
        };
        let rows = vec![
            row(1, "In Progress", "me@x"),
            row(2, "Ready", "me@x"),
            row(3, "Blocked", "me@x"),
            row(4, "Review", "me@x"),
            row(5, "Blocked", "me@x"),
            row(6, "Done", "me@x"),
            row(7, "In Progress", "other@x"),
            row(8, "Needs Human", "me@x"),
        ];
        let open: Vec<u64> = open_tickets(&rows, "me@x")
            .iter()
            .map(|r| r.issue)
            .collect();
        // the legacy option reads as Blocked
        assert_eq!(open, vec![1, 2, 3, 5, 8]);
        assert!(open_tickets(&rows, "nobody@x").is_empty());
    }

    #[test]
    fn state_names_match_the_board_options() {
        for (s, n) in [
            (State::Requested, "requested"),
            (State::Approved, "approved"),
            (State::Active, "active"),
            (State::Paused, "paused"),
            (State::Draining, "draining"),
            (State::Left, "left"),
        ] {
            assert_eq!(s.name(), n);
            assert_eq!(State::parse(n), Some(s));
        }
        // An old board may still hold the legacy value: it reads as `active`.
        assert_eq!(State::parse("working"), Some(State::Active));
    }
}
