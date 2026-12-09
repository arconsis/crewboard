//! The chain of registry issues from the comments (spec/board#registry-chain).
//!
//! The first registry issue is `registry_issue` of the board config. An owner command
//! `/crew registry-next #<n>` in an issue names the next one, and it counts only when the issue
//! `<n>` points back with an older `/crew registry-from #<this issue>`. Both count only from
//! the root owner, and never when they were edited. The first next-command that counts freezes
//! its issue (at its own comment, or at its `at=`); the next issue counts from its back pointer
//! on (or from the `since=` of the pointer). [`read_chain`] follows the commands and returns the
//! registry log: the comments of every issue that count, issue by issue. The readers of the log
//! sort it by comment id, as they did for one issue: GitHub comment ids rise with time across
//! all issues. Pure: the caller reads the comments.
//!
//! The maintainer group is no input here. The chain decides which comments are the log, and
//! the group comes from the log: a link that a maintainer could make would let the group
//! decide about its own source.

use super::CREW_PREFIX;
use crate::base::SeenLink;
use crate::comments::Comment;
use crate::config::{BoardConfig, Chain, Link, RegistryLimits};
use crate::owner_cmd::{self, OwnerCommand};
use std::collections::HashMap;

/// Does the link command of the comment `c` count by its author and its history? Only a
/// comment of the root owner that was never edited does. Else a note that starts with `what`.
///
/// Why the edit rule: a comment id says when a comment was created, not when it got its text.
/// An earlier comment that is edited into a next-command would freeze the issue at that
/// earlier comment, and every later comment of the issue would stop counting.
fn link_counts(cfg: &BoardConfig, c: &Comment, what: &str, notes: &mut Vec<String>) -> bool {
    let why = if c.body.starts_with(CREW_PREFIX) {
        return false;
    } else if !cfg.is_root_owner(&c.author, c.author_id) {
        format!(
            "only the root owner {} makes a link of the registry chain, and this comment is of {}",
            cfg.owner_login, c.author
        )
    } else if c.edited() {
        "the comment was edited, and an edited link command never counts; post the command again as a new comment".to_string()
    } else {
        return true;
    };
    let note = format!("{what} (comment {}) ignored: {why}", c.id);
    if !notes.contains(&note) {
        notes.push(note);
    }
    false
}

/// A valid back pointer of a registry issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    /// The id of the `/crew registry-from` comment.
    pub at: u64,
    /// The first comment id of the issue that counts: `at`, or the `since=` of the command.
    pub from: u64,
}

/// The valid back pointers of a registry issue with the comments `target` to the issue `prev`,
/// in comment order: each comment `/crew registry-from #<prev>` of the root owner that was
/// never edited. A back pointer that names another issue is none for `prev`. The form with
/// `since=` sets the lower bound of the issue below the comment itself, and it replaces every
/// older back pointer: the list then starts with it.
pub fn back_pointers(
    cfg: &BoardConfig,
    target: &[Comment],
    prev: u64,
    notes: &mut Vec<String>,
) -> Vec<Pointer> {
    let mut sorted: Vec<&Comment> = target.iter().collect();
    sorted.sort_by_key(|c| c.id);
    let mut out = Vec::new();
    for c in sorted {
        let Ok(Some(OwnerCommand::RegistryFrom { issue, since })) = owner_cmd::parse(&c.body)
        else {
            continue;
        };
        if issue != prev || !link_counts(cfg, c, &format!("registry-from #{prev}"), notes) {
            continue;
        }
        // a `since=` pointer replaces every older back pointer of the issue: the root owner
        // repairs with it a pointer that left a part of the log out. A next-command that is
        // older than it then does not count
        if since.is_some() {
            out.clear();
        }
        out.push(Pointer {
            at: c.id,
            from: since.map_or(c.id, |s| s.min(c.id)),
        });
    }
    out
}

/// A next-command of an issue that may count.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    /// The id of the command comment.
    comment: u64,
    /// The issue that it names.
    to: u64,
    /// Where it freezes its issue: `comment`, or its `at=`.
    freeze: u64,
}

/// The next-commands among `here`, the comments of the registry issue `issue` from its lower
/// bound `from` on, in comment order. `chain` holds the numbers of the earlier issues. A
/// command that names this issue or an earlier issue of the chain (a cycle) is ignored, and so
/// is one with an `at=` that is not below the command comment or that is below the lower bound.
/// Whether the target points back is the caller's check.
fn candidates(
    cfg: &BoardConfig,
    here: &[Comment],
    (issue, from): (u64, u64),
    chain: &[u64],
    notes: &mut Vec<String>,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    for c in here {
        let Ok(Some(OwnerCommand::RegistryNext { issue: to, at })) = owner_cmd::parse(&c.body)
        else {
            continue;
        };
        if !link_counts(cfg, c, &format!("registry-next #{to}"), notes) {
            continue;
        }
        let why = if to == issue {
            format!("#{to} is this registry issue")
        } else if chain.contains(&to) {
            format!("#{to} is an earlier registry issue of the chain")
        } else if let Some(a) = at.filter(|a| *a >= c.id || *a < from) {
            format!(
                "`at={a}` must be a comment id of #{issue} before this command and not before the first comment of #{issue} that counts ({from})"
            )
        } else {
            out.push(Candidate {
                comment: c.id,
                to,
                freeze: at.unwrap_or(c.id),
            });
            continue;
        };
        notes.push(ignored(to, c.id, &why));
    }
    out
}

/// Is `c` a `/crew` command comment (headerless)? For the notes that count the commands
/// outside the part of an issue that is read; who wrote it is not checked there.
fn crew_command(c: &Comment) -> bool {
    !c.body.starts_with(CREW_PREFIX) && matches!(owner_cmd::parse(&c.body), Ok(Some(_)))
}

/// The note of a next-command that does not count.
fn ignored(to: u64, comment: u64, why: &str) -> String {
    format!("registry-next #{to} (comment {comment}) ignored: {why}")
}

/// Why a read of the comments of the issue `issue` is not the answer for that issue: a comment
/// of another issue or of another repo. The caller makes it an error of the read: a list that
/// is not the list of the issue must never read as an empty issue.
pub fn foreign_comment(cfg: &BoardConfig, issue: u64, comments: &[Comment]) -> Option<String> {
    comments
        .iter()
        .find(|c| c.issue != issue || !cfg.is_main_repo(&c.repo))
        .map(|c| {
            format!(
                "the comments of the registry issue {}#{issue} hold the comment {} of {}#{}",
                cfg.main_repo(),
                c.id,
                c.repo,
                c.issue
            )
        })
}

/// The registry log of a chain read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRead {
    /// The comments that count, issue by issue in the order of the chain: each issue ascending
    /// by id. The readers sort by id.
    pub comments: Vec<Comment>,
    pub chain: Chain,
    /// What was ignored: link commands that do not count, and how many comments of an issue
    /// are outside the part that is read.
    pub notes: Vec<String>,
}

