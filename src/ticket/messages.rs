use super::*;
use crate::comments::Comment;
use crate::config::BoardConfig;
use crate::protocol::header::Message;
use crate::protocol::names::{Kind, Re};
use crate::protocol::replay::{Replay, Seen};
use crate::registry::signed::{self, Copies, Joins, Signed, Signer, Why};
use crate::registry::{CREW_PREFIX, Trust, TrustSpan};
use crate::rules::status::{BlockReason, Status};
use crate::rules::{Actor, Role};
use std::collections::HashSet;

/// Who wrote a verified comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    /// The owner (a comment of the owner's account without a crew header).
    Owner,
    Agent {
        name: String,
        role: Role,
    },
}

impl Sender {
    pub fn actor(&self) -> Actor {
        match self {
            Sender::Owner => Actor::Owner,
            Sender::Agent { role, .. } => Actor::Agent(*role),
        }
    }
}

/// A comment that is valid: by the owner without a header, or a signed message of a trusted
/// agent that was not edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VMsg {
    pub comment_id: u64,
    /// Creation time of the comment (GitHub's clock), Unix seconds.
    pub created: i64,
    /// The signed `ts` of the header (empty for an owner comment).
    pub ts: String,
    pub sender: Sender,
    pub to: String,
    /// `None` for an owner comment.
    pub kind: Option<Kind>,
    pub re: Re,
    pub body: String,
}

/// Keep what is valid, in comment order. Foreign authors, edited messages (an owner comment
/// counts unless somebody but the owner edited it), bad signatures and untrusted senders are
/// dropped here (`watch` reports them as security events). A signed message counts only from
/// the account that the approval bound to its sender. So is a copy: a later comment with the
/// same sender and signature as an earlier valid one ([`Seen`]). The rules are the ones of
/// [`signed::check`]; the copy set covers `comments`, what the caller passes.
pub fn verified_messages(comments: &[Comment], cfg: &BoardConfig, trust: &Trust) -> Vec<VMsg> {
    verified_messages_from(comments, cfg, trust, Seen::default())
}

/// [`verified_messages`] with a copy set that starts from `seen` (the memory of the host,
/// [`crate::state::SignatureMemory`]): a copy whose original is not in `comments` is a copy too.
pub fn verified_messages_from(
    comments: &[Comment],
    cfg: &BoardConfig,
    trust: &Trust,
    mut seen: Seen,
) -> Vec<VMsg> {
    let mut sorted: Vec<&Comment> = comments.iter().collect();
    sorted.sort_by_key(|c| c.id);
    let mut out = Vec::new();
    let group = cfg.maintainers();
    for c in sorted {
        if c.body.starts_with(CREW_PREFIX) {
            if c.edited() {
                continue;
            }
            let Ok(msg) = Message::parse(&c.body) else {
                continue;
            };
            let checked = signed::check(
                c,
                msg,
                cfg,
                trust,
                Joins::AsMessage,
                Copies::Seen(&mut seen),
            );
            if let Ok(Signed {
                msg,
                by: Signer::Agent(sender),
            }) = checked
            {
                out.push(agent_msg(c, msg, sender));
            }
        } else if crate::registry::standing_of(&group, c).grants() {
            // A maintainer comment (spec/security-details#maintainers) is the owner's word for the group. One
            // that anyone but its author edited is not (spec/security-details#edited-owner-comments);
            // `watch` reports it.
            if c.edit_facts().untrusted_editor().is_some() {
                continue;
            }
            out.push(VMsg {
                comment_id: c.id,
                created: c.created_epoch,
                ts: String::new(),
                sender: Sender::Owner,
                to: "coordinator".into(),
                kind: None,
                re: Re::None,
                body: c.body.clone(),
            });
        }
    }
    out
}

/// The comments of a ticket that say nothing a reader can trust and that may hide a signed
/// message: a comment with a crew header that is no verified message (`msgs`, from
/// [`verified_messages`] over the same comments), and a comment that was edited and is no
/// verified message. An edit can take the header away, so the header alone does not find an
/// edited message. An owner comment that only the owner edited is a verified message and is not
/// listed. The ids, in comment order. Pure.
pub fn unverified_comments(comments: &[Comment], msgs: &[VMsg]) -> Vec<u64> {
    let verified: HashSet<u64> = msgs.iter().map(|m| m.comment_id).collect();
    let mut ids: Vec<u64> = comments
        .iter()
        .filter(|c| !verified.contains(&c.id))
        .filter(|c| c.body.starts_with(CREW_PREFIX) || c.edited())
        .map(|c| c.id)
        .collect();
    ids.sort_unstable();
    ids
}

