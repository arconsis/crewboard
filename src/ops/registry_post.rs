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

/// Post an owner command (a comment without a header) to the current registry issue
/// ([`BoardConfig::registry_post`]: an error before a registry read, a refusal in the reserve).
/// Returns `(comment id, url, created_at)`.
///
/// A move of the registry can come between the read of this command and its post: the comment
/// is then in an issue that is frozen before it, and it counts for nothing. So the chain is
/// read again after the post. A comment that does not count is posted once more in the issue
/// that is current now, with one line in the output. A second one that does not count is an
/// error that names both comments.
pub(super) fn post_owner_command(ctx: &Ctx, text: &str) -> CbResult<(u64, String, Option<i64>)> {
    let (main, client) = (ctx.main_repo(), ctx.client());
    let post = |issue: u64| {
        crate::feed::post_comment_at(client, main, issue, text)
            .map_err(|e| ctx.cfg.registry_post_error(issue, e))
    };
    let reread = || {
        crate::ctx::read_registry(
            client,
            &ctx.cfg,
            &mut crate::state::PollState::default(),
            None,
        )
        .map(|_| ())
    };
    let first_issue = ctx.cfg.registry_post()?;
    let first = post(first_issue)?;
    reread()?;
    if !ctx.cfg.registry_unread(main, first_issue, first.0) {
        return Ok(first);
    }
    let second_issue = ctx.cfg.registry_post()?;
    let second = post(second_issue)?;
    reread()?;
    if ctx.cfg.registry_unread(main, second_issue, second.0) {
        return Err(crate::error::CbError::config(format!(
            "the registry moved twice while this command ran: the comment {} in {main}#{first_issue} and the comment {} in #{second_issue} do not count. Run the command again",
            first.0, second.0
        )));
    }
    println!(
        "the registry moved to #{second_issue} while this command ran: the comment {} in #{first_issue} does not count, and the command was posted again in #{second_issue}",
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
