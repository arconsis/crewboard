//! The writes that several cycle duties share: a liveness event for the agent itself, a signed
//! post to the registry issue, and the report of a security event to the owner. They live here
//! so that `duties`, `log_check` and `tick` do not import each other.

use super::say::send_signed;
use super::{AgentCtx, Ctx};
use crate::audit::{event_key, is_owner_report};
use crate::clock::now_ts;
use crate::error::CbResult;
use crate::events::{Event, EventClass, Reason, SecurityEvent};
use crate::protocol::names::{Kind, Re, To};
use crate::ticket::VMsg;

/// A board-made liveness event for this agent (not a signed message).
pub(super) fn liveness_event(ac: &AgentCtx, kind: &str, body: String) -> Event {
    let cfg = &ac.ctx.cfg;
    Event {
        class: EventClass::Liveness,
        comment_id: 0,
        repo: cfg.main_repo().to_string(),
        issue: cfg.registry_shown(),
        url: format!(
            "https://github.com/{}/issues/{}",
            cfg.main_repo(),
            cfg.registry_shown()
        ),
        author: "board".into(),
        from: "board".into(),
        to: ac.name.to_string(),
        kind: kind.into(),
        re: "none".into(),
        ts: now_ts(),
        verified: false,
        body: crate::events::decode_html_entities(&body),
    }
}

/// What the chain says about a comment after its post.
enum AfterPost {
    Counts,
    /// The issue is frozen before the comment: a move came in between.
    Frozen,
    /// The issue of the comment is not in the chain any more.
    Gone,
    /// The chain could not be read again.
    Unknown(String),
}

/// Post an owner command (a comment without a header) to the current registry issue
/// ([`BoardConfig::registry_post`]: an error before a registry read, a refusal in the reserve).
/// Returns `(comment id, url, created_at)`.
///
/// A move of the registry can come between the read of this command and its post: the comment
/// is then in an issue that is frozen before it, and it counts for nothing. So the chain is
/// read again after the post.
///
/// - The comment counts: done.
/// - The issue is frozen before the comment: the command is posted once more in the issue that
///   is current now, with one line in the output, and the first comment is deleted, so no
///   stale owner command stays in a frozen issue. A second comment that does not count is an
///   error that names both comments.
/// - The issue of the comment is not in the chain any more: an error that says so.
/// - The chain cannot be read again: a warning that names the comment, and the command goes
///   on. The comment is posted, and what the caller does after it (the `until=` of a
///   maintainer remove) must not be lost because of a read.
pub(super) fn post_owner_command(ctx: &Ctx, text: &str) -> CbResult<(u64, String, Option<i64>)> {
    let (main, client) = (ctx.main_repo(), ctx.client());
    let post = |issue: u64| {
        crate::feed::post_comment_at(client, main, issue, text)
            .map_err(|e| ctx.cfg.registry_post_error(issue, e))
    };
    let after = |issue: u64, id: u64| {
        let read = crate::ctx::read_registry(
            client,
            &ctx.cfg,
            &mut crate::state::PollState::default(),
            None,
        );
        match (read, ctx.cfg.registry_chain.get()) {
            (Err(e), _) => AfterPost::Unknown(e.to_string()),
            (Ok(_), Some(c)) if c.link(issue).is_none() => AfterPost::Gone,
            (Ok(_), _) if ctx.cfg.registry_unread(main, issue, id) => AfterPost::Frozen,
            (Ok(_), _) => AfterPost::Counts,
        }
    };
    let unknown = |issue: u64, id: u64, e: &str| {
        eprintln!(
            "warning: the comment {id} is posted in {main}#{issue}, but the registry could not be read again after the post ({e}). If the registry moved at that moment, the comment does not count: check `crewboard status`, and run the command again if a registry note names the comment"
        );
    };
    let gone = |issue: u64, id: u64| {
        crate::error::CbError::config(format!(
            "the comment {id} is posted in {main}#{issue}, but #{issue} is not an issue of the registry chain any more, so the comment does not count. `crewboard status` shows the chain and its notes. Run the command again when the chain is right"
        ))
    };
    let first_issue = ctx.cfg.registry_post()?;
    let first = post(first_issue)?;
    match after(first_issue, first.0) {
        AfterPost::Counts => return Ok(first),
        AfterPost::Unknown(e) => {
            unknown(first_issue, first.0, &e);
            return Ok(first);
        }
        AfterPost::Gone => return Err(gone(first_issue, first.0)),
        AfterPost::Frozen => {}
    }
    // the first copy stays in the frozen issue when the second post does not happen: say so
    let stale = |e: crate::error::CbError| {
        crate::error::CbError::config(format!(
            "the registry moved while this command ran: the comment {} in the frozen issue {main}#{first_issue} does not count, and the post in the current issue failed ({e}). Delete the comment {} yourself, then run the command again",
            first.0, first.0
        ))
    };
    let second_issue = ctx.cfg.registry_post().map_err(stale)?;
    let second = post(second_issue).map_err(stale)?;
    let remove_first = || {
        if let Err(e) = crate::feed::delete_comment(client, main, first.0) {
            println!(
                "the stale comment {} in #{first_issue} could NOT be deleted ({e}). Delete it yourself: it does not count, but nobody should read it as a command",
                first.0
            );
        }
    };
    match after(second_issue, second.0) {
        AfterPost::Counts => {}
        AfterPost::Unknown(e) => unknown(second_issue, second.0, &e),
        AfterPost::Gone => return Err(gone(second_issue, second.0)),
        AfterPost::Frozen => {
            return Err(crate::error::CbError::config(format!(
                "the registry moved twice while this command ran: the comment {} in {main}#{first_issue} and the comment {} in #{second_issue} do not count. Delete both comments, then run the command again",
                first.0, second.0
            )));
        }
    }
    remove_first();
    println!(
        "the registry moved to #{second_issue} while this command ran: the comment {} in #{first_issue} did not count and is deleted, and the command was posted again in #{second_issue}",
        first.0
    );
    Ok(second)
}