/// Signed messages that are valid in every way but the replay window (`TooOld` or `FromFuture`):
/// not edited, from an agent trusted at that comment, by the account that the approval bound to
/// it, with a signature that verifies, and no copy: no earlier comment of the list carries the
/// same sender and signature. Such a message was posted by its sender with a wrong time (a
/// replay repeats an older signature). It answers one question only: did the sender post this
/// already (a report to the owner, [`crate::audit::reported_events`]; a note or an ack that a
/// duty posts once)? It is never a ticket act or an answer to the owner: every command that
/// decides or writes reads [`verified_messages`]. One reader counts such a message as what it
/// says: `retro` ([`crate::retro`]), which only reports and gives the message no authority.
pub fn out_of_window_messages(comments: &[Comment], cfg: &BoardConfig, trust: &Trust) -> Vec<VMsg> {
    let mut sorted: Vec<&Comment> = comments
        .iter()
        .filter(|c| c.body.starts_with(CREW_PREFIX))
        .collect();
    sorted.sort_by_key(|c| c.id);
    let mut out = Vec::new();
    // every signature seen so far, also of an edited or a refused comment
    let mut signatures: HashSet<(String, String)> = HashSet::new();
    for c in sorted {
        let Ok(msg) = Message::parse(&c.body) else {
            continue;
        };
        let first = signatures.insert((msg.header.from.to_string(), msg.header.sig.clone()));
        if !first || c.edited() {
            continue;
        }
        // Valid in every way but the window: the check refuses it for the window alone.
        let checked = signed::check(c, msg, cfg, trust, Joins::AsMessage, Copies::ByReader);
        if let Err(r) = checked
            && let Why::Window(Replay::TooOld { .. } | Replay::FromFuture { .. }, sender) = r.why
        {
            out.push(agent_msg(c, r.msg, sender));
        }
    }
    out
}

/// The [`VMsg`] of a signed message that `sender` sent in the comment `c`.
fn agent_msg(c: &Comment, msg: Message, sender: &TrustSpan) -> VMsg {
    VMsg {
        comment_id: c.id,
        created: c.created_epoch,
        ts: msg.header.ts.to_string(),
        sender: Sender::Agent {
            name: sender.name.to_string(),
            role: sender.role,
        },
        to: msg.header.to.to_string(),
        kind: Some(msg.header.kind),
        re: msg.header.re,
        body: msg.body,
    }
}

impl VMsg {
    /// What the message means ([`crate::protocol::acts::parse`]): the one reader of message acts.
    pub fn act(&self) -> Act {
        crate::protocol::acts::parse(self.kind, &self.body)
    }
}

fn is_owner(m: &VMsg) -> bool {
    m.sender == Sender::Owner
}

/// A `kind=question` addressed to the owner that counts on a ticket: its sender is a coordinator
/// or the assignee. A question of another dev agent opens nothing and blocks nothing.
fn is_owner_question(m: &VMsg, assignee: Option<&str>) -> bool {
    m.kind == Some(Kind::Question)
        && m.to == "owner"
        && match &m.sender {
            Sender::Agent { name, role } => {
                *role == Role::Coordinator || assignee == Some(name.as_str())
            }
            Sender::Owner => false,
        }
}

/// Is `m` a coordinator `kind=answer` that withdraws the question?
pub fn withdraws_question(m: &VMsg) -> bool {
    m.sender.actor().is_coordinator() && m.act() == Act::WithdrawsQuestion
}

/// Does `m` close an open question to the owner? An owner message does, and so does a coordinator
/// `answer` that [`withdraws_question`]. The same two release a ticket that the round limit
/// stopped ([`super::fold_rounds`]).
pub fn closes_question(m: &VMsg) -> bool {
    is_owner(m) || withdraws_question(m)
}

/// spec/tickets#status-flow-and-writers: the question to the owner that is open on the ticket.
/// It is the latest `kind=question` to the owner, and no owner message (a headerless comment of
/// the owner account) and no coordinator `answer` with the line `withdraws: question` comes
/// after it. Only a question of the assignee or of a coordinator counts. A plain answer of the coordinator or any message of a dev agent does not close it.
pub fn question_open<'a>(msgs: &'a [VMsg], assignee: Option<&str>) -> Option<&'a VMsg> {
    let at = msgs.iter().rposition(|m| is_owner_question(m, assignee))?;
    msgs[at + 1..]
        .iter()
        .all(|m| !closes_question(m))
        .then(|| &msgs[at])
}

/// Does an answer follow the message at position `at`? An answer is an owner message or a
/// coordinator `kind=answer` that [`withdraws_question`]: the two that close a question to the
/// owner ([`question_open`]).
pub fn answered_after(msgs: &[VMsg], at: usize) -> bool {
    msgs.get(at + 1..)
        .is_some_and(|rest| rest.iter().any(closes_question))
}

/// spec/tickets#status-flow-and-writers: was an answer posted after the message that blocked the
/// ticket?
///
/// - `Blocked`: the latest of the `kind=blocked` and `kind=question` (to the owner) messages
///   counts. After a `blocked`: an owner message or a coordinator `kind=answer`. After a
///   `question`: an owner message or a coordinator `answer` that [`withdraws_question`].
/// - any other status, or no blocking message at all: `false` (nothing to answer).
pub fn answer_after_block(msgs: &[VMsg], status: Status, assignee: Option<&str>) -> bool {
    if status != Status::Blocked {
        return false;
    }
    let Some(at) = latest_block(msgs, assignee) else {
        return false;
    };
    let accepts: fn(&VMsg) -> bool = if is_owner_question(&msgs[at], assignee) {
        closes_question
    } else {
        |m| is_owner(m) || (m.sender.actor().is_coordinator() && m.kind == Some(Kind::Answer))
    };
    msgs[at + 1..].iter().any(accepts)
}

