//! `say` (spec/cli#commands, spec/messages#format, spec/messages#secrets): post a signed message.
//!
//! Start of the message flow: secret scan and unread check, then header, canonical form and
//! signature (`protocol/`), then one comment through `feed.rs`. `ops/watch.rs` reads it back.

use super::{AgentCtx, World, load_world, parse_issue_arg};
use crate::base::TicketRef;
use crate::base::ids;
use crate::board::FieldValue;
use crate::clock::now_ts;
use crate::error::{CbError, CbResult};
use crate::feed;
use crate::protocol::names::{Kind, Re, Timestamp, To};
use crate::protocol::signature::{Outgoing, sign_message};
use crate::registry::TrustedAgent;
use crate::rules::fields::Field;
use crate::rules::status::Status;
use crate::rules::{Refusal, Role, limits};
use crate::secrets;
use crate::services::ticket_loader::load_ticket;
use std::io::Read;

/// Read the message body and run the checks that need no network: the secret scan
/// (spec/messages#secrets) and the size limit (spec/messages#format). `--body-file -` reads
/// standard input.
pub fn prepare_body(body_file: Option<&str>, body: Option<&str>) -> CbResult<String> {
    let text = match (body_file, body) {
        (Some(_), Some(_)) => {
            return Err(CbError::usage("use either --body or --body-file, not both"));
        }
        (Some("-"), None) => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| CbError::config(format!("cannot read standard input: {e}")))?;
            s
        }
        (Some(path), None) => std::fs::read_to_string(path)
            .map_err(|e| CbError::config(format!("cannot read body file '{path}': {e}")))?,
        (None, Some(b)) => b.to_string(),
        (None, None) => String::new(),
    };
    check_person_text(&text)?;
    Ok(text)
}

/// [`check_body_text`] for a text that a person or a model passes in: it also has no line that
/// only crewboard writes (`unattended:`, `verified-by:`). Every command that takes such a text
/// calls this, or [`prepare_body`] or [`check_free_text`], which do.
pub fn check_person_text(text: &str) -> CbResult<()> {
    check_body_text(text)?;
    super::unattended::check_person_lines(text)
}

/// A free text must not read as an act (spec/messages#acts): `closed: ...`, `verify: pass`,
/// `Reassigned.` and the other act lines belong to one command each. Every writer of free text
/// (`say`, `block --why`) calls this.
pub fn check_free_text(kind: Kind, text: &str) -> CbResult<()> {
    super::unattended::check_person_lines(text)?;
    match crate::protocol::acts::reserved_for(kind, text) {
        None => Ok(()),
        Some(cmd) => Err(Refusal::new(
            ids::TEXT_READS_AS_ACT,
            format!(
                "this {kind} text starts like a protocol act (a reader would take it for one); start with other words, or use the command that writes the act: {cmd}"
            ),
        )
        .into()),
    }
}

/// A `request` to the owner in the registry issue with the lines of a join (`item=`, `key=`)
/// reads as a join request to every reader ([`crate::registry::reads_as_join`]), and a join
/// request must be signed with the key in it. `say` refuses to post one.
fn check_not_a_join(
    cfg: &crate::config::BoardConfig,
    tref: &TicketRef,
    kind: Kind,
    to: &To,
    body: &str,
) -> CbResult<()> {
    if !crate::registry::reads_as_join(cfg, &tref.repo, tref.issue, kind, to, body) {
        return Ok(());
    }
    Err(Refusal::new(
        ids::TEXT_READS_AS_JOIN,
        "this request to the owner in the registry issue has an `item=` line and a `key=` line, so every reader takes it for a join request and refuses it (it is not signed with the key in it); write these lines another way (for example `item: ...`), or ask to join with `crewboard join`".to_string(),
    )
    .into())
}

