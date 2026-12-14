//! Ticket commands (spec/tickets, spec/cli#commands): `assign`, `take`, `done`, `block`, `ask`,
//! `verify`, `close`, `reassign`.
//!
//! Every status change goes through `rules::status::check_status_transition`, with facts
//! that are derived here from the board (item fields read by id) and from the signed
//! comments of the ticket (`crate::ticket`): who the assignee is, whether an answer followed
//! a block, which `done` message is the latest, whether a verify passed for it.
//!
//! One file per command: `assign`, `take`, `done`, `block` (`block`, `unblock`, `ask`), `verify`,
//! `close`, `reassign`, `merge`, `new`, `order`, `split`, `tick`. This file holds what several of
//! them share; `pr_evidence`, `local_gate` and `in_progress` hold the shared reads and checks.
//!
//! Order of every command: pure checks (writer, status, arguments), then reads, then the
//! evidence, then the writes. A refusal therefore leaves the board as it was.

use super::say::{require_approved, send_signed, send_signed_checked};
use super::{AgentCtx, World, load_world};
use crate::base::TicketRef;
use crate::base::ids;
use crate::board::FieldValue;
use crate::board::ItemRef;
use crate::clock::{Clock, SystemClock, format_ts};
use crate::error::{CbError, CbResult};
use crate::protocol::names::{AgentName, Kind, Re, To};
use crate::rules::fields::Field;
use crate::rules::fields::WriteCtx;
use crate::rules::lifecycle::State;
use crate::rules::status::{BlockReason, Status, TicketFacts, check_not_owner_route, check_verify};
use crate::rules::{Actor, Refusal, Role};
use crate::services::ticket_loader::{Ticket, load_ticket};
use crate::state::TicketSnap;
use crate::ticket::{answer_after_block, latest_done, own_block_reason, question_open};

mod assign;
mod assign_checks;
mod block;
mod board_put;
mod check;
mod close;
mod done;
mod earlier_work;
mod in_progress;
mod local_gate;
pub mod merge;
pub(crate) mod merged_pr;
pub(crate) mod merged_unverified;
mod new;
mod order;
mod overlap;
pub(crate) mod owner_applied;
pub(crate) mod owner_merge;
pub(crate) mod owner_net;
mod pr_evidence;
pub(crate) mod pr_read;
mod reassign;
mod run_checks;
mod split;
mod take;
mod tick;
mod verify;
pub use assign::{assign, check_assign_args};
pub use assign_checks::CapOverride;
pub use block::{ask, block, unblock};
pub use check::{CheckArgs, check};
pub use close::{CloseHow, close};
pub use done::{DoneArgs, done};
pub(crate) use earlier_work::tagged as tag_earlier_work;
pub use local_gate::{check_local_gate_text, check_note_has_no_gate_line};
pub use merge::{merge_ticket, parse_method as merge_method};
pub use new::{BODY_TEMPLATE, NewArgs, ticket_adopt, ticket_new};
pub use order::parse_order;
pub(crate) use reassign::reassign_derived;
pub use reassign::{Why, reassign};
pub use run_checks::RunArgs;
pub use split::ticket_split;
pub use take::take;
pub use tick::{ModelWakes, TickChecks, tick};
pub use verify::{check_verify_fail_note, verify};

pub(crate) struct Me {
    pub(crate) name: String,
    pub(crate) role: Role,
    pub(crate) actor: Actor,
    /// The `State` of this agent's own item.
    pub(crate) state: Option<State>,
}

pub(crate) fn me_of(ac: &AgentCtx, world: &World) -> CbResult<Me> {
    let name = ac.name.to_string();
    let t = require_approved(world, &name, Some(&ac.ctx.cfg.initiative))?;
    Ok(Me {
        role: t.role,
        actor: Actor::Agent(t.role),
        state: world
            .items
            .get(&ac.agent.item_id)
            .and_then(|i| i.get(Field::State))
            .and_then(State::parse),
        name,
    })
}

