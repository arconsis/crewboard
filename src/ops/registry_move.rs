//! `crewboard registry-move` (spec/board#registry-chain).
//!
//! GitHub refuses a comment on an issue with 2500 comments. The owner or a maintainer moves the
//! registry to a new issue in one step:
//!
//! 1. make the next registry issue in the main repo (label and title as `init` does);
//! 2. post the back pointer `/crew registry-from #<current>` as its first comment: the issue
//!    counts from that comment on;
//! 3. lock it;
//! 4. post the next-command `/crew registry-next #<n>` in the current registry issue. That
//!    comment freezes the current issue; every reader goes on in the new one;
//! 5. say in the body of the old issue that it moved, and move the pin.
//!
//! `registry_issue` of the board config stays the first issue. The command closes nothing and
//! deletes nothing. A second run after a failure takes the issue of the first run: an open
//! issue with the label that holds the back pointer of the current issue and nothing after it
//! (or, when the first run stopped before the back pointer, an open issue with the label and
//! the title and no comment).
//!
//! An issue with the label that holds a valid back pointer to an issue of the chain, and that
//! the chain does not reach, is a registry issue that the chain lost (its next-command was
//! deleted or edited). The move stops with `registry-chain-cut` before it makes anything: a new
//! issue next to the lost one would leave the log of the lost one out for ever.

use super::init::{
    REGISTRY_LABEL, Report, ensure_lock, mark_moved, new_registry_issue, registry_title,
};
use super::{Backend, Ctx, Global, load_world, require_maintainer, resolve_board_config};
use crate::backend::record::{IssueState, IssueSummary, Record};
use crate::base::{BackendError, ids};
use crate::error::{CbError, CbResult};
use crate::owner_cmd::{registry_from_text, registry_next_text};
use crate::registry::chain::back_pointer_in;
use crate::state::StateCache;

/// The issue of an earlier run that this run takes, and whether it holds the back pointer.
struct LeftOver {
    issue: IssueSummary,
    has_pointer: bool,
}

/// Look at every issue with the registry label that is not in the chain (open or closed, with
/// any title). `Ok(Some)`: the issue of an earlier run. `Err`: an issue that the chain lost.
/// `labelled` are the issues with the label, `comments_of` reads the comments of one.
fn left_over(
    ctx: &Ctx,
    log: &[crate::comments::Comment],
    chain: &[u64],
    current: u64,
    labelled: Vec<IssueSummary>,
    comments_of: impl Fn(u64) -> CbResult<Vec<crate::comments::Comment>>,
) -> CbResult<Option<LeftOver>> {
    let main = ctx.main_repo();
    let title = registry_title(&ctx.cfg.initiative);
    let mut labelled: Vec<IssueSummary> = labelled
        .into_iter()
        .filter(|i| !chain.contains(&i.number))
        .collect();
    labelled.sort_by_key(|i| i.number);
    let mut found: Option<LeftOver> = None;
    for i in labelled {
        let comments = comments_of(i.number)?;
        let points = chain
            .iter()
            .find_map(|p| back_pointer_in(&ctx.cfg, log, &comments, *p).map(|ptr| (*p, ptr.at)));
        let n = i.number;
        match points {
            // the issue of an earlier run: it points to the current issue and has no log
            Some((p, at)) if p == current && i.open && comments.iter().all(|c| c.id <= at) => {
                found = found.or(Some(LeftOver {
                    issue: i,
                    has_pointer: true,
                }));
            }
            Some((p, _)) if p == current => {
                return Err(CbError::refused(
                    ids::REGISTRY_CHAIN_CUT,
                    format!(
                        "{main}#{n} is a registry issue that the chain lost: it holds `/crew registry-from #{p}` and a log (or it is closed), but no `/crew registry-next #{n}` in #{p} counts (deleted or edited). The repair: post `/crew registry-next #{n}` as a new comment in {main}#{p}; no new issue is needed. If #{n} must not be the registry, remove the label `{REGISTRY_LABEL}` from it, then run `crewboard registry-move` again. Nothing was made or posted"
                    ),
                ));
            }
            Some((p, _)) => {
                return Err(CbError::refused(
                    ids::REGISTRY_CHAIN_CUT,
                    format!(
                        "{main}#{n} holds `/crew registry-from #{p}`, but the registry of #{p} went on in another issue and the chain does not reach #{n}. A host that read #{n} as the registry refuses the chain of today. The move stays blocked while #{n} has the label `{REGISTRY_LABEL}`: if the chain of today is right, the owner removes that label from #{n}, then `crewboard registry-move` runs again. Nothing was made or posted"
                    ),
                ));
            }
            // an earlier run made the issue and stopped before the back pointer
            None if i.open && i.title == title && comments.is_empty() => {
                found = found.or(Some(LeftOver {
                    issue: i,
                    has_pointer: false,
                }));
            }
            None => {}
        }
    }
    Ok(found)
}