/// The two pre-network checks, also used by every other command that posts.
pub fn check_body_text(text: &str) -> CbResult<()> {
    limits::check_body(text.trim())?;
    if let Some(msg) = secrets::refusal_message(&secrets::scan(text)) {
        return Err(Refusal::new(ids::SECRET_IN_BODY, msg).into());
    }
    Ok(())
}

/// The agent must be approved, its span in the registry log open, and its item readable. With
/// `initiative`, the refusal of an agent that waits for its approval names the command of the
/// owner; `doctor` passes `None` and prints its own fix line.
pub fn require_approved<'a>(
    world: &'a World,
    me: &str,
    initiative: Option<&str>,
) -> CbResult<&'a TrustedAgent> {
    world.trust.get(me).ok_or_else(|| {
        let why = world
            .trust
            .problems
            .iter()
            .filter(|p| p.starts_with(&format!("{me}:")))
            .cloned()
            .collect::<Vec<_>>()
            .join("; ");
        let state = match world.reg.agents.get(me) {
            None => "no join request in the registry".to_string(),
            Some(e) if e.rejected => "the owner rejected it".to_string(),
            Some(e) if e.approval.is_none() => match initiative {
                Some(i) => format!(
                    "the owner has not approved it yet; the owner runs: crewboard approve {me} --initiative {i} (add --role coordinator for the coordinator)"
                ),
                None => "the owner has not approved it yet".to_string(),
            },
            Some(_) => format!("approved, but not trusted ({why})"),
        };
        CbError::refused(
            ids::SENDER_NOT_APPROVED,
            format!("{me} is not an approved agent: {state}"),
        )
    })
}

/// Is a heartbeat due? Only an agent in a running state writes one, and only once per
/// interval. Pure, so the two directions can be tested.
pub fn heartbeat_wanted(
    state: Option<&str>,
    heartbeat: Option<&str>,
    now: i64,
    interval: i64,
) -> bool {
    state.is_some_and(crate::late::liveness::heartbeat_state)
        && crate::late::liveness::heartbeat_due(
            heartbeat.and_then(crate::clock::parse_ts),
            now,
            interval,
        )
}

/// `take`, `say` and `done` refresh the heartbeat when it is due. A headless wake
/// can run for a long time, and the scheduler does not tick while it runs: without this the
/// agent turns stale in the middle of its work, and `reassign --to` refuses it. A failed write
/// is only a warning: the command itself goes on. Returns true if a heartbeat was written.
///
/// In a headless config dir it writes none (spec/agents#unattended-coordinator): a heartbeat of
/// the unattended coordinator would hide that the interactive coordinator is late.
pub fn refresh_heartbeat(ac: &AgentCtx, world: &World) -> bool {
    if ac.ctx.cd.is_headless().unwrap_or(true) {
        return false;
    }
    let item = world.items.get(&ac.agent.item_id);
    let now = crate::clock::now_epoch();
    if !heartbeat_wanted(
        item.and_then(|i| i.get(Field::State)),
        item.and_then(|i| i.get(Field::Heartbeat)),
        now,
        ac.ctx.hb_interval,
    ) {
        return false;
    }
    match ac.write_own(
        Field::Heartbeat,
        FieldValue::Text(&crate::clock::format_ts(now)),
    ) {
        Ok(()) => {
            if let Some(i) = item {
                super::version_fact::refresh(ac, i);
            }
            true
        }
        Err(e) => {
            eprintln!("crewboard: warning: the heartbeat was not written: {e}");
            false
        }
    }
}

pub struct Posted {
    pub id: u64,
    pub url: String,
    pub repo: String,
    pub issue: u64,
}

/// What a difference of the clocks does to a message that is posted: the signed `ts` against the
/// `created_at` that GitHub gave the comment. Every reader refuses a message outside the replay
/// window (`protocol::replay`) as `replayed-message`, and the sender sees nothing of it.
#[derive(Debug, PartialEq, Eq)]
pub enum ClockSkew {
    /// Over half of the nearer limit: the next message can be outside. The text says so.
    Near(String),
    /// Outside the window: no reader counts the message. The text says so.
    Outside(String),
}