pub(crate) fn load_world_cached(ac: &AgentCtx) -> CbResult<World> {
    let mut cache = ac.load_cache();
    let world = load_world(&ac.ctx, std::slice::from_ref(&ac.agent.item_id), &mut cache)?;
    ac.save_cache(&mut cache);
    Ok(world)
}

/// What a command on one ticket reads first ([`load_signed`]).
pub(crate) struct Loaded {
    pub(crate) world: World,
    pub(crate) me: Me,
    pub(crate) t: Ticket,
    /// The Status of the ticket as the command read it.
    pub(crate) from: Status,
}

/// The first reads of a command on one ticket: the world, the caller, the ticket, the check
/// that its Agent field is signed, its Status. The order is fixed, so the first failure is the
/// same in every command.
pub(crate) fn load_signed(ac: &AgentCtx, tref: &TicketRef) -> CbResult<Loaded> {
    let world = load_world_cached(ac)?;
    let me = me_of(ac, &world)?;
    let t = load_ticket(&ac.ctx.reader(), &world.trust, tref)?;
    t.check_agent_signed()?;
    let from = t.status()?;
    Ok(Loaded { world, me, t, from })
}

/// Remember a ticket and its new fields in the local cache, so that this agent's own next
/// `watch` does not report its own change as an event.
fn remember(ac: &AgentCtx, t: &Ticket, status: Status, agent: Option<&str>) {
    let mut cache = ac.load_cache();
    cache.index.tickets.insert(t.key(), t.item_id.to_string());
    cache.index.ticket_snaps.insert(
        t.item_id.to_string(),
        TicketSnap {
            status: Some(status.name().to_string()),
            agent: agent.map(str::to_string),
        },
    );
    ac.save_cache(&mut cache);
}

/// Write the Status of a ticket on the board. The table check is the caller's. The Status that
/// the command read is re-read right before the write ([`write_status`]).
fn set_status(ac: &AgentCtx, t: &Ticket, to: Status) -> CbResult<()> {
    write_status(ac, &t.item_id, &t.key(), t.status().ok(), to)
}

/// The one Status write behind every command that reads Status, decides and writes
/// (spec/board#concurrent-writers). `expected` is the Status the command read and judged. The item is
/// read again right before the write: when its Status is not `expected` any more, somebody else
/// moved the ticket meanwhile, and the write is refused with `status-changed-meanwhile` (nothing
/// is written). A Status that already is `to` is left as it is. The window that is left is the
/// round trip between this read and the write. `expected: None` (a new item, no Status read)
/// writes without the check.
pub(crate) fn write_status(
    ac: &AgentCtx,
    item_id: &crate::base::ItemId,
    key: &str,
    expected: Option<Status>,
    to: Status,
) -> CbResult<()> {
    if let Some(exp) = expected
        && check_status_unchanged(ac, item_id, key, exp, Some(to))? == StatusNow::AlreadyThere
    {
        return Ok(());
    }
    ac.ctx.board.write_status(ac.ctx.client(), item_id, to)?;
    Ok(())
}

/// The Status write of a command that has called [`check_status_unchanged`] before its signed
/// message: no second read.
pub(crate) fn set_select_status(
    ac: &AgentCtx,
    item_id: &crate::base::ItemId,
    to: Status,
) -> CbResult<()> {
    ac.ctx.board.write_status(ac.ctx.client(), item_id, to)?;
    Ok(())
}

/// Rule `item-archived` (spec/events#size-limits): GitHub refuses every field write to an
/// archived item. A command that merges a PR or posts a signed message before its field write
/// calls this first, so the refused write does not leave the command half done. `item` is the
/// item as read by id: the read returns an archived item, with `archived` set.
pub(crate) fn check_item_not_archived(
    item: &crate::items::ItemSnapshot,
    key: &str,
) -> Result<(), Refusal> {
    if !item.archived {
        return Ok(());
    }
    Err(Refusal::new(
        ids::ITEM_ARCHIVED,
        format!(
            "the board item {} of {key} is archived, so GitHub refuses every write to it. This command merged nothing and wrote nothing to the ticket. {}, then run the command again",
            item.id,
            crate::board::ARCHIVED_FIX
        ),
    ))
}

