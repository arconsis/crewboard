//! `crewboard registry-move` (spec/board#registry-chain).
//!
//! GitHub refuses a comment on an issue with 2500 comments. The owner or a maintainer moves the
//! registry to a new issue in one step: make the next registry issue in the main repo (label,
//! title, lock and pin as `init` does), then post the owner command `/crew registry-next #<n>`
//! in the current registry issue. That comment freezes the current issue; every reader goes on
//! in the new one. `registry_issue` of the board config stays the first issue.
//!
//! The command closes nothing and deletes nothing. A second run after a failure between the two
//! steps finds the issue of the first run (open, with the label and the title, not in the chain,
//! without a comment) and posts the command.

use super::init::{
    REGISTRY_LABEL, Report, ensure_lock, ensure_pin, new_registry_issue, registry_title,
};
use super::{Backend, Ctx, Global, load_world, require_maintainer, resolve_board_config};
use crate::backend::record::{IssueState, Record};
use crate::base::{BackendError, ids};
use crate::error::{CbError, CbResult};
use crate::owner_cmd::registry_next_text;
use crate::state::StateCache;

pub fn run(g: &Global) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let ctx = Ctx::load(Backend::owner()?, cfg, g.dir()?)?;
    load_world(&ctx, &[], &mut StateCache::default())?;
    require_maintainer(&ctx, "moves the registry to a new issue")?;
    let chain = ctx.cfg.registry_chain.get().ok_or_else(|| {
        CbError::config("the registry chain was not read (an error in crewboard: report it)")
    })?;
    let cur = ctx.cfg.registry_current()?;
    let main = ctx.main_repo().to_string();
    if cur.comments < chain.limits.warn {
        return Ok(format!(
            "nothing to do: the registry issue {main}#{} has {} of {} comments; a move is useful from {} comments on\n",
            cur.issue, cur.comments, chain.limits.full, chain.limits.warn
        ));
    }
    // a full issue cannot take the command: say how to make room, before anything is made
    if cur.comments >= chain.limits.full {
        return Err(CbError::refused(
            ids::REGISTRY_FULL,
            ctx.cfg
                .registry_full_text(cur.issue, cur.comments, chain.limits),
        ));
    }
    let client = ctx.client();
    let mut rep = Report::default();
    // 1. the next issue: the one that an earlier run made and did not name yet, else a new one
    let title = registry_title(&ctx.cfg.initiative);
    // (an issue with comments is never taken: a comment from before the move would count at
    // the place of its id, and anybody with Write access can make such an issue)
    let mut candidates: Vec<_> = client
        .issues_labelled(&main, REGISTRY_LABEL, IssueState::Open)?
        .into_iter()
        .filter(|i| i.title == title && chain.link(i.number).is_none())
        .collect();
    candidates.sort_by_key(|i| i.number);
    let mut left_over = None;
    for i in candidates {
        let (comments, _) = crate::feed::issue_comments(
            client,
            &main,
            i.number,
            None,
            &crate::base::Named::default(),
        )?;
        if !comments.is_empty() {
            // an issue that looks like a registry issue with a log, and that the chain does
            // not reach: most likely the next-command to it was deleted or edited. A new issue
            // would leave its log out for ever, so the move stops and the owner decides
            return Err(CbError::refused(
                ids::REGISTRY_CHAIN_CUT,
                format!(
                    "{main}#{n} has the label and the title of a registry issue and {k} comment(s), but the registry chain ends in #{cur} and does not reach it. If #{n} was the registry before (the `/crew registry-next #{n}` comment in #{cur} was deleted or edited), post `/crew registry-next #{n}` again as a new comment in {main}#{cur}: no new issue is needed. If #{n} is not a registry issue of this board, close it or change its title, then run `crewboard registry-move` again. Nothing was made or posted",
                    n = i.number,
                    k = comments.len(),
                    cur = cur.issue
                ),
            ));
        }
        // the lowest number without a comment: the issue of an earlier run
        left_over = left_over.or(Some(i));
    }
    let (next, node, locked) = match left_over {
        Some(i) => {
            rep.line(format!(
                "next registry issue #{}: exists (an earlier run made it)",
                i.number
            ));
            (i.number, i.node_id, i.locked)
        }
        None => {
            let (n, node) = new_registry_issue(client, &main, &title)?;
            rep.line(format!("next registry issue #{n}: created"));
            (n, node, false)
        }
    };
    if next == 0 || node.is_empty() {
        return Err(
            BackendError::Shape("the new registry issue has no number or node id".into()).into(),
        );
    }
    ensure_lock(client, &main, next, locked, &mut rep);
    // a pin that fails is reported, never fatal: the move matters more
    if let Err(e) = ensure_pin(client, &main, next, &node, &mut rep) {
        rep.line(format!("registry pin: NOT pinned ({e})"));
    }
    // 2. the command in the current issue: from this comment on the issue is frozen. The reserve
    // of the issue is for this comment, so no reserve check here
    let text = registry_next_text(next);
    let (id, url) = crate::feed::post_comment(client, &main, cur.issue, &text)
        .map_err(|e| ctx.cfg.registry_post_error(cur.issue, e))?;
    rep.line(format!(
        "owner command posted: {text} (comment {id}, {url})"
    ));
    Ok(format!(
        "the registry moved from {main}#{} to {main}#{next}. Every crewboard reads the new issue from its next command on; comments that are posted in #{} from now on are not read. `registry_issue` in .crewboard.toml stays {}\n",
        cur.issue, cur.issue, ctx.cfg.registry_issue
    ))
}