fn span(secs: i64) -> String {
    if secs >= 120 {
        format!("{} min {} s", secs / 60, secs % 60)
    } else {
        format!("{secs} s")
    }
}

/// Judge the signed `ts` against the creation time of the comment (both Unix seconds). `None`
/// when the difference is at most half of the nearer limit of the replay window. Pure.
pub fn clock_skew(ts: i64, created: i64) -> Option<ClockSkew> {
    use crate::protocol::replay::{MAX_AGE_SECS, MAX_AHEAD_SECS, check_window};
    let ahead = ts - created;
    let (by, limit, what) = if ahead >= 0 {
        (
            ahead,
            MAX_AHEAD_SECS,
            format!(
                "the message was signed {} after the time that GitHub gave the comment",
                span(ahead)
            ),
        )
    } else {
        (
            -ahead,
            MAX_AGE_SECS,
            format!(
                "the message was signed {} before the time that GitHub gave the comment",
                span(-ahead)
            ),
        )
    };
    let limit_text = format!("limit {} min", limit / 60);
    if check_window(ts, created).is_err() {
        Some(ClockSkew::Outside(format!("{what} ({limit_text})")))
    } else if by > limit / 2 {
        Some(ClockSkew::Near(format!("{what} ({limit_text})")))
    } else {
        None
    }
}

/// What to do about a message outside the replay window. The fault is not always the clock of
/// this host: GitHub can give a comment a wrong creation time for a while. So the text does not
/// say "set the clock": an agent that sets a correct clock, or that runs the command again,
/// makes the fault worse (each run posts one more comment that the readers refuse).
const CLOCK_RULE: &str = "Compare the clock of this host with a time server. If the clock is wrong, set it and run the command again. If it is right, the fault is at GitHub: wait, do not change the clock, and do not run the command again now (each run posts one more comment that readers refuse)";

/// The same rule for the warning, where the message still counts.
const CLOCK_RULE_NEAR: &str = "Readers refuse a message outside the limit. Compare the clock of this host with a time server. If the clock is wrong, set it. If it is right, the fault is at GitHub: do not change the clock";

/// The failure text for a message that is posted outside the replay window.
fn outside_text(p: &Posted, why: &str) -> String {
    format!(
        "comment {} is posted in {}#{}, but every reader will refuse it (replayed-message): {why}. {CLOCK_RULE}",
        p.id, p.repo, p.issue
    )
}

/// Sign and post. The caller has checked approval.
///
/// The one place that sends a signed message, so it is the one place that writes the stamp of
/// the unattended coordinator (`ops::unattended::stamp_body`): a command that `admit` let in gets
/// the line `unattended: <n>/<budget>` as its last body line, and no other command gets it. In a
/// headless config dir a body that has such a line already is refused.
///
/// It is also the one place that compares the signed time with the creation time of the comment
/// ([`clock_skew`]): a skew prints a warning on standard error, also a skew outside the replay
/// window. So a post of the background (a late note, an ack of an owner command) never stops a
/// poll. A command that a person or a model runs for the message itself uses
/// [`send_signed_checked`], which fails outside the window.
#[allow(clippy::too_many_arguments)]
pub fn send_signed(
    ac: &AgentCtx,
    repo: &str,
    issue: u64,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
    ts: &str,
) -> CbResult<Posted> {
    let (p, skew) = post_signed(ac, repo, issue, to, kind, re, body, ts)?;
    match skew {
        Some(ClockSkew::Outside(why)) => {
            eprintln!("crewboard: warning: {}", outside_text(&p, &why));
        }
        Some(ClockSkew::Near(why)) => near_warning(&why),
        None => {}
    }
    Ok(p)
}