/// Follow the chain from `registry_issue`. `fetch(issue, log)` returns every comment of the
/// issue `issue` of the main repo, or `None` when there is no such issue; `log` is the registry
/// log up to the issue that names `issue`. An error of `fetch` is the error of the read: an
/// issue that cannot be read for a moment is never an issue that is not there.
///
/// A next-command counts when its target holds a valid back pointer ([`back_pointers`]) that is
/// OLDER than the command (a smaller comment id): the pointer exists first, as `registry-move`
/// does it. A back pointer that comes later must not make an old next-command count: the issue
/// would be frozen at that old comment, and its later log (a reject, a remove of a maintainer)
/// would stop counting. The first next-command that counts wins. A target without such a back
/// pointer, or one that is not there, makes that command not count (a note), and a later
/// next-command of the issue is still looked at.
pub fn read_chain<E>(
    cfg: &BoardConfig,
    limits: RegistryLimits,
    mut fetch: impl FnMut(u64, &[Comment]) -> Result<Option<Vec<Comment>>, E>,
) -> Result<ChainRead, E> {
    let mut out = ChainRead {
        comments: Vec::new(),
        chain: Chain {
            links: Vec::new(),
            limits,
        },
        notes: Vec::new(),
    };
    // each issue is read once, also one that only a next-command without effect names
    let mut read: HashMap<u64, Option<Vec<Comment>>> = HashMap::new();
    // (issue, `/crew` commands after its freeze): told at the end, with the current issue
    let mut late_commands: Vec<(u64, usize)> = Vec::new();
    // `from`: the lower bound of the issue; `pointer`: the comment of its back pointer
    let (mut issue, mut from, mut pointer) = (cfg.registry_issue, 0u64, 0u64);
    let mut all = fetch(issue, &[])?.unwrap_or_default();
    loop {
        all.sort_by_key(|c| c.id);
        let total = all.len();
        let (mut here, early): (Vec<Comment>, Vec<Comment>) =
            all.into_iter().partition(|c| c.id >= from);
        early_notes(&early, issue, from, pointer, &mut out.notes);
        let cands = candidates(
            cfg,
            &here,
            (issue, from),
            &out.chain.issues(),
            &mut out.notes,
        );
        // (the next-command, its back pointer, the comments of the next issue)
        let mut next: Option<(Candidate, Pointer, Vec<Comment>)> = None;
        let mut log: Option<Vec<Comment>> = None;
        // the next-commands that do not count for their target
        let mut skipped: Vec<Candidate> = Vec::new();
        for cand in cands {
            let Candidate { comment, to, .. } = cand;
            if let Some((first, ..)) = &next {
                out.notes.push(ignored(
                    to,
                    comment,
                    &format!(
                        "comment {} moved the registry of #{issue} to #{} already; a next-command after the one that counts is never read",
                        first.comment, first.to
                    ),
                ));
                continue;
            }
            let target = match read.get(&to) {
                Some(t) => t.clone(),
                None => {
                    let log = log
                        .get_or_insert_with(|| out.comments.iter().chain(&here).cloned().collect());
                    let t = fetch(to, log)?;
                    read.insert(to, t.clone());
                    t
                }
            };
            let Some(target) = target else {
                out.notes.push(ignored(
                    to,
                    comment,
                    &format!("#{to} is not there (the main repo has no such issue)"),
                ));
                skipped.push(cand);
                continue;
            };
            let pointers = back_pointers(cfg, &target, issue, &mut out.notes);
            let why = match pointers.iter().find(|p| p.at < comment) {
                Some(p) => {
                    next = Some((cand, *p, target));
                    continue;
                }
                None if pointers.is_empty() => format!(
                    "#{to} holds no valid `/crew registry-from #{issue}` (a comment of the root owner that was never edited); `crewboard registry-move` makes a registry issue with it"
                ),
                None => format!(
                    "the `/crew registry-from #{issue}` of #{to} is newer than this command, and a back pointer counts only for a next-command that comes after it; post `/crew registry-next #{to}` again as a new comment in #{issue}"
                ),
            };
            out.notes.push(ignored(to, comment, &why));
            skipped.push(cand);
        }
        if let Some((cand, ..)) = &next {
            let (freeze, to) = (cand.freeze, cand.to);
            let (kept, after): (Vec<Comment>, Vec<Comment>) =
                here.into_iter().partition(|c| c.id <= freeze);
            here = kept;
            // the command itself is no lost comment when its `at=` freezes the issue before it
            let lost = after.iter().filter(|c| c.id != cand.comment).count();
            if lost > 0 {
                out.notes.push(format!(
                    "registry #{issue}: {lost} comment(s) after the move to #{to} (comment {freeze}) are not read"
                ));
            }
            let commands = after
                .iter()
                .filter(|c| c.id != cand.comment && crew_command(c))
                .count();
            if commands > 0 {
                late_commands.push((issue, commands));
            }
            // an earlier next-command to the same issue does not count any more (a repair),
            // and the freeze is later than the one of that command: the comments between the
            // two freezes count now. `at=` restores the old freeze
            if let Some(old) = skipped
                .iter()
                .find(|s| s.to == to && s.comment < cand.comment && s.freeze < freeze)
            {
                let between = here
                    .iter()
                    .filter(|c| c.id > old.freeze && c.id != cand.comment)
                    .count();
                if between > 0 {
                    out.notes.push(format!(
                        "registry #{issue}: the next-command of comment {} does not count, and #{issue} is frozen at comment {freeze} now: {between} comment(s) after comment {} count that did not count before. To restore the old freeze, the root owner deletes comment {} and posts `/crew registry-next #{to} at={}`",
                        old.comment, old.freeze, cand.comment, old.freeze
                    ));
                }
            }
        }
        out.chain.links.push(Link {
            issue,
            comments: total,
            from,
            frozen_at: next.as_ref().map(|n| n.0.freeze),
            moved_by: next.as_ref().map(|n| n.0.comment),
        });
        out.comments.extend(here);
        match next {
            Some((cand, p, target)) => {
                (issue, from, pointer, all) = (cand.to, p.from, p.at, target)
            }
            None => break,
        }
    }
    for (frozen, n) in late_commands {
        out.notes.push(format!(
            "{n} `/crew` command(s) in #{frozen} after the move do not count; post them in #{issue}"
        ));
    }
    Ok(out)
}

/// The notes for the comments `early` of the issue `issue` before its lower bound `from`.
/// `pointer` is the comment of its back pointer.
fn early_notes(early: &[Comment], issue: u64, from: u64, pointer: u64, notes: &mut Vec<String>) {
    if early.is_empty() {
        return;
    }
    let bound = if from == pointer {
        format!("its `/crew registry-from` (comment {from})")
    } else {
        format!("comment {from} (the `since=` of its `/crew registry-from`, comment {pointer})")
    };
    notes.push(format!(
        "registry #{issue}: {} comment(s) before {bound} are not read",
        early.len()
    ));
    let commands = early.iter().filter(|c| crew_command(c)).count();
    if commands > 0 {
        notes.push(format!(
            "{commands} `/crew` command(s) in #{issue} before its back pointer do not count"
        ));
    }
}

/// The memory of a chain read: every link with its lower bound and its freeze, and for the
/// current issue the highest comment id of the log (`comments`: the log of the read).
pub fn memory_of(chain: &Chain, comments: &[Comment]) -> Vec<SeenLink> {
    let last = chain.links.len().saturating_sub(1);
    chain
        .links
        .iter()
        .enumerate()
        .map(|(i, l)| SeenLink {
            issue: l.issue,
            from: Some(l.from),
            frozen_at: l.frozen_at,
            read_to: (i == last)
                .then(|| {
                    comments
                        .iter()
                        .filter(|c| c.issue == l.issue)
                        .map(|c| c.id)
                        .max()
                })
                .flatten(),
        })
        .collect()
}

/// How a chain that a read resolved differs from the chain that this host read before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// The chain does not reach the issue `lost` after `at` any more.
    Lost {
        at: u64,
        lost: u64,
        /// The remembered freeze of `at` and the remembered lower bound of `lost`.
        frozen_at: Option<u64>,
        from: Option<u64>,
        /// The issue that the chain names after `at` now, and the comment of that command.
        now: Option<(u64, u64)>,
    },
    /// The issue `issue` (after `prev`) counts from another comment than before.
    From {
        prev: u64,
        issue: u64,
        seen: u64,
        now: u64,
        /// The remembered freeze of `prev`.
        frozen_at: Option<u64>,
    },
    /// The issue `issue` is frozen at another comment than before. `command`: the comment of
    /// the next-command that counts now; `next`: the issue after it.
    Freeze {
        issue: u64,
        next: u64,
        seen: u64,
        now: u64,
        command: u64,
    },
    /// The issue `issue` was the current one, and it is now frozen below a comment that this
    /// host read in it (`read_to`).
    Below {
        issue: u64,
        next: u64,
        read_to: u64,
        now: u64,
        command: u64,
    },
}