/// What [`check_status_unchanged`] found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StatusNow {
    /// The Status is still the one that the command read.
    Unchanged,
    /// The Status already is the wanted one: the write is not needed.
    AlreadyThere,
}

/// Read the item again and compare its Status with `expected`, the one the command judged.
/// `status-changed-meanwhile` when it moved. A command that posts a signed message before the
/// Status write calls this before the post, so a moved ticket gets no message. An item that is
/// archived is refused here too ([`check_item_not_archived`]): the same read says so.
pub(crate) fn check_status_unchanged(
    ac: &AgentCtx,
    item_id: &crate::base::ItemId,
    key: &str,
    expected: Status,
    wanted: Option<Status>,
) -> CbResult<StatusNow> {
    let now = ac.ctx.board.read_item(ac.ctx.client(), item_id)?;
    // the write that follows this guard would be refused: stop before the message or the merge
    check_item_not_archived(&now, key)?;
    let seen = now.get(Field::Status).and_then(Status::parse_board);
    if seen == Some(expected) {
        return Ok(StatusNow::Unchanged);
    }
    if wanted.is_some() && seen == wanted {
        return Ok(StatusNow::AlreadyThere);
    }
    Err(CbError::refused(
        ids::STATUS_CHANGED_MEANWHILE,
        format!(
            "{key} was {} when this command read it and is {} now: somebody moved it meanwhile. Read it again (`crewboard status`) and decide again; nothing was written",
            expected.name(),
            now.get(Field::Status).unwrap_or("without a Status")
        ),
    ))
}

fn post(
    ac: &AgentCtx,
    t: &Ticket,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
) -> CbResult<crate::ops::say::Posted> {
    post_with(ac, t, &SystemClock, to, kind, re, body)
}

/// The error of a step that failed after the signed post of a command: the text says that the
/// message is posted, and `finish` says what to do now. The kind of the error stays, so the exit
/// code stays. Without it the agent sees a plain error and cannot tell that the message counts.
fn after_post(e: CbError, posted: &crate::ops::say::Posted, finish: &str) -> CbError {
    use crate::base::BackendError as B;
    let wrap = |m: &str| {
        format!(
            "message {} is posted in {}#{}, but a later step failed: {m}. {finish}",
            posted.id, posted.repo, posted.issue
        )
    };
    match e {
        // the scope text has its own form: it goes after the words on the post, as one
        // configuration error (the exit code of a missing scope)
        CbError::Network(b @ B::InsufficientScopes { .. }) => CbError::Config(wrap(&b.to_string())),
        CbError::Refused(r) => CbError::refused(r.rule, wrap(&r.message)),
        CbError::Config(m) => CbError::Config(wrap(&m)),
        CbError::Usage(m) => CbError::Usage(wrap(&m)),
        CbError::Network(b) => CbError::Network(match b {
            B::Auth(m) => B::Auth(wrap(&m)),
            B::Network(m) => B::Network(wrap(&m)),
            B::GraphQl(m) => B::GraphQl(wrap(&m)),
            B::Shape(m) => B::Shape(wrap(&m)),
            B::PageLimit(m) => B::PageLimit(wrap(&m)),
            B::BudgetReserve(m) => B::BudgetReserve(wrap(&m)),
            B::ConflictExhausted(m) => B::ConflictExhausted(wrap(&m)),
            B::Http {
                status,
                message,
                accepted_permissions,
            } => B::Http {
                status,
                message: wrap(&message),
                accepted_permissions,
            },
            B::Refused(r) => B::Refused(crate::base::Refusal::new(r.rule, wrap(&r.message))),
            scopes @ B::InsufficientScopes { .. } => scopes,
        }),
    }
}

/// [`post`] with the time of `clock` in the signed header.
fn post_with(
    ac: &AgentCtx,
    t: &Ticket,
    clock: &dyn Clock,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
) -> CbResult<crate::ops::say::Posted> {
    let ts = format_ts(clock.now());
    send_signed(ac, &t.repo, t.issue, to, kind, re, body, &ts)
}