/// [`send_signed`] for a command whose result is the message (`say` and the ticket commands): a
/// message outside the replay window ends the command with a configuration error (exit 4). The
/// message is posted, and the text says that no reader counts it and how to find the side with
/// the fault (`CLOCK_RULE`).
#[allow(clippy::too_many_arguments)]
pub fn send_signed_checked(
    ac: &AgentCtx,
    repo: &str,
    issue: u64,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
    ts: &str,
) -> CbResult<Posted> {
    let (p, skew) = post_signed(ac, repo, issue, to, kind, re, body, ts)?;
    match skew {
        Some(ClockSkew::Outside(why)) => return Err(CbError::config(outside_text(&p, &why))),
        Some(ClockSkew::Near(why)) => near_warning(&why),
        None => {}
    }
    Ok(p)
}

fn near_warning(why: &str) {
    eprintln!("crewboard: warning: {why}. {CLOCK_RULE_NEAR}");
}

#[allow(clippy::too_many_arguments)]
fn post_signed(
    ac: &AgentCtx,
    repo: &str,
    issue: u64,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
    ts: &str,
) -> CbResult<(Posted, Option<ClockSkew>)> {
    check_body_text(body)?;
    // a post to the registry goes to the current issue of the chain only (spec/board#registry-chain):
    // a comment in a frozen issue is read by nobody
    let in_registry = ac.ctx.cfg.is_registry(repo, issue);
    if in_registry {
        let current = ac.ctx.cfg.registry_post()?;
        if current != issue {
            return Err(CbError::config(format!(
                "{repo}#{issue} is a registry issue that moved to #{current}; nothing was posted (an error in crewboard: report it)"
            )));
        }
    }
    let body = &super::unattended::stamp_body(ac, &TicketRef::new(repo, issue), &to, kind, body)?;
    check_body_text(body)?;
    let issue_ref = crate::protocol::canonical::IssueRef::parse(&format!("{repo}#{issue}"))?;
    let signed_at = Timestamp::parse(ts)?;
    let msg = sign_message(
        &ac.key,
        &issue_ref,
        Outgoing {
            from: ac.name.clone(),
            to,
            kind,
            re,
            ts: signed_at,
        },
        body,
    )?;
    let (id, url, created) = feed::post_comment_at(ac.ctx.client(), repo, issue, &msg.to_comment())
        .map_err(|e| match in_registry {
            true => ac.ctx.cfg.registry_post_error(issue, e),
            false => e,
        })?;
    // The one place that every signed post passes: a note of the coordinator on a ticket is
    // remembered here, so that its deletion is seen (spec/security-details#deleted-notes).
    super::own_notes::record(ac, &TicketRef::new(repo, issue), kind, body, id);
    let skew = crate::clock::parse_ts(ts)
        .zip(created)
        .and_then(|(ts, created)| clock_skew(ts, created));
    Ok((
        Posted {
            id,
            url,
            repo: repo.to_string(),
            issue,
        },
        skew,
    ))
}

pub struct SayArgs<'a> {
    pub issue: &'a str,
    pub to: To,
    pub kind: Kind,
    pub re: Option<&'a str>,
    pub body: String,
    /// Post although a message for the sender is unread on the ticket
    /// (spec/events#unread-messages-on-a-ticket).
    pub anyway: bool,
}