/// The first difference between the remembered chain `seen` and the chain `now` that is not a
/// plain move. Every frozen link of the memory must be in the chain with the same issue, the
/// same lower bound and the same freeze. The current issue of the memory must be at the same
/// place with the same lower bound; it may be frozen now, but not below a comment that this
/// host read in it. A value that the memory does not hold (an older form of the state file) is
/// not compared. A memory that starts at another first issue is the memory of another board
/// config: no cut (the caller stores the new chain).
pub fn chain_cut(seen: &[SeenLink], now: &Chain) -> Option<Cut> {
    if seen.first().map(|s| s.issue) != now.links.first().map(|l| l.issue) {
        return None;
    }
    for (i, s) in seen.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| &seen[p]);
        let Some(l) = now.links.get(i).filter(|l| l.issue == s.issue) else {
            let before = &now.links[i - 1];
            return Some(Cut::Lost {
                at: before.issue,
                lost: s.issue,
                frozen_at: prev.and_then(|p| p.frozen_at),
                from: s.from,
                now: now
                    .links
                    .get(i)
                    .map(|l| (l.issue, before.moved_by.unwrap_or(0))),
            });
        };
        if let (Some(f), Some(p)) = (s.from.filter(|f| *f != l.from), prev) {
            return Some(Cut::From {
                prev: p.issue,
                issue: s.issue,
                seen: f,
                now: l.from,
                frozen_at: p.frozen_at,
            });
        }
        let (Some(z), Some(next)) = (l.frozen_at, now.links.get(i + 1)) else {
            continue;
        };
        let command = l.moved_by.unwrap_or(z);
        if let Some(after) = seen.get(i + 1) {
            // another next issue is a lost issue: the next round says so
            if after.issue != next.issue {
                continue;
            }
            // the back pointer changed too: its repair (`since=`, then the next-command with
            // `at=`) also restores the freeze, and it needs no deletion
            if let Some(f) = after.from.filter(|f| *f != next.from) {
                return Some(Cut::From {
                    prev: s.issue,
                    issue: after.issue,
                    seen: f,
                    now: next.from,
                    frozen_at: s.frozen_at,
                });
            }
            if let Some(was) = s.frozen_at.filter(|w| *w != z) {
                return Some(Cut::Freeze {
                    issue: s.issue,
                    next: next.issue,
                    seen: was,
                    now: z,
                    command,
                });
            }
        } else if let Some(r) = s.read_to.filter(|r| z < *r) {
            return Some(Cut::Below {
                issue: s.issue,
                next: next.issue,
                read_to: r,
                now: z,
                command,
            });
        }
    }
    None
}