/// [`post`] for the message that is the result of the command (`take`, `block`, `ask`,
/// `unblock`): a message outside the replay window ends the command
/// ([`send_signed_checked`]). A post of `tick` or of a later step stays with [`post`], which
/// only warns: a wrong clock must not stop a tick in the middle.
fn post_checked(
    ac: &AgentCtx,
    t: &Ticket,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
) -> CbResult<crate::ops::say::Posted> {
    post_with_checked(ac, t, &SystemClock, to, kind, re, body)
}

/// [`post_checked`] with the time of `clock` in the signed header (`done`).
fn post_with_checked(
    ac: &AgentCtx,
    t: &Ticket,
    clock: &dyn Clock,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
) -> CbResult<crate::ops::say::Posted> {
    let ts = format_ts(clock.now());
    send_signed_checked(ac, &t.repo, t.issue, to, kind, re, body, &ts)
}

/// spec/events#unread-messages-on-a-ticket: refuse while a message for this agent is unread on the
/// ticket. Reads nothing new (the ticket's comments are loaded anyway) and never moves the cursor.
fn unread_guard(
    ac: &AgentCtx,
    world: &World,
    t: &Ticket,
    anyway: bool,
) -> CbResult<Option<String>> {
    let mine = t.agent() == Some(ac.name.as_str());
    // the ticket was loaded from the board: it is a ticket
    crate::unread::guard(ac, world, &t.comments, &t.tref(), mine, true, anyway)
}

fn to_agent(name: &str) -> CbResult<To> {
    Ok(To::Agent(AgentName::parse(name)?))
}

/// Set the label `agent: <new>` and remove the other agent labels. The label is a
/// help for people; the board field is the truth. A failed write is a warning line.
fn agent_label_lines(
    ac: &AgentCtx,
    repo: &str,
    issue: u64,
    existing: &[String],
    new: Option<&str>,
) -> String {
    match crate::labels::sync_agent_label(ac.ctx.client(), repo, issue, existing, new) {
        Ok(s) => s,
        Err(e) => format!("warning: the agent label of {repo}#{issue} was not updated: {e}\n"),
    }
}

/// `needs-owner` on or off. A failed write is a warning line.
fn needs_owner_lines(ac: &AgentCtx, repo: &str, issue: u64, on: bool) -> String {
    match crate::labels::set_needs_owner(ac.ctx.client(), repo, issue, on) {
        Ok(()) => format!(
            "label 'needs-owner' {}\n",
            if on { "set" } else { "removed" }
        ),
        Err(e) => {
            format!("warning: the label needs-owner of {repo}#{issue} was not updated: {e}\n")
        }
    }
}

/// The time of the question to the owner that is open on the ticket, if one is.
fn question_open_since(t: &Ticket) -> Option<String> {
    question_open(&t.msgs, t.agent()).map(|m| crate::clock::format_ts(m.created))
}

/// The label `needs-owner` follows the log: it goes when the ticket carries it and no question
/// to the owner is open (`still_open`). A ticket without the label costs no request.
fn sync_needs_owner(ac: &AgentCtx, t: &Ticket, still_open: bool) -> String {
    let labelled = t
        .info
        .labels
        .iter()
        .any(|l| l == crate::labels::NEEDS_OWNER);
    if labelled && !still_open {
        needs_owner_lines(ac, &t.repo, t.issue, false)
    } else {
        String::new()
    }
}

/// The facts for a transition, derived from the ticket and the actor.
fn facts(t: &Ticket, me: &Me, status: Status) -> TicketFacts {
    TicketFacts {
        // the signed log decides the assignee; a board `Agent` that it does not support counts
        // for nothing (the commands refuse that case first: `Ticket::check_agent_signed`)
        actor_is_assignee: t.agent() == Some(me.name.as_str()) && t.check_agent_signed().is_ok(),
        answer_after_block: answer_after_block(&t.msgs, status, t.agent()),
        own_block: if status == Status::Blocked {
            own_block_reason(&t.msgs, me.name.as_str())
        } else {
            BlockReason::Plain
        },
        split_off_proven: status == Status::Blocked
            && t.agent() == Some(me.name.as_str())
            && crate::ticket::split_off_proven(&t.info.body, &t.msgs, &me.name, &t.key()),
    }
}