pub fn run(ac: &AgentCtx, a: SayArgs<'_>) -> CbResult<String> {
    check_body_text(&a.body)?;
    super::unattended::check_no_stamp_line(ac, &a.body)?;
    let re = match a.re {
        Some(r) => Re::parse(r)?,
        None => Re::None,
    };
    check_free_text(a.kind, &a.body)?;
    let tref = parse_issue_arg(a.issue, &ac.ctx.cfg.repos)?;
    check_not_a_join(&ac.ctx.cfg, &tref, a.kind, &a.to, &a.body)?;
    if ac.ctx.cfg.repo_named(&tref.repo).is_none() {
        return Err(CbError::refused(
            ids::REPO_NOT_IN_INITIATIVE,
            format!(
                "{} is not a repo of initiative {}",
                tref.repo, ac.ctx.cfg.initiative
            ),
        ));
    }
    let mut cache = ac.load_cache();
    let world = load_world(&ac.ctx, std::slice::from_ref(&ac.agent.item_id), &mut cache)?;
    ac.save_cache(&mut cache);
    require_approved(&world, ac.name.as_str(), Some(&ac.ctx.cfg.initiative))?;
    // a message for the registry goes to the current issue of the chain, whichever registry
    // issue the agent named
    let tref = if ac.ctx.cfg.is_registry(&tref.repo, tref.issue) {
        TicketRef::new(tref.repo, ac.ctx.cfg.registry_post()?)
    } else {
        tref
    };
    answer_unattended(ac, &world, &tref, &a)?;
    refresh_heartbeat(ac, &world);
    // spec/events#unread-messages-on-a-ticket: refuse while a message for the sender is unread on
    // this ticket.
    let (comments, _) = feed::issue_comments(
        ac.ctx.client(),
        &tref.repo,
        tref.issue,
        None,
        &ac.ctx.cfg.maintainers().named_set(),
    )?;
    let held = crate::unread::held_in_cache(&cache, &tref, ac.name.as_str());
    let indexed = cache.index.tickets.contains_key(&tref.to_string());
    let line = crate::unread::guard(ac, &world, &comments, &tref, held, indexed, a.anyway)?;
    let body = crate::unread::with_override(&a.body, line.as_deref());
    check_body_text(&body)?;
    check_not_a_join(&ac.ctx.cfg, &tref, a.kind, &a.to, &body)?;
    let note = crate::unread::note(line.as_deref());
    if let Some(w) =
        info_to_blocked_warning(ac, &world, &tref.repo, tref.issue, &a.to, a.kind, &body)
    {
        eprint!("{w}");
    }
    let p = send_signed_checked(
        ac,
        &tref.repo,
        tref.issue,
        a.to.clone(),
        a.kind,
        re,
        &body,
        &now_ts(),
    )?;
    Ok(format!(
        "posted {} -> {} ({}) as comment {} in {}#{}\nref: #{}/c-{}\n{}\n{note}",
        ac.name, a.to, a.kind, p.id, p.repo, p.issue, p.issue, p.id, p.url
    ))
}

/// In a headless config dir the only `say` is an answer of the unattended coordinator to the
/// assignee (spec/agents#unattended-coordinator): its mode and its budget are asked, then the
/// signed log of the ticket. An answer that withdraws a question to the owner is refused: the
/// owner question stays for the owner. An attended agent passes without a check.
fn answer_unattended(
    ac: &AgentCtx,
    world: &World,
    tref: &TicketRef,
    a: &SayArgs<'_>,
) -> CbResult<()> {
    use crate::headless::UAct;
    if !super::unattended::admit(ac, world, UAct::Answer)? {
        return Ok(());
    }
    let to = match &a.to {
        To::Agent(name) if a.kind == Kind::Answer => name.to_string(),
        _ => {
            return Err(crate::headless::unattended_refusal(
                "the only `say` of the unattended coordinator is `--kind answer --to <the assignee>`",
            )
            .into());
        }
    };
    // the reader of the line decides, so the writer and the reader agree
    if crate::protocol::acts::parse(Some(Kind::Answer), &a.body)
        == crate::protocol::acts::Act::WithdrawsQuestion
    {
        return Err(crate::headless::unattended_refusal(
            "the answer has the line `withdraws: question`; a question to the owner stays open until the owner answers or the interactive coordinator withdraws it",
        )
        .into());
    }
    let t = load_ticket(&ac.ctx.reader(), &world.trust, tref)?;
    super::unattended::check_ticket(ac, UAct::Answer, &t, Some(&to))
}