pub fn run(g: &Global) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let ctx = Ctx::load(Backend::owner()?, cfg, g.dir()?)?;
    let world = load_world(&ctx, &[], &mut StateCache::default())?;
    require_maintainer(&ctx, "moves the registry to a new issue")?;
    let chain = ctx.cfg.registry_chain.get().ok_or_else(|| {
        CbError::config("the registry chain was not read (an error in crewboard: report it)")
    })?;
    let cur = ctx.cfg.registry_current()?;
    let main = ctx.main_repo().to_string();
    // a registry issue that the chain lost stops the move, whatever the comment count is
    let client = ctx.client();
    let named = ctx.cfg.maintainers().named_set();
    let earlier = left_over(
        &ctx,
        &world.registry_comments,
        &chain.issues(),
        cur.issue,
        client.issues_labelled(&main, REGISTRY_LABEL, IssueState::All)?,
        |n| Ok(crate::feed::issue_comments(client, &main, n, None, &named)?.0),
    )?;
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
    let mut rep = Report::default();
    // 1. the next issue: the one of an earlier run, else a new one
    let (next, node, locked, has_pointer) = match earlier {
        Some(l) => {
            rep.line(format!(
                "next registry issue #{}: exists (an earlier run made it)",
                l.issue.number
            ));
            (
                l.issue.number,
                l.issue.node_id,
                l.issue.locked,
                l.has_pointer,
            )
        }
        None => {
            let title = registry_title(&ctx.cfg.initiative);
            let (n, node) = new_registry_issue(client, &main, &title)?;
            rep.line(format!("next registry issue #{n}: created"));
            (n, node, false, false)
        }
    };
    if next == 0 || node.is_empty() {
        return Err(
            BackendError::Shape("the new registry issue has no number or node id".into()).into(),
        );
    }
    // 2. the back pointer, before the next-command: a reader takes the new issue only with it,
    // and only from this comment on
    if has_pointer {
        rep.line(format!("back pointer in #{next}: exists"));
    } else {
        let text = registry_from_text(cur.issue);
        let (id, _) = crate::feed::post_comment(client, &main, next, &text)?;
        rep.line(format!(
            "back pointer posted in #{next}: {text} (comment {id})"
        ));
    }
    ensure_lock(client, &main, next, locked, &mut rep);
    // 3. the command in the current issue: from this comment on the issue is frozen. The reserve
    // of the issue is for this comment, so no reserve check here
    let text = registry_next_text(next);
    let (id, url) = crate::feed::post_comment(client, &main, cur.issue, &text)
        .map_err(|e| ctx.cfg.registry_post_error(cur.issue, e))?;
    rep.line(format!(
        "owner command posted: {text} (comment {id}, {url})"
    ));
    // 4. the readers must follow now: read the chain again
    crate::ctx::read_registry(
        client,
        &ctx.cfg,
        &mut crate::state::PollState::default(),
        None,
    )?;
    if ctx.cfg.registry_shown() != next {
        return Err(CbError::config(format!(
            "the command is posted, but the registry chain still ends in {main}#{}: `crewboard status` shows the registry note that says why",
            ctx.cfg.registry_shown()
        )));
    }
    // 5. the old issue says that it moved, and the pin moves (best effort)
    mark_moved(client, &main, cur.issue, next, &node, &mut rep);
    Ok(format!(
        "the registry moved from {main}#{} to {main}#{next}. Every crewboard reads the new issue from its next command on; comments that are posted in #{} from now on are not read. `registry_issue` in .crewboard.toml stays {}\n",
        cur.issue, cur.issue, ctx.cfg.registry_issue
    ))
}