/// The round limit stopped the ticket, and nothing released it (spec/tickets#round-limit): the
/// ticket does not go back to its agent. `take` and `done` of the assignee run this check, so an
/// old park message or a split before the stop opens no way around the owner.
fn check_not_stopped(t: &Ticket) -> Result<(), Refusal> {
    if !crate::ticket::round_limit_stopped(&t.msgs) {
        return Ok(());
    }
    Err(Refusal::new(
        ids::STATUS_ANSWER_MISSING,
        format!(
            "{} is stopped at the round limit (max_rounds of AUTHORITY.md): the owner decides, and the ticket does not go back to its agent before that. It needs an owner comment, or `crewboard unblock {}` or a reassign by the coordinator. Do not ask again and deliver no fix: wait for the answer and read it; take the ticket when it tells you to go on.",
            t.key(),
            t.issue
        ),
    ))
}

/// The checks of `verify` and `merge` before any read about the PR: a headless coordinator
/// never acts on a ticket with an open question to the owner. A coordinator's ticket in Review
/// needs a `done` that is not on the owner route. Then the writer, the status and the open
/// question ([`check_verify`]). `gate_failed` (`verify --fail`) leaves an open question alone.
fn check_verify_ticket(
    ac: &AgentCtx,
    t: &Ticket,
    from: Status,
    me: &Me,
    gate_failed: bool,
) -> CbResult<()> {
    let open_since = question_open_since(t);
    if ac.ctx.cd.is_headless()? {
        crate::headless::check_no_open_question_headless(&t.key(), open_since.is_some())?;
    }
    if from == Status::Review && me.actor.is_coordinator() {
        check_owner_route(t)?;
    }
    check_verify(
        from,
        me.actor,
        &t.key(),
        open_since.as_deref().filter(|_| !gate_failed),
    )?;
    Ok(())
}

/// Is the latest `done` of the ticket on the owner route?
fn check_owner_route(t: &Ticket) -> Result<(), Refusal> {
    let on_owner_route = t
        .agent()
        .and_then(|a| latest_done(&t.msgs, a))
        .is_some_and(|(m, _)| crate::ticket::owner_route_patch(&m.body).is_some());
    check_not_owner_route(&t.key(), on_owner_route)
}

/// Write a field of a ticket. The field-writer table checks `who` first ([`Board::write`]).
///
/// [`Board::write`]: crate::board::Board::write
fn write_work(
    ac: &AgentCtx,
    item_id: &crate::base::ItemId,
    field: Field,
    value: FieldValue<'_>,
    who: &WriteCtx,
) -> CbResult<()> {
    ac.ctx
        .board
        .write(ac.ctx.client(), ItemRef::work(item_id), field, value, who)
}

fn work_write_ctx(me: &Me, assigned: bool) -> WriteCtx {
    work_write_ctx_of(me.actor, assigned)
}