/// The warning of `say`: a coordinator sends `kind=info` to the assignee of a Blocked
/// ticket. An `info` does not unblock it. The same holds for a plain `kind=answer` when an open
/// question to the owner blocks the ticket: only an owner message or an answer that withdraws the
/// question unblocks it. A read that fails gives no warning: `say` goes on.
fn info_to_blocked_warning(
    ac: &AgentCtx,
    world: &World,
    repo: &str,
    issue: u64,
    to: &To,
    kind: Kind,
    body: &str,
) -> Option<String> {
    let To::Agent(name) = to else { return None };
    if !matches!(kind, Kind::Info | Kind::Answer)
        || world.trust.get(ac.name.as_str())?.role != Role::Coordinator
    {
        return None;
    }
    let t = load_ticket(&ac.ctx.reader(), &world.trust, &TicketRef::new(repo, issue)).ok()?;
    if t.status().ok()? != Status::Blocked || t.agent() != Some(name.as_str()) {
        return None;
    }
    if kind == Kind::Info {
        return Some(format!(
            "crewboard: warning: info does not unblock; use `crewboard unblock {issue}` or `--kind answer` ({} stays Blocked)\n",
            t.key()
        ));
    }
    let withdraws = body
        .lines()
        .any(|l| l.trim() == crate::protocol::acts::WITHDRAWS_QUESTION_LINE);
    (!withdraws && crate::ticket::blocked_by_owner_question(&t.msgs, t.agent())).then(|| {
        format!(
            "crewboard: warning: a plain answer does not unblock {}: it is blocked by a question to the owner; use `crewboard unblock {issue}` (an answer that withdraws the question)\n",
            t.key()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::{cfg, join_comment, owner};
    use crate::registry::{build_trust, resolve};
    use std::collections::HashMap;

    fn token(prefix: &str) -> String {
        let t: String = "aB3dE5gH7jK9mN1pQ3sT5vW7yZ"
            .chars()
            .cycle()
            .take(36)
            .collect();
        format!("{prefix}{t}")
    }

    #[test]
    fn a_request_with_the_lines_of_a_join_in_the_registry_issue_is_refused() {
        let cfg = cfg();
        let registry = TicketRef::new("example-org/app", 2);
        let join = "Please add me.\nitem=PVTI_x\nkey=ssh-ed25519 AAAA\n";
        let refused = |t: &TicketRef, kind: Kind, to: &str, body: &str| {
            check_not_a_join(&cfg, t, kind, &To::parse(to).unwrap(), body)
                .err()
                .map(|e| e.to_string())
        };
        let e = refused(&registry, Kind::Request, "owner", join).unwrap();
        assert!(
            e.contains("text-reads-as-join") && e.contains("crewboard join"),
            "{e}"
        );
        // must pass: without one of the lines, another kind, addressee or issue
        for body in [
            "Please add me.",
            "item=PVTI_x",
            "key=ssh-ed25519 AAAA",
            "item: x\nkey: y",
        ] {
            assert_eq!(
                refused(&registry, Kind::Request, "owner", body),
                None,
                "{body:?}"
            );
        }
        assert_eq!(refused(&registry, Kind::Info, "owner", join), None);
        assert_eq!(refused(&registry, Kind::Request, "coordinator", join), None);
        assert_eq!(
            refused(
                &TicketRef::new("example-org/app", 7),
                Kind::Request,
                "owner",
                join
            ),
            None
        );
        assert_eq!(
            refused(
                &TicketRef::new("example-org/app-2", 2),
                Kind::Request,
                "owner",
                join
            ),
            None
        );
    }

    /// `say` and the readers use one definition: what `say` refuses is what a reader takes for
    /// a join request, and what it posts is not.
    #[test]
    fn say_refuses_exactly_what_the_readers_take_for_a_join() {
        use crate::protocol::header::Message;
        let cfg = cfg();
        let key = crate::protocol::signature::generate_key().unwrap();
        let registry = TicketRef::new("example-org/app", 2);
        for (to, kind, body) in [
            (
                "owner",
                Kind::Request,
                "Please add me.\nitem=PVTI_x\nkey=ssh-ed25519 AAAA",
            ),
            ("owner", Kind::Request, "hello\r\nitem=x\r\nkey=y"),
            ("owner", Kind::Request, "item=x\nkey=   "),
            (
                "owner",
                Kind::Request,
                "  item=PVTI_x\nkey=ssh-ed25519 AAAA",
            ),
            ("owner", Kind::Request, "\t\r\nitem=x\nkey=y  "),
            ("owner", Kind::Request, "please look at this"),
            ("owner", Kind::Info, "item=x\nkey=y"),
            ("coordinator", Kind::Request, "item=x\nkey=y"),
        ] {
            let c = crate::registry::tests::signed(20, "acc-a", &key, "claude@a", to, kind, body);
            assert_eq!(c.issue, registry.issue);
            let msg = Message::parse(&c.body).unwrap();
            let reader = crate::registry::join_shaped(&c, &msg, &cfg);
            let refused = check_not_a_join(&cfg, &registry, kind, &To::parse(to).unwrap(), body);
            assert_eq!(refused.is_err(), reader, "{to} {kind} {body:?}");
        }
    }

    #[test]
    fn the_skew_of_the_host_clock_warns_over_half_a_limit_and_fails_outside_the_window() {
        let created = crate::clock::parse_ts("2026-10-16T12:00:00Z").unwrap();
        let skew = |ahead: i64| clock_skew(created + ahead, created);
        // inside half of the nearer limit: nothing (5 min ahead, 15 min behind)
        for ahead in [0, 1, 150, -1, -450] {
            assert_eq!(skew(ahead), None, "{ahead}");
        }
        // over half of the limit, and still inside the window: a warning
        for ahead in [151, 300, -451, -900] {
            assert!(matches!(skew(ahead), Some(ClockSkew::Near(_))), "{ahead}");
        }
        // outside the window, as `check_window` of the readers judges it
        for ahead in [301, 3600, -901, -3600] {
            assert!(
                matches!(skew(ahead), Some(ClockSkew::Outside(_))),
                "{ahead}"
            );
            assert!(crate::protocol::replay::check_window(created + ahead, created).is_err());
        }
        // the text names the measured skew, the direction and the limit
        assert_eq!(
            skew(400),
            Some(ClockSkew::Outside(
                "the message was signed 6 min 40 s after the time that GitHub gave the comment (limit 5 min)"
                    .into()
            ))
        );
        let Some(ClockSkew::Near(behind)) = skew(-500) else {
            panic!("no warning");
        };
        assert!(
            behind.starts_with(
                "the message was signed 8 min 20 s before the time that GitHub gave the comment"
            ) && behind.ends_with("(limit 15 min)"),
            "{behind}"
        );
        // the failure says that the message is posted, that no reader counts it, and the fix
        let p = Posted {
            id: 77,
            url: String::new(),
            repo: "o/r".into(),
            issue: 5,
        };
        let text = outside_text(&p, "the message was signed 6 min 40 s after ...");
        assert!(
            text.starts_with("comment 77 is posted in o/r#5, but every reader will refuse it")
                && text.contains("6 min 40 s")
                && text.contains("Compare the clock of this host with a time server")
                // the fault can be at GitHub: no order to set the clock, and no rerun then
                && text.contains("If it is right, the fault is at GitHub: wait, do not change the clock, and do not run the command again now")
                && !text.contains("Set the clock"),
            "{text}"
        );
    }

    #[test]
    fn a_body_with_a_secret_or_over_the_limit_is_refused_before_any_network() {
        let e = check_body_text(&format!("token {}", token("ghp_"))).unwrap_err();
        assert!(e.to_string().contains("secret-in-body"));
        assert!(!e.to_string().contains(&token("ghp_")));
        assert!(check_body_text(&"a".repeat(65_537)).is_err());
        // controls: clean text and exactly 65536 pass
        assert!(check_body_text("CI is green").is_ok());
        assert!(check_body_text(&"a".repeat(65_536)).is_ok());
    }

    #[test]
    fn a_heartbeat_is_written_when_due_and_not_when_fresh() {
        let now = crate::clock::parse_ts("2026-10-16T12:00:00Z").unwrap();
        let at = |s: i64| crate::clock::format_ts(now - s);
        // due: older than one interval, or none yet
        assert!(heartbeat_wanted(Some("working"), Some(&at(601)), now, 600));
        assert!(heartbeat_wanted(Some("active"), None, now, 600));
        assert!(heartbeat_wanted(Some("working"), Some("garbage"), now, 600));
        // fresh: nothing is written, so a busy agent does not write on every command
        assert!(!heartbeat_wanted(Some("working"), Some(&at(30)), now, 600));
        assert!(!heartbeat_wanted(Some("working"), Some(&at(599)), now, 600));
        // an agent that does not run writes none, even when the last one is old
        for st in ["requested", "approved", "left"] {
            assert!(
                !heartbeat_wanted(Some(st), Some(&at(9999)), now, 600),
                "{st}"
            );
        }
        assert!(!heartbeat_wanted(None, None, now, 600));
    }

    #[test]
    fn body_and_body_file_together_are_refused() {
        assert!(prepare_body(Some("x"), Some("y")).is_err());
        assert_eq!(prepare_body(None, Some("hi")).unwrap(), "hi");
        assert_eq!(prepare_body(None, None).unwrap(), "");
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("b.txt");
        std::fs::write(&f, "from file").unwrap();
        assert_eq!(prepare_body(f.to_str(), None).unwrap(), "from file");
        assert!(prepare_body(Some("/nonexistent/x"), None).is_err());
    }

    #[test]
    fn an_unapproved_agent_may_not_say_and_the_reason_is_named() {
        let k = crate::protocol::signature::generate_key().unwrap();
        let reg = resolve(&cfg(), &[join_comment(1, "claude@a", &k, "PVTI_a")]);
        let world = World {
            trust: build_trust(&reg, &HashMap::new(), 15),
            reg,
            items: HashMap::new(),
            unreadable: vec![],
            registry_comments: vec![],
        };
        let e = require_approved(&world, "claude@a", Some("demo")).unwrap_err();
        assert!(
            e.to_string().ends_with(
                "the owner has not approved it yet; the owner runs: crewboard approve claude@a --initiative demo (add --role coordinator for the coordinator)"
            ),
            "{e}"
        );
        // `doctor` prints its own fix line
        let e = require_approved(&world, "claude@a", None).unwrap_err();
        assert!(e.to_string().ends_with("not approved it yet"), "{e}");
        let e = require_approved(&world, "ghost@x", Some("demo")).unwrap_err();
        assert!(e.to_string().contains("no join request"), "{e}");
        assert_eq!(e.exit(), crate::exit::Exit::Refused);
        // control: an approved and trusted agent passes
        let reg2 = resolve(
            &cfg(),
            &[
                join_comment(1, "claude@a", &k, "PVTI_a"),
                owner(2, "/crew approve claude@a"),
            ],
        );
        let mut items = HashMap::new();
        items.insert(
            "PVTI_a".into(),
            crate::items::ItemSnapshot {
                archived: false,
                id: "PVTI_a".into(),
                updated_at: "2026-10-15T14:00:00Z".into(),
                item_type: "DRAFT_ISSUE".into(),
                project_number: Some(15),
                issue_state: None,
                fields: [
                    (
                        "Key".to_string(),
                        crate::registry::tests::pub_line(&k, "claude@a"),
                    ),
                    ("State".to_string(), "approved".to_string()),
                ]
                .into_iter()
                .collect(),
            },
        );
        let ok = World {
            trust: build_trust(&reg2, &items, 15),
            reg: reg2,
            items,
            unreadable: vec![],
            registry_comments: vec![],
        };
        assert!(require_approved(&ok, "claude@a", Some("demo")).is_ok());
    }
}
