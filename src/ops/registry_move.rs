//! `crewboard registry-move` (spec/board#registry-chain).
//!
//! GitHub refuses a comment on an issue with 2500 comments. The root owner moves the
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
//! deletes nothing but its own next-command when another move was faster. Only the root owner
//! runs it: a link of the chain counts only from the root owner.
//!
//! A second run after a failure takes the issue of the first run: an open issue with the label
//! that holds the back pointer of the current issue and nothing else (or, when the first run
//! stopped before the back pointer, an open issue with the label and the title and no
//! comment). A run that finds the move done checks the body line and the pin again.
//!
//! An issue with the label that holds a valid back pointer to an issue of the chain and more
//! than that, and that the chain does not reach, may be a registry issue that the chain lost
//! (its next-command was deleted or edited). The move stops with `registry-chain-cut` before it
//! makes anything: a new issue next to a lost one would leave the log of the lost one out for
//! ever. An issue that holds only a back pointer never was a part of the log (the left-over of
//! a run that failed, or of a move that lost a race): it does not stop the move.

use super::init::{
    REGISTRY_LABEL, Report, ensure_lock, finish_move, mark_moved, new_registry_issue,
    registry_title,
};
use super::{Backend, Ctx, Global, load_world, resolve_board_config};
use crate::backend::record::{IssueState, IssueSummary, Record};
use crate::base::{BackendError, ids};
use crate::ctx::require_root_owner;
use crate::error::{CbError, CbResult};
use crate::owner_cmd::{registry_from_text, registry_next_text};
use crate::registry::chain::back_pointers;
use crate::state::StateCache;

/// The issue of an earlier run that this run takes, and whether it holds the back pointer.
struct LeftOver {
    issue: IssueSummary,
    has_pointer: bool,
}

/// Look at every issue with the registry label that is not in the chain (open or closed, with
/// any title). `Ok(Some)`: the issue of an earlier run. `Err`: an issue with a log that the
/// chain does not reach. `labelled` are the issues with the label, `comments_of` reads the
/// comments of one.
fn left_over(
    ctx: &Ctx,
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
            .find(|p| !back_pointers(&ctx.cfg, &comments, **p, &mut Vec::new()).is_empty());
        let n = i.number;
        match points {
            // only a back pointer and nothing else: the issue never held a part of the log.
            // An open one that points to the current issue is the issue of an earlier run
            Some(p) if comments.len() == 1 => {
                if *p == current && i.open {
                    found = found.or(Some(LeftOver {
                        issue: i,
                        has_pointer: true,
                    }));
                }
            }
            Some(p) => {
                let where_now = if *p == current {
                    format!("no `/crew registry-next #{n}` in #{p} counts")
                } else {
                    format!("the registry of #{p} goes on in another issue")
                };
                return Err(CbError::refused(
                    ids::REGISTRY_CHAIN_CUT,
                    format!(
                        "{main}#{n} is an issue with the label `{REGISTRY_LABEL}` and a back pointer (`/crew registry-from #{p}` of the root owner) that the registry chain does not reach: {where_now}. It holds more than the back pointer, so it may be a registry issue that the chain lost (a `/crew registry-next` that was deleted or edited), or an issue that never was in the chain. Read its comments before any repair. If it was the registry, repair the chain first: a host that read it names the exact comments in its `registry-chain-cut` refusal. If it never was, or if the chain of today is right, the owner removes the label `{REGISTRY_LABEL}` from #{n}. The move stays blocked while #{n} has the label. Then run `crewboard registry-move` again. Nothing was made or posted"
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
    let backend = Backend::owner()?;
    require_root_owner(backend.client(), &cfg, "moves the registry to a new issue")?;
    let ctx = Ctx::load(backend, cfg, g.dir()?)?;
    load_world(&ctx, &[], &mut StateCache::default())?;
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
        &chain.issues(),
        cur.issue,
        client.issues_labelled(&main, REGISTRY_LABEL, IssueState::All)?,
        |n| Ok(crate::feed::issue_comments(client, &main, n, None, &named)?.0),
    )?;
    if cur.comments < chain.limits.warn {
        println!(
            "nothing to do: the registry issue {main}#{} has {} of {} comments; a move is useful from {} comments on",
            cur.issue, cur.comments, chain.limits.full, chain.limits.warn
        );
        // a run that stopped after the next-command left the body line and the pin undone
        if let [.., before, _] = chain.links.as_slice() {
            finish_move(
                client,
                &main,
                before.issue,
                cur.issue,
                &mut Report::default(),
            );
        }
        return Ok(String::new());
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
    let shown = ctx.cfg.registry_shown();
    let now = ctx.cfg.registry_chain.get();
    // an earlier link of the chain is gone: the chain is shorter, and the command of this run
    // stays (it is right when the chain is repaired)
    if let Some(now) = now.as_deref().filter(|n| n.link(cur.issue).is_none()) {
        let memory = crate::registry::chain::memory_of(&chain, &[]);
        let why = crate::registry::chain::chain_cut(&memory, now).map_or_else(
            || format!("the registry chain now ends in {main}#{shown}"),
            |cut| crate::registry::chain::cut_text(&main, cut, None),
        );
        return Err(CbError::refused(
            ids::REGISTRY_CHAIN_CUT,
            format!(
                "the next-command is posted in #{} (comment {id}) and #{next} is made, but the chain does not reach #{} any more. For the chain that this command read: {why}. After the repair, run `crewboard registry-move` again",
                cur.issue, cur.issue
            ),
        ));
    }
    if shown != next && shown != cur.issue {
        // another move was faster: this command is in the frozen issue, after the freeze
        let deleted = match crate::feed::delete_comment(client, &main, id) {
            Ok(()) => format!("The comment {id} of this run in #{} is deleted", cur.issue),
            Err(e) => format!(
                "The comment {id} of this run in #{} could NOT be deleted ({e}): delete it yourself",
                cur.issue
            ),
        };
        return Err(CbError::config(format!(
            "another move was faster: the registry of {main}#{} goes on in #{shown}, not in #{next}. {deleted}. #{next} is a left-over of this run and holds only its back pointer: remove its label `{REGISTRY_LABEL}` or close it",
            cur.issue
        )));
    }
    if shown != next {
        return Err(CbError::config(format!(
            "the command is posted, but the registry chain still ends in {main}#{shown}: `crewboard status` shows the registry note that says why"
        )));
    }
    // 5. the old issue says that it moved, and the pin moves (best effort)
    mark_moved(client, &main, cur.issue, next, &node, &mut rep);
    Ok(format!(
        "the registry moved from {main}#{} to {main}#{next}. Every crewboard reads the new issue from its next command on; comments that are posted in #{} from now on are not read. `registry_issue` in .crewboard.toml stays {}\n",
        cur.issue, cur.issue, ctx.cfg.registry_issue
    ))
}