fn work_write_ctx_of(actor: Actor, assigned: bool) -> WriteCtx {
    WriteCtx {
        is_assigned: assigned,
        approved: true,
        ..WriteCtx::by(actor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::ItemSnapshot;
    use crate::services::ticket_loader::parse_issue;
    use serde_json::{Value, json};

    #[test]
    fn a_failure_after_the_post_names_the_message_and_keeps_its_exit_code() {
        use crate::base::BackendError as B;
        let posted = crate::ops::say::Posted {
            id: 41,
            url: String::new(),
            repo: "o/r".into(),
            issue: 7,
        };
        let finish = "To finish, run the same `crewboard take` command again";
        let errors = [
            CbError::refused(ids::STATUS_CHANGED_MEANWHILE, "moved"),
            CbError::config("moved"),
            CbError::usage("moved"),
            CbError::Network(B::Network("moved".into())),
            CbError::Network(B::GraphQl("moved".into())),
            CbError::Network(B::Auth("moved".into())),
            CbError::Network(B::Http {
                status: 502,
                message: "moved".into(),
                accepted_permissions: None,
            }),
            CbError::Network(B::InsufficientScopes {
                needed: vec!["project".into()],
                granted: vec![],
                other: vec![],
            }),
        ];
        for e in errors {
            let exit = e.exit();
            let got = after_post(e.clone(), &posted, finish);
            assert_eq!(got.exit(), exit, "{e}");
            let text = got.to_string();
            assert!(
                text.contains("message 41 is posted in o/r#7, but a later step failed: ")
                    && text.contains(finish),
                "{text}"
            );
        }
        // a missing scope: first that the message is posted, then the scope text
        let got = after_post(
            CbError::Network(B::InsufficientScopes {
                needed: vec!["project".into()],
                granted: vec![],
                other: vec![],
            }),
            &posted,
            finish,
        )
        .to_string();
        let (at, scope) = (
            got.find("message 41 is posted").unwrap(),
            got.find("project").unwrap(),
        );
        assert!(
            at < scope && !got.contains("Other GitHub GraphQL errors"),
            "{got}"
        );
        // a refusal keeps its rule, and the first error text stays in the new one
        let got = after_post(
            CbError::refused(ids::STATUS_CHANGED_MEANWHILE, "somebody moved it"),
            &posted,
            finish,
        );
        assert!(
            got.to_string()
                .starts_with("refused [rule=status-changed-meanwhile]: message 41 is posted")
                && got.to_string().contains("somebody moved it"),
            "{got}"
        );
    }

    fn issue_json() -> Value {
        json!({"node_id": "I_x", "number": 12, "title": "t", "body": null, "state": "open",
               "labels": [{"name": "crew:work"}, {"name": "other"}]})
    }

    #[test]
    fn facts_come_from_the_ticket_and_not_from_flags() {
        // answer_after_block is false without a blocking message, whatever the status says
        let t = Ticket {
            repo: "a/b".into(),
            issue: 1,
            item_id: "PVTI_1".into(),
            item: ItemSnapshot {
                archived: false,
                id: "PVTI_1".into(),
                updated_at: "x".into(),
                item_type: "ISSUE".into(),
                project_number: Some(15),
                issue_state: None,
                fields: [
                    ("Status".to_string(), "Blocked".to_string()),
                    ("Agent".to_string(), "hermes@b".to_string()),
                ]
                .into_iter()
                .collect(),
            },
            info: parse_issue(&issue_json()).unwrap(),
            comments: vec![],
            late: vec![],
            msgs: vec![crate::ticket::VMsg {
                ts: String::new(),
                comment_id: 1,
                created: 1,
                sender: crate::ticket::Sender::Agent {
                    name: "boss@a".into(),
                    role: Role::Coordinator,
                },
                to: "hermes@b".into(),
                kind: Some(Kind::Request),
                re: Re::None,
                body: crate::protocol::acts::assignment_body(
                    "t", "a/b#1", "PVTI_1", None, None, "",
                ),
            }],
        };
        let me = Me {
            name: "hermes@b".into(),
            role: Role::Dev,
            actor: Actor::Agent(Role::Dev),
            state: Some(State::Active),
        };
        let f = facts(&t, &me, Status::Blocked);
        assert!(f.actor_is_assignee && !f.answer_after_block);
        let other = Me {
            name: "codex@c".into(),
            ..me
        };
        assert!(!facts(&t, &other, Status::Blocked).actor_is_assignee);
        assert_eq!(t.status().unwrap(), Status::Blocked);
        // the board Agent without a signed assignment is nobody's right
        let unsigned = Ticket { msgs: vec![], ..t };
        assert!(!facts(&unsigned, &me_again(), Status::Blocked).actor_is_assignee);
        assert_eq!(
            unsigned.check_agent_signed().unwrap_err().rule,
            "ticket-agent-not-signed"
        );
    }

    fn me_again() -> Me {
        Me {
            name: "hermes@b".into(),
            role: Role::Dev,
            actor: Actor::Agent(Role::Dev),
            state: Some(State::Active),
        }
    }
}
