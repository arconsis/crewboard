//! The one check of a signed comment: is this comment a message of the agent that it names?
//!
//! Every reader of signed comments asks [`check`]: `watch` and the copy map ([`crate::events`]),
//! the ticket log and the late messages ([`crate::ticket`]), the selftest pings, `audit`
//! ([`crate::audit`]) and the replay of the registry log ([`crate::registry::resolve`]). A reader
//! decides what a refusal means for it (a security event, a silent drop); it does not decide what
//! is valid. The rules, in the order of the check (the first one that fails is the reason):
//!
//! 1. The comment was never edited (spec/messages#signature).
//! 2. A join request (registry issue, `kind=request`, `to=owner`, with the lines `item=` and
//!    `key=`) is signed by the key that it carries, and then is inside the replay window; the
//!    registry decides later ([`Joins`]). A `request` to the owner without these lines is a
//!    message like any other.
//! 3. Any other message names an agent with a span of the registry log that covers the comment
//!    ([`Senders`]). While the log is replayed, that is the agent with an open span at that
//!    point of the log ([`OpenSpans`]).
//! 4. The author is the account that the approval bound to that agent
//!    (spec/identity#author-and-signature).
//! 5. The signature verifies with the key of the join, under the current or a former name of
//!    the repo (spec/messages#repository-moves).
//! 6. The signed `ts` is inside the replay window (spec/messages#replay-window).
//! 7. No earlier valid comment carries the same sender and signature ([`Copies`]).
//!
//! The readers differ in two of the rules, and each difference is a value of [`Joins`] or
//! [`Copies`] that the reader names. The table `signed_verdicts.txt` pins what every reader
//! says to each kind of comment.
//!
//! Not here: the foreign-author gate, which runs before the header is read
//! ([`crate::events::is_foreign`] for `watch`, and the same rule in `audit`), and
//! `doctor --repo-move`, which asks another question (under which repo name does a signature
//! verify).

use crate::comments::Comment;
use crate::config::BoardConfig;
use crate::protocol::ProtocolError;
use crate::protocol::header::Message;
use crate::protocol::replay::{Replay, Seen};
use crate::registry::{
    JoinInfo, Registry, Trust, TrustSpan, join_replay, join_shaped, verify_join,
};
use ssh_key::PublicKey;
use std::borrow::Cow;
use std::collections::HashMap;

/// An agent as it was when a comment was written: the account that the approval bound, the key
/// of its join, and `who`, what the reader keeps of it.
pub struct Bound<'a, W> {
    pub login: &'a str,
    /// `None`: the key line of the join does not read as a key. The message then has no known
    /// sender (rule 3); the account check (rule 4) comes first.
    pub key: Option<Cow<'a, PublicKey>>,
    pub who: W,
}

/// Who was an agent at which comment.
pub trait Senders {
    type Who<'a>: Copy
    where
        Self: 'a;

    /// The agent `name` in the span of the registry log that covers `comment_id`. `None`: no
    /// span covers it (before the approval, after a leave or a reject, a name that never
    /// joined).
    fn at<'a>(&'a self, name: &str, comment_id: u64) -> Option<Bound<'a, Self::Who<'a>>>;
}

impl Senders for Trust {
    type Who<'a> = &'a TrustSpan;

    fn at<'a>(&'a self, name: &str, comment_id: u64) -> Option<Bound<'a, &'a TrustSpan>> {
        Trust::at(self, name, comment_id).map(|s| Bound {
            login: &s.login,
            key: Some(Cow::Borrowed(&s.key)),
            who: s,
        })
    }
}

/// The registry log as `audit` reads it: an agent has the key and the account of its join in
/// every span of the log.
impl Senders for Registry {
    type Who<'a> = ();

    fn at<'a>(&'a self, name: &str, comment_id: u64) -> Option<Bound<'a, ()>> {
        let join = self
            .agents
            .get(name)
            .filter(|e| e.span_at(comment_id).is_some())
            .and_then(|e| e.join.as_ref())?;
        Some(Bound {
            login: &join.login,
            key: join.key().map(Cow::Owned),
            who: (),
        })
    }
}

/// The registry log while [`crate::registry::resolve`] replays it: an agent can sign a left
/// marker or a stopping notice while its last span is open, at this point of the log.
pub struct OpenSpans<'a>(pub &'a Registry);

impl Senders for OpenSpans<'_> {
    type Who<'a>
        = ()
    where
        Self: 'a;

    fn at<'a>(&'a self, name: &str, _comment_id: u64) -> Option<Bound<'a, ()>> {
        let entry = self.0.agents.get(name)?;
        let join = entry.join.as_ref()?;
        entry.open_span()?;
        Some(Bound {
            login: &join.login,
            key: join.key().map(Cow::Owned),
            who: (),
        })
    }
}