/// The position of the latest blocking message: a `kind=blocked` or an owner question that counts
/// ([`is_owner_question`]).
fn latest_block(msgs: &[VMsg], assignee: Option<&str>) -> Option<usize> {
    msgs.iter()
        .rposition(|m| m.kind == Some(Kind::Blocked) || is_owner_question(m, assignee))
}

/// Is the latest blocking message of the ticket a question to the owner? Then a plain coordinator
/// answer does not unblock it: it needs an owner message or an answer that [`withdraws_question`].
/// Use it only for a Blocked ticket; it reads the messages and not the status.
pub fn blocked_by_owner_question(msgs: &[VMsg], assignee: Option<&str>) -> bool {
    latest_block(msgs, assignee).is_some_and(|at| is_owner_question(&msgs[at], assignee))
}

/// A coordinator `kind=info` message follows the latest `blocked` message. An `info`
/// does not unblock a ticket; the dev's `take` names this case in its refusal.
pub fn info_after_block(msgs: &[VMsg]) -> bool {
    let Some(at) = msgs.iter().rposition(|m| m.kind == Some(Kind::Blocked)) else {
        return false;
    };
    msgs[at + 1..]
        .iter()
        .any(|m| m.sender.actor().is_coordinator() && m.kind == Some(Kind::Info))
}

/// The reason of a `kind=blocked` message: a park (`parked for #<n>: <reason>`) or a plain block.
pub fn block_reason_of(m: &VMsg) -> BlockReason {
    match m.act() {
        Act::Parked { for_issue } => BlockReason::Parked { for_issue },
        _ => BlockReason::Plain,
    }
}

/// spec/tickets#status-flow-and-writers: is the ticket parked by `agent`? True (with the number of
/// the interrupting ticket) when the latest `blocked` message was written by `agent` itself and is
/// a "parked for #N" message. A park message of another agent, or an older park followed by a
/// normal block, does not count.
pub fn parked_for(msgs: &[VMsg], agent: &str) -> Option<u64> {
    match own_block_reason(msgs, agent) {
        BlockReason::Parked { for_issue } => Some(for_issue),
        BlockReason::Plain => None,
    }
}

/// The reason of the latest `blocked` message when `agent` wrote it; [`BlockReason::Plain`] for a
/// block of another sender or no block at all.
pub fn own_block_reason(msgs: &[VMsg], agent: &str) -> BlockReason {
    let Some(last) = msgs.iter().rev().find(|m| m.kind == Some(Kind::Blocked)) else {
        return BlockReason::Plain;
    };
    match &last.sender {
        Sender::Agent { name, .. } if name == agent => block_reason_of(last),
        _ => BlockReason::Plain,
    }
}

/// The link line that `ticket split` appends to the old body (spec/tickets#ticket-split).
pub fn split_line(key: &str, title: &str) -> String {
    format!("Split off: {key} - {title}")
}

/// The `(key, title)` of every `Split off:` line of a ticket body.
pub fn split_off_lines(body: &str) -> Vec<(String, String)> {
    body.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("Split off: ")?;
            let (key, t) = rest.split_once(" - ")?;
            Some((key.trim().to_string(), t.trim().to_string()))
        })
        .collect()
}

/// The signed note that `ticket split` posts on the old ticket (spec/tickets#ticket-split).
pub fn split_note(old_key: &str, new_key: &str, title: &str) -> String {
    format!(
        "The scope of {old_key} shrank. The open part moved to {new_key} ({title}), which is in your queue.\nRun `done {old_key} --pr <PR>` for the finished part. No `take` is needed, whatever the status of {old_key} is.\n"
    )
}

/// Is `m` the split note of the coordinator for `new_key`, sent to `agent`? The sender is
/// checked by the signature (`verified_messages`) and by its role.
pub fn is_split_note(m: &VMsg, agent: &str, old_key: &str, new_key: &str) -> bool {
    m.kind == Some(Kind::Info)
        && m.sender.actor().is_coordinator()
        && m.to == agent
        && m.body.contains(&format!(
            "The scope of {old_key} shrank. The open part moved to {new_key} ("
        ))
}

/// Did a coordinator split this ticket? The body has a `Split off: <key> - ...`
/// line AND a signed split note of a coordinator for the same `<key>` is on the ticket. The
/// body line alone proves nothing: anyone who can edit the issue can write it. The note is
/// signed, so only a trusted coordinator makes it. Pure.
pub fn split_off_proven(body: &str, msgs: &[VMsg], agent: &str, old_key: &str) -> bool {
    split_off_lines(body)
        .iter()
        .any(|(key, _)| msgs.iter().any(|m| is_split_note(m, agent, old_key, key)))
}
