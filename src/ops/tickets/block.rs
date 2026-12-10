//! `block`, `unblock` and `ask`: a ticket waits for an answer, or an open question gets its answer.

use super::in_progress::write_idle_when_free;
use super::{
    Loaded, after_post, check_status_unchanged, facts, load_signed, load_world_cached, me_of,
    needs_owner_lines, post_checked, remember, set_select_status, to_agent, unread_guard,
};
use crate::base::ids;
use crate::error::{CbError, CbResult};
use crate::headless::UAct;
use crate::ops::{AgentCtx, parse_issue_arg};
use crate::protocol::acts::withdraw_body;
use crate::protocol::names::{Kind, Re, To};
use crate::rules::Role;
use crate::rules::status::{Status, ask_moves_to, check_ask, check_status_transition};
use crate::services::ticket_loader::load_ticket;
use crate::ticket::{Sender, VMsg, answer_after_block, blocked_by_owner_question};

/// The end of the text when only the idle write failed after the post.
const DOING_NOT_WRITTEN: &str =
    "The ticket is Blocked; only the field Doing of the agent item is not written";

/// `block <issue> --why ...` (dev).
pub fn block(ac: &AgentCtx, issue_arg: &str, reason: &str, anyway: bool) -> CbResult<String> {
    let tref = parse_issue_arg(issue_arg, &ac.ctx.cfg.repos)?;
    if reason.trim().is_empty() {
        return Err(CbError::refused(
            ids::BLOCK_NEEDS_REASON,
            "block needs a reason (--why)",
        ));
    }
    crate::ops::say::check_free_text(Kind::Blocked, reason.trim())?;
    let world = load_world_cached(ac)?;
    let me = me_of(ac, &world)?;
    let t = load_ticket(&ac.ctx.reader(), &world.trust, &tref)?;
    t.check_agent_signed()?;
    let unread_line = unread_guard(ac, &world, &t, anyway)?;
    let unread_note = crate::unread::note(unread_line.as_deref());
    let from = t.status()?;
    let tr = facts(&t, &me, from).plain();
    check_status_transition(Some(from), Status::Blocked, me.actor, &tr)?;
    // A ticket that was moved since it was read gets no message.
    check_status_unchanged(ac, &t.item_id, &t.key(), from, None)?;
    let posted = post_checked(
        ac,
        &t,
        To::Coordinator,
        Kind::Blocked,
        Re::None,
        &crate::unread::with_override(reason.trim(), unread_line.as_deref()),
    )?;
    // From here on the message is posted. A later failure says so, and how to finish.
    set_select_status(ac, &t.item_id, Status::Blocked).map_err(|e| {
        after_post(
            e,
            &posted,
            "The ticket is not Blocked. To finish, run the same `crewboard block` command again (it posts the message again)",
        )
    })?;
    write_idle_when_free(ac, &world, &t).map_err(|e| after_post(e, &posted, DOING_NOT_WRITTEN))?;
    remember(ac, &t, Status::Blocked, t.agent());
    Ok(format!(
        "{} blocked; message {} ({})\n{unread_note}",
        t.key(),
        posted.id,
        posted.url
    ))
}

/// What `unblock` posts: the text, and whether it withdraws an open question to the owner.
#[derive(Debug, PartialEq, Eq)]
struct UnblockPlan {
    body: String,
    withdraws: bool,
}

/// The answer that `unblock` posts. When the latest blocking message is a question to the owner,
/// a plain answer would not unblock the ticket (`answer_after_block`), so the answer withdraws the
/// question with the line that `protocol::acts` writes. The same holds for a ticket that the
/// round limit stopped (spec/tickets#round-limit). Otherwise it is the plain answer.
fn plan_unblock(
    msgs: &[VMsg],
    assignee: &str,
    text: &str,
    unread_line: Option<&str>,
) -> UnblockPlan {
    // A ticket that the round limit stopped is released only by an answer that withdraws the
    // question, also when a `blocked` message of the agent is the latest blocking message.
    let withdraws =
        blocked_by_owner_question(msgs, Some(assignee)) || crate::ticket::round_limit_stopped(msgs);
    let text = if withdraws {
        withdraw_body(text.trim())
    } else {
        text.trim().to_string()
    };
    UnblockPlan {
        body: crate::unread::with_override(&text, unread_line),
        withdraws,
    }
}