/// The text of the refusal `registry-chain-cut` for the main repo `repo`. `state_file` is the
/// state file of this host that holds the memory, when the reader knows it.
pub fn cut_text(repo: &str, cut: Cut, state_file: Option<&std::path::Path>) -> String {
    let closed = "Nothing is read from this log: the part that this host does not see any more may hold a reject, and an agent that the log of this host rejected must not be trusted again";
    let file = state_file.map_or_else(
        || "the state file of this agent".to_string(),
        |p| format!("the state file {}", p.display()),
    );
    let by_hand = format!(
        "the operator of this host removes the key `registry_chain_seen` from {file} and runs the command again"
    );
    let at_of = |z: Option<u64>| z.map_or_else(String::new, |z| format!(" at={z}"));
    // a memory in an earlier form does not hold the freeze
    let unknown = |z: Option<u64>, issue: u64| {
        if z.is_some() {
            String::new()
        } else {
            format!(
                " (this host does not remember where #{issue} was frozen: add `at=<the comment id of the old freeze>` when you know it, or the comments of #{issue} up to the new command count)"
            )
        }
    };
    let slot = |issue: u64| {
        format!(
            "If {repo}#{issue} is full (2500 comments), delete one obsolete comment of it first"
        )
    };
    match cut {
        Cut::Lost {
            at,
            lost,
            frozen_at,
            from,
            now,
        } => {
            let since = from.map_or_else(
                || format!("<id of the first comment of #{lost} that must count>"),
                |f| f.to_string(),
            );
            let next = format!("`/crew registry-next #{lost}{}`", at_of(frozen_at));
            let (state, first, other) = match now {
                None => (
                    format!("deleted or edited; the log now ends in #{at}"),
                    String::new(),
                    format!("If the owner confirms that the log ends in #{at}"),
                ),
                Some((n, command)) => (
                    format!("deleted, edited or replaced; the log now goes on in #{n}"),
                    format!(
                        "first delete the comment {command} of {repo}#{at} (the `/crew registry-next #{n}` that counts now: a next-command after the one that counts is never read), then "
                    ),
                    format!("If the owner confirms that the log goes on in #{n}"),
                ),
            };
            format!(
                "the registry chain is cut: this host read the registry in {repo}#{at} and then in #{lost}, but no `/crew registry-next #{lost}` of #{at} counts any more ({state}). {closed}. Two ways out. The repair, by the root owner: {first}post {next} as a new comment in {repo}#{at}{}. If the `/crew registry-from #{at}` of #{lost} is gone too (deleted or edited), post `/crew registry-from #{at} since={since}` in {repo}#{lost} before that. {}. {other}: {by_hand}",
                unknown(frozen_at, at),
                slot(at)
            )
        }
        Cut::From {
            prev,
            issue,
            seen,
            now,
            frozen_at,
        } => format!(
            "the registry chain is cut: this host read the registry issue {repo}#{issue} from the comment {seen} on, but its `/crew registry-from #{prev}` now lets it count from the comment {now} on (the back pointer was deleted, edited or replaced). {closed}. Two ways out. The repair, by the root owner, two comments in this order: first `/crew registry-from #{prev} since={seen}` in {repo}#{issue}, then `/crew registry-next #{issue}{}` as a new comment in {repo}#{prev}{}. {}. If the owner confirms that #{issue} counts from the comment {now} on: {by_hand}",
            at_of(frozen_at),
            unknown(frozen_at, prev),
            slot(prev)
        ),
        Cut::Freeze {
            issue,
            next,
            seen,
            now,
            command,
        } => format!(
            "the registry chain is cut: this host read the registry issue {repo}#{issue} up to the comment {seen}, where it was frozen, but #{issue} is now frozen at the comment {now} (by the `/crew registry-next #{next}` of the comment {command}). {closed}. Two ways out. The repair, by the root owner: first delete the comment {command} of {repo}#{issue} (a next-command after the one that counts is never read), then post `/crew registry-next #{next} at={seen}` as a new comment in {repo}#{issue}. If the owner confirms that #{issue} is frozen at the comment {now}: {by_hand}"
        ),
        // the freeze may be the right one: a host that read while the chain was cut read
        // comments after the old freeze, and the repair of the root owner restores that freeze.
        // So the text does not ask the root owner to change the command
        Cut::Below {
            issue,
            next,
            read_to,
            now,
            command,
        } => format!(
            "the registry chain is cut: this host read comments of the registry issue {repo}#{issue} up to the comment {read_to}, and the log now freezes #{issue} at the comment {now} (the `/crew registry-next #{next}` of the comment {command}), so comments that this host read do not count any more. {closed}. If the root owner set that freeze on purpose (the repair of a cut chain does: it restores the old freeze, and this host read #{issue} while the chain was cut): {by_hand}. Only if the freeze is wrong, the root owner corrects it: delete the comment {command} of {repo}#{issue}, then post `/crew registry-next #{next}` again as a new comment there"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
    use crate::protocol::signature::{Outgoing, generate_key, sign_message};
    use crate::registry::tests::{cfg, fp, join_comment, owner, pub_line};
    use crate::registry::{build_trust, join_body, resolve};
    use ssh_key::PrivateKey;
    use std::collections::HashMap;

    const L: RegistryLimits = RegistryLimits::GITHUB;

    /// `c` as a comment of the issue `issue` of the main repo (a headerless comment: a signed
    /// one is signed for its issue, see [`join_in`]).
    fn at(mut c: Comment, issue: u64) -> Comment {
        c.issue = issue;
        c
    }

    /// The back pointer of the issue `issue` to `prev`, by the owner, as the comment `id`.
    fn from(issue: u64, id: u64, prev: u64) -> Comment {
        at(owner(id, &format!("/crew registry-from #{prev}")), issue)
    }

    /// A join request that is signed for the issue `issue`.
    fn join_in(issue: u64, id: u64, name: &str, key: &PrivateKey, item: &str) -> Comment {
        let mut c = at(owner(id, ""), issue);
        let msg = sign_message(
            key,
            &c.issue_ref(),
            Outgoing {
                from: AgentName::parse(name).unwrap(),
                to: To::Owner,
                kind: Kind::Request,
                re: Re::None,
                ts: Timestamp::parse(&crate::clock::format_ts(c.created_epoch)).unwrap(),
            },
            &join_body(item, &pub_line(key, name), "rt", "h"),
        )
        .unwrap();
        c.body = msg.to_comment();
        c
    }

    /// The issues that exist in `all`, plus `empty` (issues without a comment).
    fn read_with(cfg: &BoardConfig, all: &[Comment], empty: &[u64]) -> ChainRead {
        let r = read_chain::<()>(cfg, L, |issue, _| {
            let of: Vec<Comment> = all.iter().filter(|c| c.issue == issue).cloned().collect();
            Ok(
                (!of.is_empty() || issue == cfg.registry_issue || empty.contains(&issue))
                    .then_some(of),
            )
        })
        .unwrap();
        cfg.registry_chain.set(r.chain.clone());
        r
    }

    /// Read the chain from `all` (the comments of every issue) and keep it in `cfg`. An issue
    /// without a comment in `all` does not exist, but the first one.
    fn read(cfg: &BoardConfig, all: &[Comment]) -> ChainRead {
        read_with(cfg, all, &[])
    }

    fn approve(k: &PrivateKey, name: &str, item: &str) -> String {
        format!("/crew approve {name} role=dev key={} item={item}", fp(k))
    }

    #[test]
    fn without_a_next_command_the_chain_is_the_first_issue() {
        let c = cfg();
        let r = read(&c, &[owner(1, "hello"), owner(2, "/crew reject x@y")]);
        assert_eq!(r.chain.issues(), [2]);
        assert_eq!(r.chain.links[0].frozen_at, None);
        assert_eq!(r.chain.links[0].comments, 2);
        assert_eq!(r.comments.len(), 2);
        assert!(r.notes.is_empty(), "{:?}", r.notes);
        assert_eq!(c.registry_post().unwrap(), 2);
        assert!(c.is_registry("example-org/app", 2));
        assert!(!c.is_registry("example-org/app", 7));
    }

    #[test]
    fn the_first_valid_next_command_freezes_the_issue_and_the_log_goes_on_in_the_next() {
        let c = cfg();
        let (ka, kb) = (generate_key().unwrap(), generate_key().unwrap());
        let all = vec![
            join_comment(1, "claude@a", &ka, "PVTI_a"),
            owner(2, &approve(&ka, "claude@a", "PVTI_a")),
            owner(10, "/crew registry-next #7"),
            // after the move, in the frozen issue: a reject, a second next-command, a join
            owner(11, "/crew reject claude@a"),
            owner(12, "/crew registry-next #9"),
            join_comment(13, "hermes@b", &kb, "PVTI_b"),
            // the next issue: the back pointer, then the log goes on
            from(7, 9, 2),
            join_in(7, 20, "hermes@b", &kb, "PVTI_b"),
            at(owner(21, &approve(&kb, "hermes@b", "PVTI_b")), 7),
        ];
        let r = read(&c, &all);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[0].frozen_at, Some(10));
        assert_eq!(r.chain.links[0].comments, 6);
        assert_eq!(
            (
                r.chain.links[1].comments,
                r.chain.links[1].from,
                r.chain.links[1].frozen_at
            ),
            (3, 9, None)
        );
        let ids: Vec<u64> = r.comments.iter().map(|c| c.id).collect();
        assert_eq!(ids, [1, 2, 10, 9, 20, 21]);
        assert_eq!(
            r.notes,
            [
                "registry-next #9 (comment 12) ignored: comment 10 moved the registry of #2 to #7 already; a next-command after the one that counts is never read",
                "registry #2: 3 comment(s) after the move to #7 (comment 10) are not read",
                "2 `/crew` command(s) in #2 after the move do not count; post them in #7",
            ]
        );
        // the writers go to the last issue, the readers know both
        assert_eq!(c.registry_post().unwrap(), 7);
        assert_eq!(c.registry_shown(), 7);
        assert!(c.is_registry("example-org/app", 2) && c.is_registry("EXAMPLE-ORG/app", 7));
        assert!(!c.is_registry("example-org/app-2", 7));
        assert!(c.registry_unread("example-org/app", 2, 11));
        assert!(c.registry_unread("example-org/app", 7, 8));
        assert!(!c.registry_unread("example-org/app", 2, 10));
        assert!(!c.registry_unread("example-org/app", 7, 20));
        assert!(!c.registry_unread("example-org/app", 5, 11), "a ticket");
        // the log decides: the reject after the move does not count, the join and the approval
        // of the next issue do
        let reg = resolve(&c, &r.comments);
        assert!(reg.agents["claude@a"].approved());
        assert!(reg.agents["hermes@b"].approved());
        assert_eq!(reg.agents["hermes@b"].join.as_ref().unwrap().comment_id, 20);
    }

    /// The checks that compare a comment id with the registry log (`Span::covers`,
    /// `Trust::at`) hold across the chain: the ids rise with time across all issues, and the
    /// readers sort the log by id.
    #[test]
    fn a_span_of_an_earlier_issue_covers_by_comment_id_across_the_chain() {
        let c = cfg();
        let k = generate_key().unwrap();
        let all = vec![
            join_comment(1, "claude@a", &k, "PVTI_a"),
            owner(2, &approve(&k, "claude@a", "PVTI_a")),
            from(7, 9, 2),
            owner(10, "/crew registry-next #7"),
            at(owner(30, "/crew role claude@a coordinator"), 7),
            at(owner(40, "/crew reject claude@a"), 7),
        ];
        let r = read(&c, &all);
        let reg = resolve(&c, &r.comments);
        let spans = &reg.agents["claude@a"].spans;
        assert_eq!(
            spans.iter().map(|s| (s.from, s.to)).collect::<Vec<_>>(),
            [(2, Some(30)), (30, Some(40))]
        );
        let trust = build_trust(&reg, &HashMap::new(), 15);
        // a ticket comment between the approval and the move, between the move and the role
        // change, after the role change, and after the reject
        use crate::rules::Role;
        assert_eq!(trust.at("claude@a", 5).map(|s| s.role), Some(Role::Dev));
        assert_eq!(trust.at("claude@a", 25).map(|s| s.role), Some(Role::Dev));
        assert_eq!(
            trust.at("claude@a", 35).map(|s| s.role),
            Some(Role::Coordinator)
        );
        assert!(trust.at("claude@a", 41).is_none());
    }

    /// The next issue may hold an old log: the registry of another initiative, an abandoned
    /// registry. Its comments before the back pointer count for nothing, also the commands of
    /// the root owner there (a maintainer add, a coordinator role, a reject).
    #[test]
    fn the_comments_of_the_next_issue_before_its_back_pointer_count_for_nothing() {
        let mut c = crate::registry::tests::crew_cfg(None);
        c.owner_id = Some(1);
        let k = generate_key().unwrap();
        let root = |issue: u64, id: u64, text: &str| {
            let mut x = at(owner(id, text), issue);
            x.author_id = Some(1);
            x
        };
        let mut join = join_comment(1, "claude@a", &k, "PVTI_a");
        join.author = "dev-a".into();
        let log = |pointer: u64| {
            vec![
                // this board, then the old log of the issue 7, by the root owner
                join.clone(),
                root(7, 2, "/crew maintainer add mallory id=666"),
                root(7, 3, "/crew reject claude@a"),
                root(7, 4, "/crew approve claude@a role=coordinator"),
                root(2, 5, &approve(&k, "claude@a", "PVTI_a")),
                root(7, pointer, "/crew registry-from #2"),
                root(2, 11, "/crew registry-next #7"),
            ]
        };
        let r = read(&c, &log(10));
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[1].from, 10);
        assert!(
            r.notes.contains(
                &"registry #7: 3 comment(s) before its `/crew registry-from` (comment 10) are not read"
                    .to_string()
            ),
            "{:?}",
            r.notes
        );
        let reg = resolve(&c, &r.comments);
        assert!(
            reg.maintainers.members.is_empty(),
            "no maintainer of the old log"
        );
        let a = &reg.agents["claude@a"];
        assert!(a.approved() && !a.rejected);
        assert_eq!(a.approval.as_ref().unwrap().role, crate::rules::Role::Dev);
        assert!(c.registry_unread("example-org/app", 7, 4));
        // control: with the back pointer as the first comment of the issue, the same commands
        // are part of the log and count
        let mut early = log(10);
        early.retain(|x| x.id != 10);
        early.push(root(7, 0, "/crew registry-from #2"));
        let r = read(&c, &early);
        assert_eq!(r.chain.issues(), [2, 7]);
        let reg = resolve(&c, &r.comments);
        assert_eq!(reg.maintainers.members.len(), 1);
        assert!(reg.agents["claude@a"].rejected);
    }

    /// A back pointer that comes after a next-command must not make that old command count:
    /// the issue would be frozen at the old comment, and its later log would be gone.
    #[test]
    fn a_back_pointer_that_is_newer_than_the_next_command_does_not_set_the_log_back() {
        let c = cfg();
        let k = generate_key().unwrap();
        let log = |pointer: u64| {
            vec![
                join_comment(1, "claude@a", &k, "PVTI_a"),
                owner(2, &approve(&k, "claude@a", "PVTI_a")),
                // a next-command without effect (the issue 7 has no back pointer at that time)
                owner(10, "/crew registry-next #7"),
                owner(11, "/crew reject claude@a"),
                from(7, pointer, 2),
            ]
        };
        let r = read(&c, &log(20));
        assert_eq!(r.chain.issues(), [2], "{:?}", r.notes);
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 10) ignored: the `/crew registry-from #2` of #7 is newer than this command, and a back pointer counts only for a next-command that comes after it; post `/crew registry-next #7` again as a new comment in #2"
            ]
        );
        assert_eq!(r.comments.len(), 4);
        assert!(resolve(&c, &r.comments).agents["claude@a"].rejected);
        // control: with the pointer first, the command of the comment 10 moves the registry
        let r = read(&c, &log(9));
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[0].frozen_at, Some(10));
        assert!(!resolve(&c, &r.comments).agents["claude@a"].rejected);
        // the next-command as a new comment moves the registry, and the reject stays in the log
        let mut again = log(20);
        again.push(owner(30, "/crew registry-next #7"));
        let r = read(&c, &again);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[0].frozen_at, Some(30));
        assert!(resolve(&c, &r.comments).agents["claude@a"].rejected);
        assert!(
            r.notes.contains(
                &"registry #2: the next-command of comment 10 does not count, and #2 is frozen at comment 30 now: 1 comment(s) after comment 10 count that did not count before. To restore the old freeze, the root owner deletes comment 30 and posts `/crew registry-next #7 at=10`"
                    .to_string()
            ),
            "{:?}",
            r.notes
        );
    }

    #[test]
    fn a_next_command_counts_only_when_its_target_points_back() {
        let c = crate::registry::tests::crew_cfg(None);
        let by = |issue: u64, id: u64, who: &str, text: &str| {
            let mut x = at(owner(id, text), issue);
            x.author = who.into();
            x
        };
        let next = owner(10, "/crew registry-next #7");
        // control: a back pointer of the owner
        let r = read(&c, &[next.clone(), from(7, 9, 2)]);
        assert_eq!(r.chain.issues(), [2, 7]);
        // the target has comments, but no back pointer
        let r = read(&c, &[next.clone(), at(owner(9, "hello"), 7)]);
        assert_eq!(r.chain.issues(), [2]);
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 10) ignored: #7 holds no valid `/crew registry-from #2` (a comment of the root owner that was never edited); `crewboard registry-move` makes a registry issue with it"
            ]
        );
        assert_eq!(c.registry_post().unwrap(), 2, "nothing is frozen");
        // an empty target, and a back pointer to another issue
        assert_eq!(
            read_with(&c, std::slice::from_ref(&next), &[7])
                .chain
                .issues(),
            [2]
        );
        assert_eq!(read(&c, &[next.clone(), from(7, 9, 3)]).chain.issues(), [2]);
        // a back pointer of an account that is no owner
        let r = read(
            &c,
            &[next.clone(), by(7, 9, "dev-a", "/crew registry-from #2")],
        );
        assert_eq!(r.chain.issues(), [2]);
        // an edited back pointer, also by its author
        let mut edited = from(7, 9, 2);
        edited.author_id = Some(1);
        edited.updated_epoch += 60;
        edited.updated = "2026-10-15T14:09:00Z".into();
        edited.set_editors(&[("owner-login", 1)]);
        assert_eq!(read(&c, &[next.clone(), edited]).chain.issues(), [2]);
        // a target that is not there: the command does not count, the read is no error
        let r = read(&c, std::slice::from_ref(&next));
        assert_eq!(r.chain.issues(), [2]);
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 10) ignored: #7 is not there (the main repo has no such issue)"
            ]
        );
        // a later next-command of the issue is still looked at: the first VALID one wins
        let r = read(
            &c,
            &[next, owner(11, "/crew registry-next #8"), from(8, 9, 2)],
        );
        assert_eq!(r.chain.issues(), [2, 8]);
        assert_eq!(r.chain.links[0].frozen_at, Some(11));
    }

    #[test]
    fn a_target_that_cannot_be_read_for_a_moment_is_an_error_of_the_read() {
        let c = cfg();
        let r = read_chain(&c, L, |issue, _| {
            if issue == 7 {
                Err("HTTP 502")
            } else {
                Ok(Some(vec![owner(1, "/crew registry-next #7")]))
            }
        });
        assert_eq!(r.unwrap_err(), "HTTP 502");
        assert!(c.registry_post().is_err(), "no chain was kept");
        // control: the same target, not there (404): the read passes
        let r = read_chain::<&str>(&c, L, |issue, _| {
            Ok((issue == 2).then(|| vec![owner(1, "/crew registry-next #7")]))
        });
        assert_eq!(r.unwrap().chain.issues(), [2]);
    }

    #[test]
    fn a_list_with_a_comment_of_another_issue_is_not_the_list_of_the_issue() {
        let c = cfg();
        assert_eq!(foreign_comment(&c, 7, &[from(7, 9, 2)]), None);
        assert_eq!(foreign_comment(&c, 7, &[]), None);
        assert_eq!(
            foreign_comment(&c, 7, &[from(7, 9, 2), owner(10, "x")]).unwrap(),
            "the comments of the registry issue example-org/app#7 hold the comment 10 of example-org/app#2"
        );
        let mut other = from(7, 9, 2);
        other.repo = "example-org/app-2".into();
        assert!(foreign_comment(&c, 7, &[other]).is_some());
    }

    #[test]
    fn a_next_command_counts_only_from_an_owner_and_never_as_a_cycle() {
        let c = crate::registry::tests::crew_cfg(None);
        let by = |id: u64, who: &str, text: &str| {
            let mut x = owner(id, text);
            x.author = who.into();
            x
        };
        // an agent account, and a person that is no maintainer: no move
        let r = read(
            &c,
            &[
                by(1, "dev-a", "/crew registry-next #7"),
                by(2, "mallory", "/crew registry-next #7"),
                from(7, 3, 2),
            ],
        );
        assert_eq!(r.chain.issues(), [2]);
        assert_eq!(r.comments.len(), 2, "nothing is frozen");
        assert_eq!(c.registry_post().unwrap(), 2);
        // the issue itself is no next issue
        let r = read(&c, &[owner(1, "/crew registry-next #2")]);
        assert_eq!(r.chain.issues(), [2]);
        assert_eq!(
            r.notes,
            ["registry-next #2 (comment 1) ignored: #2 is this registry issue"]
        );
        // a cycle: #7 names #2 again, then a valid one
        let r = read(
            &c,
            &[
                owner(1, "/crew registry-next 7"),
                from(7, 0, 2),
                at(owner(5, "/crew registry-next #2"), 7),
                at(owner(6, "/crew registry-next #8"), 7),
                from(8, 4, 7),
                at(owner(9, "hello"), 8),
            ],
        );
        assert_eq!(r.chain.issues(), [2, 7, 8]);
        assert_eq!(
            r.notes,
            ["registry-next #2 (comment 5) ignored: #2 is an earlier registry issue of the chain"]
        );
        assert_eq!(c.registry_post().unwrap(), 8);
    }

    /// Only the root owner makes a link. A maintainer's next-command or back pointer never
    /// counts: inside its stretch, outside it, and after its remove comment was deleted. The
    /// group of the maintainers is no input of the chain.
    #[test]
    fn only_the_root_owner_makes_a_link_and_never_with_an_edited_comment() {
        let mut c = crate::registry::tests::crew_cfg(None);
        c.owner_id = Some(1);
        let by = |issue: u64, id: u64, who: &str, uid: u64, text: &str| {
            let mut x = at(owner(id, text), issue);
            x.author = who.into();
            x.author_id = Some(uid);
            x
        };
        let root = |issue: u64, id: u64, text: &str| by(issue, id, "owner-login", 1, text);
        let maint = |issue: u64, id: u64, text: &str| by(issue, id, "maint-a", 501, text);
        let add = root(2, 1, "/crew maintainer add maint-a id=501");
        let t = add.created_epoch;
        let later = |mut x: Comment, secs: i64| {
            x.created_epoch = t + secs;
            x.updated_epoch = t + secs;
            x
        };
        let (next, back) = ("/crew registry-next #7", "/crew registry-from #2");
        // control: both commands of the root owner
        let r = read(&c, &[add.clone(), root(7, 50, back), root(2, 60, next)]);
        assert_eq!(r.chain.issues(), [2, 7]);
        // the next-command of a maintainer inside its stretch
        let r = read(
            &c,
            &[
                add.clone(),
                root(7, 50, back),
                later(maint(2, 60, next), 10),
            ],
        );
        assert_eq!(r.chain.issues(), [2]);
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 60) ignored: only the root owner owner-login makes a link of the registry chain, and this comment is of maint-a"
            ]
        );
        // the back pointer of a maintainer inside its stretch
        let r = read(
            &c,
            &[
                add.clone(),
                later(maint(7, 50, back), 10),
                root(2, 60, next),
            ],
        );
        assert_eq!(r.chain.issues(), [2]);
        assert!(
            r.notes.contains(
                &"registry-from #2 (comment 50) ignored: only the root owner owner-login makes a link of the registry chain, and this comment is of maint-a"
                    .to_string()
            ),
            "{:?}",
            r.notes
        );
        // both of the maintainer: before its add, after its remove, and after that remove
        // comment was deleted (the first review sequence)
        let remove = later(root(2, 2, "/crew maintainer remove maint-a id=501"), 20);
        for (name, log) in [
            (
                "before the add",
                vec![
                    add.clone(),
                    later(maint(7, 50, back), -9),
                    later(maint(2, 60, next), -5),
                ],
            ),
            (
                "after the remove",
                vec![
                    add.clone(),
                    remove.clone(),
                    later(maint(7, 50, back), 30),
                    later(maint(2, 60, next), 40),
                ],
            ),
            (
                "the remove comment is deleted",
                vec![
                    add.clone(),
                    later(maint(7, 50, back), 30),
                    later(maint(2, 60, next), 40),
                ],
            ),
        ] {
            let r = read(&c, &log);
            assert_eq!(r.chain.issues(), [2], "{name}");
            assert_eq!(r.comments.len(), log.len() - 1, "{name}: nothing is frozen");
        }
        // another account with the login of the root owner: the user id is the person
        let r = read(
            &c,
            &[root(7, 50, back), by(2, 60, "owner-login", 777, next)],
        );
        assert_eq!(r.chain.issues(), [2]);
        // an edited command of the root owner never counts, whoever edited it. An earlier
        // comment that is edited into a next-command would freeze the issue at that earlier
        // comment: the reject after it would stop counting
        let edited = |mut x: Comment| {
            x.updated_epoch += 600;
            x.updated = "2026-10-15T14:10:00Z".into();
            x.set_editors(&[("owner-login", 1)]);
            x
        };
        let k = generate_key().unwrap();
        let mut join = join_comment(3, "claude@a", &k, "PVTI_a");
        join.author = "dev-a".into();
        let r = read(
            &c,
            &[
                root(7, 0, back),
                join,
                root(2, 4, &approve(&k, "claude@a", "PVTI_a")),
                edited(root(2, 5, next)),
                root(2, 6, "/crew reject claude@a"),
            ],
        );
        assert_eq!(r.chain.issues(), [2]);
        assert!(resolve(&c, &r.comments).agents["claude@a"].rejected);
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 5) ignored: the comment was edited, and an edited link command never counts; post the command again as a new comment"
            ]
        );
        let r = read(&c, &[edited(root(7, 50, back)), root(2, 60, next)]);
        assert_eq!(r.chain.issues(), [2], "an edited back pointer");
    }

    /// `at=` restores a freeze: the repair of a next-command that was deleted. The comments of
    /// the old issue after the old freeze stay out of the log.
    #[test]
    fn at_restores_the_old_freeze_and_a_stale_command_after_it_does_not_count() {
        let c = cfg();
        let k = generate_key().unwrap();
        // the chain as it was: the issue 2 frozen at the comment 10, then a stale reject in it
        let base = |pointer: bool, next: bool| {
            let mut v = vec![
                join_comment(1, "claude@a", &k, "PVTI_a"),
                owner(2, &approve(&k, "claude@a", "PVTI_a")),
                owner(11, "/crew reject claude@a"),
                at(owner(20, "a comment of the new issue"), 7),
            ];
            if pointer {
                v.push(from(7, 9, 2));
            }
            if next {
                v.push(owner(10, "/crew registry-next #7"));
            }
            v
        };
        let with = |pointer: bool, next: bool, more: Vec<Comment>| {
            let mut all = base(pointer, next);
            all.extend(more);
            read(&c, &all)
        };
        let rejected = |r: &ChainRead| resolve(&c, &r.comments).agents["claude@a"].rejected;
        let r = with(true, true, vec![]);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert!(!rejected(&r), "control: the stale reject does not count");
        // the next-command is deleted: the stale reject counts on a reader without the memory
        let r = with(true, false, vec![]);
        assert_eq!(r.chain.issues(), [2]);
        assert!(rejected(&r));
        // a plain next-command freezes the issue at itself: the stale reject counts
        let r = with(true, false, vec![owner(30, "/crew registry-next #7")]);
        assert_eq!(r.chain.links[0].frozen_at, Some(30));
        assert!(rejected(&r));
        // with `at=` the old freeze is back, and the log is the one from before
        let r = with(true, false, vec![owner(30, "/crew registry-next #7 at=10")]);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(
            (r.chain.links[0].frozen_at, r.chain.links[0].moved_by),
            (Some(10), Some(30))
        );
        assert!(!rejected(&r));
        let ids: Vec<u64> = r.comments.iter().map(|c| c.id).collect();
        assert_eq!(ids, [1, 2, 9, 20]);
        assert_eq!(
            r.notes,
            [
                "registry #2: 1 comment(s) after the move to #7 (comment 10) are not read",
                "1 `/crew` command(s) in #2 after the move do not count; post them in #7",
            ]
        );
        assert!(c.registry_unread("example-org/app", 2, 11));
        // an `at=` that is not below the command does not count
        for bad in ["at=30", "at=31"] {
            let r = with(
                true,
                false,
                vec![owner(30, &format!("/crew registry-next #7 {bad}"))],
            );
            assert_eq!(r.chain.issues(), [2], "{bad}");
            assert!(
                r.notes[0].contains(&format!(
                    "`{bad}` must be a comment id of #2 before this command"
                )),
                "{:?}",
                r.notes
            );
        }
        // the back pointer is deleted too: `since=`, then the next-command with `at=`. The old
        // next-command (comment 10) is older than the new pointer and does not count
        let repair = |next: &str| {
            with(
                false,
                true,
                vec![
                    at(owner(40, "/crew registry-from #2 since=9"), 7),
                    owner(41, next),
                ],
            )
        };
        let r = repair("/crew registry-next #7 at=10");
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(
            (r.chain.links[0].frozen_at, r.chain.links[1].from),
            (Some(10), 9)
        );
        assert!(!rejected(&r));
        assert!(
            !r.notes.iter().any(|n| n.contains("did not count before")),
            "{:?}",
            r.notes
        );
        // without `at=` the root owner moves the freeze: a note says what counts now
        let r = repair("/crew registry-next #7");
        assert_eq!(r.chain.links[0].frozen_at, Some(41));
        assert!(rejected(&r));
        assert!(
            r.notes.contains(
                &"registry #2: the next-command of comment 10 does not count, and #2 is frozen at comment 41 now: 1 comment(s) after comment 10 count that did not count before. To restore the old freeze, the root owner deletes comment 41 and posts `/crew registry-next #7 at=10`"
                    .to_string()
            ),
            "{:?}",
            r.notes
        );
        // an `at=` below the lower bound of the issue does not count
        let r = read(
            &c,
            &[
                from(7, 9, 2),
                owner(10, "/crew registry-next #7"),
                at(owner(5, "old"), 7),
                from(8, 12, 7),
                at(owner(13, "/crew registry-next #8 at=5"), 7),
            ],
        );
        assert_eq!(r.chain.issues(), [2, 7], "{:?}", r.notes);
    }

    /// A `since=` back pointer replaces the older back pointers of its issue, so the root owner
    /// repairs a pointer that left a part of the log out. Deleting that `since=` pointer later
    /// brings the older pointer and command back: a host with the memory refuses that.
    #[test]
    fn a_since_pointer_replaces_older_pointers_and_its_deletion_is_a_cut() {
        let c = cfg();
        let k = generate_key().unwrap();
        let mut all = vec![
            join_comment(1, "claude@a", &k, "PVTI_a"),
            owner(2, &approve(&k, "claude@a", "PVTI_a")),
            at(owner(20, "/crew reject claude@a"), 7),
            // the pointer was deleted and posted again without `since=`, with a next-command
            from(7, 40, 2),
            owner(41, "/crew registry-next #7"),
        ];
        let rejected = |r: &ChainRead| resolve(&c, &r.comments).agents["claude@a"].rejected;
        let r = read(&c, &all);
        assert_eq!((r.chain.issues(), r.chain.links[1].from), (vec![2, 7], 40));
        assert!(!rejected(&r), "the reject is before the pointer");
        assert!(
            r.notes.contains(
                &"1 `/crew` command(s) in #7 before its back pointer do not count".to_string()
            ),
            "{:?}",
            r.notes
        );
        // the `since=` pointer alone: the next-command of the comment 41 lost its pointer
        all.push(at(owner(50, "/crew registry-from #2 since=9"), 7));
        let r = read(&c, &all);
        assert_eq!(r.chain.issues(), [2], "{:?}", r.notes);
        // with the next-command again, the log of the issue 7 counts from the comment 9 on
        all.push(owner(51, "/crew registry-next #7 at=10"));
        let r = read(&c, &all);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(
            (r.chain.links[0].frozen_at, r.chain.links[1].from),
            (Some(10), 9)
        );
        assert!(rejected(&r));
        let memory = memory_of(&r.chain, &r.comments);
        assert_eq!(chain_cut(&memory, &r.chain), None);
        // the second review sequence: the `since=` pointer is deleted, and the older pointer
        // and command count again, with the same issues
        all.retain(|x| x.id != 50);
        let r = read(&c, &all);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert!(!rejected(&r));
        assert_eq!(
            chain_cut(&memory, &r.chain),
            Some(Cut::From {
                prev: 2,
                issue: 7,
                seen: 9,
                now: 40,
                frozen_at: Some(10)
            })
        );
    }

    fn seen(issue: u64, from: u64, frozen_at: Option<u64>, read_to: Option<u64>) -> SeenLink {
        SeenLink {
            issue,
            from: Some(from),
            frozen_at,
            read_to,
        }
    }

    /// `(issue, lower bound, freeze, comment of the next-command)` of each link.
    fn chain(links: &[(u64, u64, Option<u64>, Option<u64>)]) -> Chain {
        Chain {
            links: links
                .iter()
                .map(|(issue, from, frozen_at, moved_by)| Link {
                    issue: *issue,
                    comments: 1,
                    from: *from,
                    frozen_at: *frozen_at,
                    moved_by: *moved_by,
                })
                .collect(),
            limits: L,
        }
    }

    #[test]
    fn the_memory_passes_only_the_same_chain_and_a_move() {
        let memory = [seen(2, 0, Some(10), None), seen(7, 9, None, Some(25))];
        // the same chain, and a move of the current issue after what this host read
        let same = chain(&[(2, 0, Some(10), Some(10)), (7, 9, None, None)]);
        assert_eq!(chain_cut(&memory, &same), None);
        let moved = chain(&[
            (2, 0, Some(10), Some(10)),
            (7, 9, Some(25), Some(30)),
            (8, 29, None, None),
        ]);
        assert_eq!(chain_cut(&memory, &moved), None);
        // no memory, the memory of another first issue, and a memory without the values (the
        // older forms of the state file): nothing to compare
        assert_eq!(chain_cut(&[], &same), None);
        assert_eq!(chain_cut(&[seen(3, 0, None, None)], &same), None);
        let plain = |issue| SeenLink {
            issue,
            from: None,
            frozen_at: None,
            read_to: None,
        };
        let other = chain(&[(2, 0, Some(12), Some(12)), (7, 40, None, None)]);
        assert_eq!(chain_cut(&[plain(2), plain(7)], &other), None);
        // the memory of a read: the highest comment id of the current issue
        let mut log = vec![owner(1, "a"), at(owner(9, "b"), 7), at(owner(25, "c"), 7)];
        log[0].issue = 2;
        assert_eq!(memory_of(&same, &log), memory);
        let file = Some(std::path::Path::new("/cfg/state/t.agent.json"));
        let by_hand = "the operator of this host removes the key `registry_chain_seen` from the state file /cfg/state/t.agent.json and runs the command again";
        // the chain ends before a remembered issue
        let cut = chain_cut(&memory, &chain(&[(2, 0, None, None)])).unwrap();
        assert_eq!(
            cut,
            Cut::Lost {
                at: 2,
                lost: 7,
                frozen_at: Some(10),
                from: Some(9),
                now: None
            }
        );
        assert_eq!(
            cut_text("example-org/app", cut, file),
            format!(
                "the registry chain is cut: this host read the registry in example-org/app#2 and then in #7, but no `/crew registry-next #7` of #2 counts any more (deleted or edited; the log now ends in #2). Nothing is read from this log: the part that this host does not see any more may hold a reject, and an agent that the log of this host rejected must not be trusted again. Two ways out. The repair, by the root owner: post `/crew registry-next #7 at=10` as a new comment in example-org/app#2. If the `/crew registry-from #2` of #7 is gone too (deleted or edited), post `/crew registry-from #2 since=9` in example-org/app#7 before that. If example-org/app#2 is full (2500 comments), delete one obsolete comment of it first. If the owner confirms that the log ends in #2: {by_hand}"
            )
        );
        // the chain goes another way: the wrong command must go first
        let cut = chain_cut(
            &memory,
            &chain(&[(2, 0, Some(12), Some(12)), (8, 11, None, None)]),
        )
        .unwrap();
        let text = cut_text("example-org/app", cut, None);
        assert!(
            text.contains("the log now goes on in #8")
                && text.contains("first delete the comment 12 of example-org/app#2 (the `/crew registry-next #8` that counts now: a next-command after the one that counts is never read), then post `/crew registry-next #7 at=10` as a new comment in example-org/app#2")
                && text.contains("from the state file of this agent"),
            "{text}"
        );
        // another lower bound: higher (a part is left out) and lower
        for now in [40, 4] {
            let cut = chain_cut(
                &memory,
                &chain(&[(2, 0, Some(10), Some(41)), (7, now, None, None)]),
            )
            .unwrap();
            assert_eq!(
                cut,
                Cut::From {
                    prev: 2,
                    issue: 7,
                    seen: 9,
                    now,
                    frozen_at: Some(10)
                }
            );
            let text = cut_text("example-org/app", cut, file);
            assert!(
                text.contains(&format!("now lets it count from the comment {now} on (the back pointer was deleted, edited or replaced)"))
                    && text.contains("first `/crew registry-from #2 since=9` in example-org/app#7, then `/crew registry-next #7 at=10` as a new comment in example-org/app#2")
                    && text.ends_with(by_hand),
                "{text}"
            );
        }
        // another freeze of a frozen issue
        let cut = chain_cut(
            &memory,
            &chain(&[(2, 0, Some(30), Some(31)), (7, 9, None, None)]),
        )
        .unwrap();
        let text = cut_text("example-org/app", cut, file);
        assert!(
            text.contains("up to the comment 10, where it was frozen, but #2 is now frozen at the comment 30 (by the `/crew registry-next #7` of the comment 31)")
                && text.contains("first delete the comment 31 of example-org/app#2 (a next-command after the one that counts is never read), then post `/crew registry-next #7 at=10` as a new comment in example-org/app#2")
                && text.ends_with(by_hand),
            "{text}"
        );
        // the current issue of the memory is frozen below a comment that this host read
        let cut = chain_cut(
            &memory,
            &chain(&[
                (2, 0, Some(10), Some(10)),
                (7, 9, Some(20), Some(31)),
                (8, 29, None, None),
            ]),
        )
        .unwrap();
        assert_eq!(
            cut,
            Cut::Below {
                issue: 7,
                next: 8,
                read_to: 25,
                now: 20,
                command: 31
            }
        );
        let text = cut_text("example-org/app", cut, file);
        assert!(
            text.contains("this host read comments of the registry issue example-org/app#7 up to the comment 25, and the log now freezes #7 at the comment 20")
                && text.contains(&format!("If the root owner set that freeze on purpose (the repair of a cut chain does: it restores the old freeze, and this host read #7 while the chain was cut): {by_hand}. Only if the freeze is wrong, the root owner corrects it"))
                && !text.contains("Two ways out"),
            "{text}"
        );
        // a memory in an earlier form does not hold the freeze: the text says so
        let cut = chain_cut(
            &[
                SeenLink {
                    frozen_at: None,
                    ..memory[0]
                },
                memory[1],
            ],
            &chain(&[(2, 0, None, None)]),
        )
        .unwrap();
        let text = cut_text("example-org/app", cut, file);
        assert!(
            text.contains("post `/crew registry-next #7` as a new comment in example-org/app#2 (this host does not remember where #2 was frozen: add `at=<the comment id of the old freeze>` when you know it"),
            "{text}"
        );
    }

    #[test]
    fn a_writer_never_gets_the_first_issue_before_the_registry_was_read() {
        let c = cfg();
        // not read: an error, not the first issue
        let e = c.registry_post().unwrap_err();
        assert!(
            matches!(&e, crate::error::CbError::Config(m) if m.contains("the registry was not read")),
            "{e:?}"
        );
        assert!(c.registry_current().is_err());
        // a reader knows the first issue, and a link shows it
        assert!(c.is_registry("example-org/app", 2));
        assert_eq!(c.registry_shown(), 2);
        assert_eq!(c.registry_warning(), None);
        // control: after a read the writer gets the current issue
        read(&c, &[owner(1, "/crew registry-next #7"), from(7, 0, 2)]);
        assert_eq!(c.registry_post().unwrap(), 7);
        // a clone of the config shares the chain
        assert_eq!(c.clone().registry_post().unwrap(), 7);
    }

    /// `n` comments in the issue 2, read with the limits `warn 3, reserve 5, full 6`.
    fn with_count(n: u64) -> BoardConfig {
        let c = cfg();
        let all: Vec<Comment> = (1..=n).map(|i| owner(i, "x")).collect();
        let limits = RegistryLimits::parse("3,5,6").unwrap();
        let r = read_chain::<()>(&c, limits, |_, _| Ok(Some(all.clone()))).unwrap();
        c.registry_chain.set(r.chain);
        c
    }

    #[test]
    fn from_the_reserve_on_a_registry_post_is_refused_and_from_the_warning_count_it_warns() {
        // below the warning count: a post, no warning
        let c = with_count(2);
        assert_eq!(c.registry_post().unwrap(), 2);
        assert_eq!(c.registry_warning(), None);
        // from the warning count: a post and a warning
        let c = with_count(4);
        assert_eq!(c.registry_post().unwrap(), 2);
        assert_eq!(
            c.registry_warning().unwrap(),
            "the registry issue example-org/app#2 has 4 of 6 comments; the root owner moves the registry to a new issue: `crewboard registry-move`"
        );
        // in the reserve: refused, and the move still gets the issue
        let c = with_count(5);
        let e = c.registry_post().unwrap_err();
        let crate::error::CbError::Refused(r) = &e else {
            panic!("{e:?}")
        };
        assert_eq!(r.rule, crate::base::ids::REGISTRY_FULL);
        assert_eq!(
            r.message,
            "the registry issue example-org/app#2 has 5 comments; GitHub allows 6, and the last 1 are kept for the move. Nothing was posted. The root owner moves the registry to a new issue: `crewboard registry-move`"
        );
        assert_eq!(c.registry_current().unwrap().issue, 2);
        // full: the text says how to make room
        let c = with_count(6);
        let e = c.registry_post().unwrap_err();
        let crate::error::CbError::Refused(r) = &e else {
            panic!("{e:?}")
        };
        assert_eq!(r.rule, crate::base::ids::REGISTRY_FULL);
        assert!(
            r.message.contains("is full: it has 6 comments")
                && r.message
                    .contains("deletes one obsolete comment of the issue by hand")
                && r.message.contains("`crewboard registry-move`"),
            "{}",
            r.message
        );
    }
}