/// Post one signed message to the current registry issue.
pub(super) fn post_registry(
    ac: &AgentCtx,
    to: To,
    kind: Kind,
    re: Re,
    body: &str,
) -> CbResult<crate::ops::say::Posted> {
    send_signed(
        ac,
        ac.ctx.main_repo(),
        ac.ctx.cfg.registry_post()?,
        to,
        kind,
        re,
        body,
        &now_ts(),
    )
}

/// The key (`event=` line) of the owner note on a board `State` that the registry log does not
/// support. The coordinator's own `stop --force` writes it into its notice, so that notice is
/// the report and the cycle does not repeat it.
pub(super) fn state_event_key(agent: &str, state: &str) -> String {
    format!("{agent}/state:{state}")
}

/// Is `s` the `replayed-message` event of an owner report in the registry issue that fails only
/// the replay window (`late`, from `ctx::registry_late_msgs`)? Its keys count as reported
/// (`audit::reported_events`), and the event itself is not reported: a report about it would
/// fail the window as well, and so on. A copy, a bad signature, an unknown sender or a foreign
/// author on such a comment is reported as usual.
pub(super) fn is_late_report(ac: &AgentCtx, s: &SecurityEvent, late: &[VMsg]) -> bool {
    let cfg = &ac.ctx.cfg;
    s.reason == Reason::Replayed
        && cfg.is_registry(&s.repo, s.issue)
        && late
            .iter()
            .any(|m| m.comment_id == s.comment_id && is_owner_report(m))
}

/// The security event as a signed owner message, once per event: `reported` holds the `event=`
/// keys that the registry issue shows already (`audit::reported_events`). `Some(url)` if it was
/// posted now.
pub(super) fn report_security(
    ac: &AgentCtx,
    s: &SecurityEvent,
    reported: &mut std::collections::HashSet<String>,
) -> CbResult<Option<String>> {
    let key = event_key(&s.repo, s.issue, s.comment_id, s.reason.as_str());
    if reported.contains(&key) {
        return Ok(None);
    }
    let body = format!(
        "Security event: {}\nevent={key}\nwhere: {}\nauthor: {}; claims from={}\ndetail: {}\n{}\n",
        s.reason.as_str(),
        s.url,
        s.author,
        s.claimed_from.as_deref().unwrap_or("(unreadable)"),
        s.detail,
        s.reason.advice()
    );
    let p = post_registry(ac, To::Owner, Kind::Info, Re::None, &body)?;
    reported.insert(key);
    Ok(Some(p.url))
}