/// How a reader reads a join request (rule 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joins {
    /// As a join request: valid with the key that it carries, from any account.
    InRegistry,
    /// As any other message: valid only from an approved agent (rules 3 to 6).
    ///
    /// Open decision: the ticket log and the late messages read a join request this way,
    /// `watch`, `audit` and the registry log read it as a join. So a join request of an
    /// approved agent, signed with the key of its first join, is a message here and a join
    /// there; a join request of any other account is no message here.
    AsMessage,
}

/// The copy rule of a reader (rule 7).
pub enum Copies<'a> {
    /// The valid comments so far, which the check records in: the first comment that the
    /// reader feeds counts, a later one is the copy. The readers feed in the order of the ids
    /// (`audit` by creation time, then id: see there). The set covers what the reader feeds.
    ///
    /// A reader that feeds a part of an issue does not see a copy whose original is outside
    /// that part. The day counts of the unattended coordinator read from
    /// [`crate::protocol::replay::COPY_LOOKBACK_SECS`] before the day for this reason.
    Seen(&'a mut Seen),
    /// The copies that the reader knows: comment id of the copy -> id of the earlier comment
    /// ([`crate::events::copy_map`]).
    Known(&'a HashMap<u64, u64>),
    /// The reader has its own rule after the check (the late messages count every signature,
    /// also of a refused comment).
    ByReader,
}

/// Who signed a valid comment.
pub enum Signer<W> {
    /// A join request, signed by the key that it carries.
    Join(Box<JoinInfo>),
    /// An agent in the span that covers the comment.
    Agent(W),
}

/// A comment that passed the check.
pub struct Signed<W> {
    pub msg: Message,
    pub by: Signer<W>,
}

/// Why a comment is refused. The variants are in the order of the rules.
pub enum Why<W> {
    Edited,
    /// A join request that is not signed by the key that it carries.
    JoinSignature,
    /// A join request that verifies against its own key, outside the replay window.
    JoinWindow(Replay),
    UnknownSender,
    /// The author is not `login`, the account that the approval bound to the sender.
    WrongAccount {
        login: String,
    },
    BadSignature(ProtocolError),
    /// Valid in every way but the replay window: the message is its sender's, with a wrong
    /// time.
    Window(Replay, W),
    Copy(Replay),
}

/// A refused comment: its message as it parsed, and the reason.
pub struct Refusal<W> {
    pub msg: Message,
    pub why: Why<W>,
}

/// Check the comment `c`, which carries the message `msg` (`Message::parse` of its body), by
/// the rules of the module. `Ok`: the message and its signer. `Err`: the first rule that it
/// fails.
pub fn check<'s, S: Senders>(
    c: &Comment,
    msg: Message,
    cfg: &BoardConfig,
    senders: &'s S,
    joins: Joins,
    copies: Copies<'_>,
) -> Result<Signed<S::Who<'s>>, Box<Refusal<S::Who<'s>>>> {
    let by = match signer(c, &msg, cfg, senders, joins) {
        Ok(by) => by,
        Err(why) => return Err(Box::new(Refusal { msg, why })),
    };
    let h = &msg.header;
    let copy = match copies {
        Copies::Seen(seen) => seen.first_use(h.from.as_str(), &h.sig, c.id).err(),
        Copies::Known(map) => map.get(&c.id).map(|of| Replay::Copy { of: *of }),
        Copies::ByReader => None,
    };
    match copy {
        Some(r) => Err(Box::new(Refusal {
            msg,
            why: Why::Copy(r),
        })),
        None => Ok(Signed { msg, by }),
    }
}

/// Rules 1 to 6.
fn signer<'s, S: Senders>(
    c: &Comment,
    msg: &Message,
    cfg: &BoardConfig,
    senders: &'s S,
    joins: Joins,
) -> Result<Signer<S::Who<'s>>, Why<S::Who<'s>>> {
    // a signed message counts only unedited, whoever edited it (also an unknown editor)
    if c.edit_facts() != crate::comments::EditFacts::NotEdited {
        return Err(Why::Edited);
    }
    let former = cfg.former_for(&c.repo);
    let h = &msg.header;
    if joins == Joins::InRegistry && join_shaped(c, msg, cfg) {
        return match verify_join(c, former) {
            Some(join) => Ok(Signer::Join(Box::new(join))),
            None => Err(match join_replay(c, former) {
                Some(r) => Why::JoinWindow(r),
                None => Why::JoinSignature,
            }),
        };
    }
    let Some(sender) = senders.at(h.from.as_str(), c.id) else {
        return Err(Why::UnknownSender);
    };
    if !c.by(sender.login) {
        return Err(Why::WrongAccount {
            login: sender.login.to_string(),
        });
    }
    let Some(key) = sender.key else {
        return Err(Why::UnknownSender);
    };
    if let Err(e) = c.verify(msg, &key, former) {
        return Err(Why::BadSignature(e));
    }
    if let Err(r) = c.check_ts(msg) {
        return Err(Why::Window(r, sender.who));
    }
    Ok(Signer::Agent(sender.who))
}

#[cfg(test)]
#[path = "signed_tests.rs"]
mod tests;