/// Does the message that `unblock` is about to post unblock the ticket? It runs
/// `answer_after_block` on the messages and the new one, so `unblock` never says "unblocked"
/// for a message that `take` would not accept.
fn plan_unblocks(msgs: &[VMsg], me: &str, role: Role, assignee: &str, body: &str) -> bool {
    let mut all = msgs.to_vec();
    all.push(VMsg {
        comment_id: u64::MAX,
        created: 0,
        ts: String::new(),
        sender: Sender::Agent {
            name: me.to_string(),
            role,
        },
        to: assignee.to_string(),
        kind: Some(Kind::Answer),
        re: Re::None,
        body: body.to_string(),
    });
    answer_after_block(&all, Status::Blocked, Some(assignee))
}

/// `unblock <issue> [--body ...]` (coordinator): post the signed `kind=answer` to the
/// assignee of a Blocked ticket, so that `take` resumes it. The posting is the one of `say`. When
/// an open question to the owner blocks the ticket, the answer also withdraws that question: a
/// plain answer does not unblock it.
pub fn unblock(
    ac: &AgentCtx,
    issue_arg: &str,
    body: Option<String>,
    anyway: bool,
) -> CbResult<String> {
    let tref = parse_issue_arg(issue_arg, &ac.ctx.cfg.repos)?;
    if let Some(b) = &body {
        crate::ops::unattended::check_no_stamp_line(ac, b)?;
    }
    // the reader of the line decides: a body with the line `withdraws: question` reads as an
    // answer that takes a question to the owner back
    let body_withdraws = body.as_deref().is_some_and(|b| {
        crate::protocol::acts::parse(Some(Kind::Answer), b)
            == crate::protocol::acts::Act::WithdrawsQuestion
    });
    let Loaded { world, me, t, from } = load_signed(ac, &tref)?;
    // The unattended coordinator (a headless config dir): its mode and its budget, then the
    // signed log of the ticket. It never releases a ticket that waits for the owner.
    let unattended = crate::ops::unattended::admit(ac, &world, UAct::Unblock)?;
    let assignee = t.agent().map(str::to_string);
    crate::rules::status::check_unblock(from, me.actor, assignee.is_some())?;
    let assignee = assignee.unwrap_or_default();
    if unattended && body_withdraws {
        return Err(crate::headless::unattended_refusal(
            "the answer has the line `withdraws: question`; a question to the owner stays open until the owner answers or the interactive coordinator withdraws it",
        )
        .into());
    }
    if unattended {
        crate::ops::unattended::check_ticket(ac, UAct::Unblock, &t, None)?;
    }
    let unread_line = unread_guard(ac, &world, &t, anyway)?;
    let unread_note = crate::unread::note(unread_line.as_deref());
    let text = body
        .filter(|b| !b.trim().is_empty())
        .unwrap_or_else(|| format!("resume allowed: run take {}", tref.issue));
    let plan = plan_unblock(&t.msgs, &assignee, &text, unread_line.as_deref());
    if unattended && plan.withdraws {
        return Err(crate::headless::unattended_refusal(&format!(
            "this unblock of {} would withdraw a question to the owner or release a stop at the round limit",
            t.key()
        ))
        .into());
    }
    if !plan_unblocks(&t.msgs, &me.name, me.role, &assignee, &plan.body) {
        return Err(CbError::refused(
            ids::UNBLOCK_NOT_EFFECTIVE,
            format!(
                "{} stays Blocked: the answer would not satisfy `take` (nothing was written)",
                t.key()
            ),
        ));
    }
    let posted = post_checked(
        ac,
        &t,
        to_agent(&assignee)?,
        Kind::Answer,
        Re::None,
        &plan.body,
    )?;
    let what = if plan.withdraws {
        "unblocked: the open question to the owner is withdrawn;"
    } else {
        "unblocked:"
    };
    Ok(format!(
        "{} {what} answer to {assignee} as comment {} in {}#{}\nref: #{}/c-{}\n{}\n{unread_note}",
        t.key(),
        posted.id,
        posted.repo,
        posted.issue,
        posted.issue,
        posted.id,
        posted.url
    ))
}

/// `ask <issue> --body ...` (coordinator or dev): a question to the owner and the label
/// `needs-owner`. The assignee's ticket that is In Progress also moves to Blocked, so the agent
/// is free for its next ticket; any other status stays.
pub fn ask(ac: &AgentCtx, issue_arg: &str, question: &str, anyway: bool) -> CbResult<String> {
    let tref = parse_issue_arg(issue_arg, &ac.ctx.cfg.repos)?;
    if question.trim().is_empty() {
        return Err(CbError::refused(
            ids::ASK_NEEDS_TEXT,
            "ask needs the question (--body or --body-file)",
        ));
    }
    crate::ops::unattended::check_no_stamp_line(ac, question)?;
    let Loaded { world, me, t, from } = load_signed(ac, &tref)?;
    // The unattended coordinator may ask the owner: the question takes the ticket from it.
    let unattended = crate::ops::unattended::admit(ac, &world, UAct::Ask)?;
    let is_assignee = t.agent() == Some(me.name.as_str());
    check_ask(&t.key(), me.actor, is_assignee, from)?;
    if unattended {
        crate::ops::unattended::check_ticket(ac, UAct::Ask, &t, None)?;
    }
    let unread_line = unread_guard(ac, &world, &t, anyway)?;
    let unread_note = crate::unread::note(unread_line.as_deref());
    let moves_to = ask_moves_to(from, is_assignee);
    // The one escape of the write cap of a wake (spec/agents#write-cap-per-wake): one question
    // to the owner per wake on a ticket assigned to the agent, in any status. An In Progress
    // ticket moves to Blocked; any other keeps its status. The cap ends in a question, not in
    // silence.
    if is_assignee {
        ac.ctx.client().open_write_cap_escape();
    }
    let body = crate::unread::with_override(question.trim(), unread_line.as_deref());
    if moves_to.is_some() {
        check_status_unchanged(ac, &t.item_id, &t.key(), from, None)?;
    }
    let posted = post_checked(ac, &t, To::Owner, Kind::Question, Re::None, &body)?;
    let mut out = format!(
        "{} question {} ({}); label needs-owner\n",
        t.key(),
        posted.id,
        posted.url
    );
    // The label comes right after the post: nothing adds a missing label later, so a failed
    // Status or idle write below must not leave an open question without it.
    let label = needs_owner_lines(ac, &t.repo, t.issue, true);
    if let Some(to) = moves_to {
        // The question is posted and has its label. A later failure says so, and how to finish.
        set_select_status(ac, &t.item_id, to).map_err(|e| {
            after_post(
                e,
                &posted,
                &format!(
                    "The question to the owner stands, but the ticket is not {}. To finish, run the same `crewboard ask` command again (it posts the question again)",
                    to.name()
                ),
            )
        })?;
        write_idle_when_free(ac, &world, &t)
            .map_err(|e| after_post(e, &posted, DOING_NOT_WRITTEN))?;
        remember(ac, &t, to, t.agent());
        out.push_str(&format!("Status {}\n", to.name()));
    }
    out.push_str(&unread_note);
    out.push_str(&label);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::msg;

    const DEV: &str = "hermes@b";

    fn agent(name: &str, role: Role) -> Sender {
        Sender::Agent {
            name: name.to_string(),
            role,
        }
    }

    fn question(id: u64) -> VMsg {
        msg(
            id,
            agent(DEV, Role::Dev),
            "owner",
            Some(Kind::Question),
            "Which layout?",
        )
    }

    fn blocked(id: u64) -> VMsg {
        msg(
            id,
            agent(DEV, Role::Dev),
            "coordinator",
            Some(Kind::Blocked),
            "stuck",
        )
    }

    #[test]
    fn an_owner_question_is_unblocked_by_an_answer_with_the_withdraws_line() {
        let msgs = [question(1)];
        let plan = plan_unblock(&msgs, DEV, "resume allowed: run take 7", None);
        assert!(plan.withdraws);
        assert!(plan.body.starts_with("resume allowed: run take 7\n"));
        assert!(
            plan.body
                .lines()
                .any(|l| l == crate::protocol::acts::WITHDRAWS_QUESTION_LINE)
        );
        assert!(plan_unblocks(
            &msgs,
            "claude@a",
            Role::Coordinator,
            DEV,
            &plan.body
        ));
        // the unread override line stays and the withdraws line stays a line of its own
        let plan = plan_unblock(&msgs, DEV, "go", Some("override: x"));
        assert!(plan.body.ends_with("\noverride: x"));
        assert!(plan_unblocks(
            &msgs,
            "claude@a",
            Role::Coordinator,
            DEV,
            &plan.body
        ));
    }

    #[test]
    fn a_plain_block_is_unblocked_by_a_plain_answer() {
        let msgs = [blocked(1)];
        let plan = plan_unblock(&msgs, DEV, " go on ", None);
        assert_eq!(
            plan,
            UnblockPlan {
                body: "go on".into(),
                withdraws: false
            }
        );
        assert!(plan_unblocks(
            &msgs,
            "claude@a",
            Role::Coordinator,
            DEV,
            &plan.body
        ));
        // a question that a later block follows is a plain block again
        let msgs = [question(1), blocked(2)];
        assert!(!plan_unblock(&msgs, DEV, "go", None).withdraws);
        // the latest block is the question
        let msgs = [blocked(1), question(2)];
        assert!(plan_unblock(&msgs, DEV, "go", None).withdraws);
    }

    #[test]
    fn a_ticket_that_the_round_limit_stopped_is_unblocked_by_a_withdrawn_question() {
        use crate::protocol::acts::{round_limit_case, round_limit_question};
        let coord = || agent("claude@a", Role::Coordinator);
        let report = msg(
            1,
            coord(),
            DEV,
            Some(Kind::Report),
            &format!(
                "verify: fail\nfailed: x\ncase: {}\n",
                round_limit_case(2, 2)
            ),
        );
        let round_question = msg(
            2,
            coord(),
            "owner",
            Some(Kind::Question),
            &round_limit_question(2, 2, "u"),
        );
        // the usual stop: the question is the latest blocking message
        let msgs = [report.clone(), round_question.clone()];
        assert!(plan_unblock(&msgs, DEV, "go", None).withdraws);
        // a `blocked` message of the agent after the question: a plain answer would say
        // "unblocked" and release nothing, so the answer still withdraws
        let msgs = [report.clone(), round_question, blocked(3)];
        let plan = plan_unblock(&msgs, DEV, "go", None);
        assert!(plan.withdraws);
        assert!(plan_unblocks(
            &msgs,
            "claude@a",
            Role::Coordinator,
            DEV,
            &plan.body
        ));
        let mut after = msgs.to_vec();
        after.push(msg(4, coord(), DEV, Some(Kind::Answer), &plan.body));
        assert!(!crate::ticket::round_limit_stopped(&after));
        // the stop whose question was not posted
        assert!(plan_unblock(&[report, blocked(3)], DEV, "go", None).withdraws);
    }

    #[test]
    fn a_plain_answer_to_an_owner_question_is_not_effective() {
        // the control of the check itself: the plain text does not satisfy answer_after_block
        let msgs = [question(1)];
        assert!(!plan_unblocks(
            &msgs,
            "claude@a",
            Role::Coordinator,
            DEV,
            "go on"
        ));
        // and a dev message never does, whatever it says
        let with_line = crate::protocol::acts::withdraw_body("go");
        assert!(!plan_unblocks(
            &msgs,
            "hermes@b",
            Role::Dev,
            DEV,
            &with_line
        ));
        assert!(plan_unblocks(
            &msgs,
            "claude@a",
            Role::Coordinator,
            DEV,
            &with_line
        ));
    }
}
