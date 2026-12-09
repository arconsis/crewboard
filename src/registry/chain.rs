//! The chain of registry issues from the comments (spec/board#registry-chain).
//!
//! The first registry issue is `registry_issue` of the board config. An owner command
//! `/crew registry-next #<n>` in an issue names the next one, and it counts only when the issue
//! `<n>` points back with `/crew registry-from #<this issue>`. The first next-command that
//! counts freezes its issue at that comment; the next issue counts from its back pointer on.
//! [`read_chain`] follows the commands and returns the registry log: the comments of every issue
//! that count, issue by issue. The readers of the log sort it by comment id, as they did for
//! one issue: GitHub comment ids rise with time across all issues. Pure: the caller reads the
//! comments.

use super::{CREW_PREFIX, maintainer_list, standing_of};
use crate::comments::Comment;
use crate::config::{BoardConfig, Chain, Group, Link, RegistryLimits};
use crate::owner_cmd::{self, OwnerCommand};
use std::collections::HashMap;

/// The maintainer group of the log `before` and of the comments `here`: a remove of a
/// maintainer counts by its time, also when its comment is after a move.
fn group_of(cfg: &BoardConfig, before: &[Comment], here: &[Comment]) -> Group {
    let mut sorted: Vec<&Comment> = before.iter().chain(here).collect();
    sorted.sort_by_key(|c| c.id);
    let list = maintainer_list(cfg, &sorted, &mut Vec::new());
    Group::new(&cfg.owner_login, std::sync::Arc::new(list)).with_root_id(cfg.owner_id)
}

/// Is `c` the word of an owner: a headerless comment of the root owner or of a maintainer
/// inside its stretch, that nobody else edited?
fn owner_word(group: &Group, c: &Comment) -> bool {
    !c.body.starts_with(CREW_PREFIX)
        && standing_of(group, c).grants()
        && c.untrusted_owner_edit().is_none()
}

/// A valid back pointer of a registry issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    /// The id of the `/crew registry-from` comment.
    pub at: u64,
    /// The first comment id of the issue that counts: `at`, or the `since=` of the root owner.
    pub from: u64,
}

/// The valid back pointers of a registry issue with the comments `target` to the issue `prev`,
/// in comment order: each comment `/crew registry-from #<prev>` that is the word of an owner
/// (`group`: the group of the log up to and including `prev`) and was never edited. A back
/// pointer that names another issue is none for `prev`. The form with `since=` sets the lower
/// bound of the issue below the comment itself, so it brings older comments of the issue into
/// the log: it counts only from the root owner, and from a maintainer it is a note. It also
/// replaces every older back pointer: the list then starts with it.
pub fn back_pointers(
    group: &Group,
    target: &[Comment],
    prev: u64,
    notes: &mut Vec<String>,
) -> Vec<Pointer> {
    let mut sorted: Vec<&Comment> = target.iter().collect();
    sorted.sort_by_key(|c| c.id);
    let mut out = Vec::new();
    // the comment of the last `since=` pointer of the root owner
    let mut since_at = None;
    for c in sorted {
        if !owner_word(group, c) || c.edited() {
            continue;
        }
        let Ok(Some(OwnerCommand::RegistryFrom { issue, since })) = owner_cmd::parse(&c.body)
        else {
            continue;
        };
        if issue != prev {
            continue;
        }
        if since.is_some() && !group.is_root_account(&c.author, c.author_id) {
            let note = format!(
                "registry-from #{prev} since= (comment {}) ignored: only the root owner sets `since=`",
                c.id
            );
            if !notes.contains(&note) {
                notes.push(note);
            }
            continue;
        }
        if since.is_some() {
            since_at = Some(c.id);
        }
        out.push(Pointer {
            at: c.id,
            from: since.map_or(c.id, |s| s.min(c.id)),
        });
    }
    // a `since=` pointer of the root owner replaces every older back pointer of the issue: the
    // root owner repairs with it a pointer that was posted without `since=` and left a part
    // of the log out. A next-command that is older than it then does not count
    if let Some(i) = since_at.and_then(|at| out.iter().position(|p| p.at == at)) {
        out.drain(..i);
    }
    out
}

/// The first valid back pointer of `target` to `prev`, with the group of a registry log `log`
/// (every comment that counts, of the whole chain): for `registry-move`, which looks at issues
/// outside the chain.
pub fn back_pointer_in(
    cfg: &BoardConfig,
    log: &[Comment],
    target: &[Comment],
    prev: u64,
) -> Option<Pointer> {
    back_pointers(&group_of(cfg, log, &[]), target, prev, &mut Vec::new())
        .into_iter()
        .next()
}

/// A next-command of an issue that may count: `(comment id, issue that it names)`.
type Candidate = (u64, u64);

/// The next-commands among `here`, the comments of the registry issue `issue` that count, in
/// comment order. `chain` holds the numbers of the earlier issues.
///
/// A next-command counts like every other owner command: a headerless comment of the root owner
/// or of a maintainer inside its stretch. One rule is stricter than for the other owner
/// commands: a next-command that was edited, also by its author, does not count. A comment id
/// says when a comment was created, not when it got its text. An earlier comment that is edited
/// into a next-command would freeze the issue at that earlier comment: every later comment of
/// the issue (a reject, a remove of a maintainer, a role change of the root owner) would stop
/// counting. A command that names this issue or an earlier issue of the chain (a cycle) is
/// ignored. Whether the target points back is the caller's check.
fn candidates(
    group: &Group,
    here: &[Comment],
    issue: u64,
    chain: &[u64],
    notes: &mut Vec<String>,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    for c in here.iter().filter(|c| owner_word(group, c)) {
        let Ok(Some(OwnerCommand::RegistryNext { issue: to })) = owner_cmd::parse(&c.body) else {
            continue;
        };
        if c.edited() {
            notes.push(ignored(to, c.id, "the comment was edited, and an edited next-command never counts; post the command again as a new comment"));
        } else if to == issue {
            notes.push(ignored(to, c.id, &format!("#{to} is this registry issue")));
        } else if chain.contains(&to) {
            notes.push(ignored(
                to,
                c.id,
                &format!("#{to} is an earlier registry issue of the chain"),
            ));
        } else {
            out.push((c.id, to));
        }
    }
    out
}

/// Is `c` an owner command: the word of an owner that starts with `/crew`?
fn owner_command(group: &Group, c: &Comment) -> bool {
    owner_word(group, c) && matches!(owner_cmd::parse(&c.body), Ok(Some(_)))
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
    /// What was ignored: next-commands that do not count, and how many comments of an issue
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
    // (issue, owner commands after its move): told at the end, with the current issue
    let mut late_commands: Vec<(u64, usize)> = Vec::new();
    // `from`: the lower bound of the issue; `pointer`: the comment of its back pointer
    let (mut issue, mut from, mut pointer) = (cfg.registry_issue, 0u64, 0u64);
    let mut all = fetch(issue, &[])?.unwrap_or_default();
    loop {
        all.sort_by_key(|c| c.id);
        let total = all.len();
        let (mut here, early): (Vec<Comment>, Vec<Comment>) =
            all.into_iter().partition(|c| c.id >= from);
        let group = group_of(cfg, &out.comments, &here);
        if !early.is_empty() {
            let bound = if from == pointer {
                format!("its `/crew registry-from` (comment {from})")
            } else {
                format!(
                    "comment {from} (the `since=` of its `/crew registry-from`, comment {pointer})"
                )
            };
            out.notes.push(format!(
                "registry #{issue}: {} comment(s) before {bound} are not read",
                early.len()
            ));
            let commands = early.iter().filter(|c| owner_command(&group, c)).count();
            if commands > 0 {
                out.notes.push(format!(
                    "{commands} owner command(s) in #{issue} before its back pointer do not count"
                ));
            }
        }
        let cands = candidates(&group, &here, issue, &out.chain.issues(), &mut out.notes);
        // (comment of the next-command, next issue, its back pointer, its comments)
        let mut next: Option<(u64, u64, Pointer, Vec<Comment>)> = None;
        let mut log: Option<Vec<Comment>> = None;
        // the next-commands that do not count for their target
        let mut skipped: Vec<Candidate> = Vec::new();
        for (comment, to) in cands {
            if let Some((first, moved_to, ..)) = &next {
                out.notes.push(ignored(
                    to,
                    comment,
                    &format!(
                        "comment {first} moved the registry of #{issue} to #{moved_to} already"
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
            skipped.push((comment, to));
            let Some(target) = target else {
                out.notes.push(ignored(
                    to,
                    comment,
                    &format!("#{to} is not there (the main repo has no such issue)"),
                ));
                continue;
            };
            let pointers = back_pointers(&group, &target, issue, &mut out.notes);
            let why = match pointers.iter().find(|p| p.at < comment) {
                Some(p) => {
                    skipped.pop();
                    next = Some((comment, to, *p, target));
                    continue;
                }
                None if pointers.is_empty() => format!(
                    "#{to} holds no valid `/crew registry-from #{issue}` (a comment of an owner that was never edited); `crewboard registry-move` makes a registry issue with it"
                ),
                None => format!(
                    "the `/crew registry-from #{issue}` of #{to} is newer than this command, and a back pointer counts only for a next-command that comes after it; post `/crew registry-next #{to}` again as a new comment in #{issue}"
                ),
            };
            out.notes.push(ignored(to, comment, &why));
        }
        if let Some((at, to, ..)) = &next {
            let (kept, after): (Vec<Comment>, Vec<Comment>) =
                here.into_iter().partition(|c| c.id <= *at);
            here = kept;
            if !after.is_empty() {
                out.notes.push(format!(
                    "registry #{issue}: {} comment(s) after the move to #{to} (comment {at}) are not read",
                    after.len()
                ));
            }
            let commands = after.iter().filter(|c| owner_command(&group, c)).count();
            if commands > 0 {
                late_commands.push((issue, commands));
            }
            // an earlier next-command to the same issue does not count (its back pointer was
            // deleted and posted again): the comments between the two were after the old
            // freeze, and with the new one they are read
            if let Some((old, _)) = skipped.iter().find(|(c, t)| t == to && c < at) {
                let between = here.iter().filter(|c| c.id > *old && c.id < *at).count();
                if between > 0 {
                    out.notes.push(format!(
                        "registry #{issue}: {between} comment(s) between the next-command of comment {old}, which does not count, and the one of comment {at} now count"
                    ));
                }
            }
        }
        out.chain.links.push(Link {
            issue,
            comments: total,
            from,
            frozen_at: next.as_ref().map(|n| n.0),
        });
        out.comments.extend(here);
        match next {
            Some((_, to, p, target)) => (issue, from, pointer, all) = (to, p.from, p.at, target),
            None => break,
        }
    }
    for (frozen, n) in late_commands {
        out.notes.push(format!(
            "{n} owner command(s) in #{frozen} after the move do not count; post them in #{issue}"
        ));
    }
    Ok(out)
}

/// Where a chain that a read resolved (`now`) leaves the chain that this host read before
/// (`seen`): the issue whose next-command is gone, the issue that it named, and the issue that
/// the log names there now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    /// The last issue that both chains reach.
    pub at: u64,
    /// The next issue of the remembered chain.
    pub lost: u64,
    /// The next issue of the chain now; `None`: the chain ends at `at`.
    pub now: Option<u64>,
}

/// The cut between the remembered chain `seen` and the chain `now`, if `now` does not reach
/// every issue of `seen` in the same order. A longer chain (a move) and an equal chain are no
/// cut. A memory that starts at another first issue is the memory of another board config:
/// no cut (the caller stores the new chain).
pub fn chain_cut(seen: &[u64], now: &[u64]) -> Option<Cut> {
    if seen.first() != now.first() {
        return None;
    }
    let i = seen.iter().zip(now).take_while(|(a, b)| a == b).count();
    (i < seen.len()).then(|| Cut {
        at: seen[i - 1],
        lost: seen[i],
        now: now.get(i).copied(),
    })
}

/// An issue of the chain whose lower bound is higher than the one that this host read before:
/// a part of its log that counted is not read any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Raised {
    /// The issue before `issue` in the chain: its back pointer names it.
    pub prev: u64,
    pub issue: u64,
    /// The remembered lower bound, and the lower bound now.
    pub seen: u64,
    pub now: u64,
}

/// The first issue of the chain `now` (`(issue, lower bound)`) whose lower bound is above the
/// one of the memory `seen` (`(issue, lower bound if remembered)`). The caller made sure that
/// `now` reaches every issue of `seen` ([`chain_cut`]). An equal bound and a lower one (the
/// `since=` of the root owner) are fine, and a bound that is not remembered is none.
pub fn bound_raised(seen: &[(u64, Option<u64>)], now: &[(u64, u64)]) -> Option<Raised> {
    if seen.first().map(|s| s.0) != now.first().map(|n| n.0) {
        return None;
    }
    (1..seen.len().min(now.len())).find_map(|i| {
        let ((issue, was), (_, from)) = (seen[i], now[i]);
        was.filter(|w| from > *w).map(|w| Raised {
            prev: now[i - 1].0,
            issue,
            seen: w,
            now: from,
        })
    })
}

/// The text of the refusal `registry-chain-cut` for a raised lower bound.
pub fn raised_text(repo: &str, r: Raised, state_file: Option<&std::path::Path>) -> String {
    let Raised {
        prev,
        issue,
        seen,
        now,
    } = r;
    let file = state_file.map_or_else(
        || "the state file of this agent".to_string(),
        |p| format!("the state file {}", p.display()),
    );
    format!(
        "the registry chain is cut: this host read the registry issue {repo}#{issue} from the comment {seen} on, but its `/crew registry-from #{prev}` now lets it count only from the comment {now} on (the back pointer was deleted or edited and posted again without `since=`). Nothing is read from this log: the part that is left out may hold a reject, and an agent that the log of this host rejected must not be trusted again. Two ways out. The repair, two comments in this order: first the root owner posts `/crew registry-from #{prev} since={seen}` in {repo}#{issue}, then the owner or a maintainer posts `/crew registry-next #{issue}` again as a new comment in {repo}#{prev}. If the owner confirms that #{issue} counts only from the comment {now} on: the operator of this host removes the key `registry_chain_seen` from {file} and runs the command again"
    )
}

/// The text of the refusal `registry-chain-cut` for the main repo `repo`. `state_file` is the
/// state file of this host that holds the memory, when the reader knows it. `lost_from` is the
/// remembered lower bound of the lost issue, if the memory has it.
pub fn cut_text(
    repo: &str,
    cut: Cut,
    lost_from: Option<u64>,
    state_file: Option<&std::path::Path>,
) -> String {
    let (at, lost) = (cut.at, cut.lost);
    let since = lost_from.map_or_else(
        || format!("<id of the first comment of #{lost} that must count>"),
        |f| f.to_string(),
    );
    let head = format!(
        "the registry chain is cut: this host read the registry in {repo}#{at} and then in #{lost}, but the `/crew registry-next #{lost}` of #{at} does not count any more"
    );
    let closed = "Nothing is read from the other log: an agent that the log of this host rejected must not be trusted again";
    let repost = format!(
        "the owner or a maintainer posts `/crew registry-next #{lost}` again as a new comment in {repo}#{at}. If the `/crew registry-from #{at}` of #{lost} is gone too (deleted or edited), two comments, in this order: first the root owner posts `/crew registry-from #{at} since={since}` in {repo}#{lost}, then `/crew registry-next #{lost}` as a new comment in {repo}#{at}"
    );
    match cut.now {
        None => format!(
            "{head} (deleted or edited; the log now ends in #{at}). {closed}. The repair: {repost}"
        ),
        Some(n) => {
            let file = state_file.map_or_else(
                || "the state file of this agent".to_string(),
                |p| format!("the state file {}", p.display()),
            );
            format!(
                "{head} (deleted, edited or replaced; the log now goes on in #{n}). {closed}. Two ways out. If #{lost} is the right registry: {repost}. If the owner confirms that the log goes on in #{n}: the operator of this host removes the key `registry_chain_seen` from {file} and runs the command again"
            )
        }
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
                "registry-next #9 (comment 12) ignored: comment 10 moved the registry of #2 to #7 already",
                "registry #2: 3 comment(s) after the move to #7 (comment 10) are not read",
                "2 owner command(s) in #2 after the move do not count; post them in #7",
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
                &"registry #2: 1 comment(s) between the next-command of comment 10, which does not count, and the one of comment 30 now count"
                    .to_string()
            ),
            "{:?}",
            r.notes
        );
    }

    /// The repair of a back pointer that was deleted: the root owner posts it again with
    /// `since=`, then the next-command again. The log of the issue counts in full again.
    #[test]
    fn the_root_owner_repairs_a_deleted_back_pointer_with_since() {
        let mut c = crate::registry::tests::crew_cfg(None);
        c.owner_id = Some(1);
        let by = |issue: u64, id: u64, who: &str, uid: u64, text: &str| {
            let mut x = at(owner(id, text), issue);
            x.author = who.into();
            x.author_id = Some(uid);
            x
        };
        let root = |issue: u64, id: u64, text: &str| by(issue, id, "owner-login", 1, text);
        let k = generate_key().unwrap();
        let mut join = join_comment(3, "claude@a", &k, "PVTI_a");
        join.author = "dev-a".into();
        let add = root(2, 1, "/crew maintainer add maint-a id=501");
        let t = add.created_epoch;
        let later = |mut x: Comment| {
            x.created_epoch = t + 10;
            x.updated_epoch = t + 10;
            x
        };
        // the chain as it was, without the back pointer of the issue 7 (comment 9: deleted)
        let cut = vec![
            add,
            join,
            root(2, 4, &approve(&k, "claude@a", "PVTI_a")),
            root(2, 10, "/crew registry-next #7"),
            root(2, 12, "a comment after the move"),
            root(7, 8, "/crew reject claude@a"),
            root(7, 20, "/crew reject claude@a"),
        ];
        let r = read(&c, &cut);
        assert_eq!(r.chain.issues(), [2], "{:?}", r.notes);
        assert!(!resolve(&c, &r.comments).agents["claude@a"].rejected);
        let with = |more: Vec<Comment>| {
            let mut all = cut.clone();
            all.extend(more);
            read(&c, &all)
        };
        // a maintainer cannot set the lower bound: its `since=` form is no back pointer
        let r = with(vec![
            later(by(7, 40, "maint-a", 501, "/crew registry-from #2 since=9")),
            later(by(2, 41, "maint-a", 501, "/crew registry-next #7")),
        ]);
        assert_eq!(r.chain.issues(), [2], "{:?}", r.notes);
        assert!(
            r.notes.contains(
                &"registry-from #2 since= (comment 40) ignored: only the root owner sets `since=`"
                    .to_string()
            ),
            "{:?}",
            r.notes
        );
        // without `since=` the maintainer makes a back pointer, and the issue counts from it on
        let r = with(vec![
            later(by(7, 40, "maint-a", 501, "/crew registry-from #2")),
            later(by(2, 41, "maint-a", 501, "/crew registry-next #7")),
        ]);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[1].from, 40);
        assert!(!resolve(&c, &r.comments).agents["claude@a"].rejected);
        // the pointer of the root owner alone moves nothing: the old next-command is older
        let r = with(vec![root(7, 40, "/crew registry-from #2 since=9")]);
        assert_eq!(r.chain.issues(), [2], "{:?}", r.notes);
        // the pointer with `since=`, then the next-command again: the log of the issue 7 from
        // the comment 9 on counts again, and the reject of the comment 20 rejects
        let r = with(vec![
            root(7, 40, "/crew registry-from #2 since=9"),
            root(2, 41, "/crew registry-next #7"),
        ]);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[0].frozen_at, Some(41));
        assert_eq!(r.chain.links[1].from, 9);
        let ids: Vec<u64> = r.comments.iter().map(|c| c.id).collect();
        assert_eq!(ids, [1, 3, 4, 10, 12, 41, 20, 40]);
        assert!(resolve(&c, &r.comments).agents["claude@a"].rejected);
        for note in [
            "registry #2: 1 comment(s) between the next-command of comment 10, which does not count, and the one of comment 41 now count",
            "registry #7: 1 comment(s) before comment 9 (the `since=` of its `/crew registry-from`, comment 40) are not read",
            "1 owner command(s) in #7 before its back pointer do not count",
        ] {
            assert!(r.notes.contains(&note.to_string()), "{note}: {:?}", r.notes);
        }
        assert!(c.registry_unread("example-org/app", 7, 8));
        assert!(!c.registry_unread("example-org/app", 7, 20));
        assert!(!c.registry_unread("example-org/app", 2, 12));
        // a pointer without `since=` was posted first (the issue then counts from it on): the
        // `since=` pointer of the root owner replaces it, with the next-command again
        let plain = vec![
            later(by(7, 40, "maint-a", 501, "/crew registry-from #2")),
            later(by(2, 41, "maint-a", 501, "/crew registry-next #7")),
        ];
        let mut only_pointer = plain.clone();
        only_pointer.push(root(7, 50, "/crew registry-from #2 since=9"));
        let r = with(only_pointer.clone());
        assert_eq!(
            r.chain.issues(),
            [2],
            "the next-command of the comment 41 lost its pointer: {:?}",
            r.notes
        );
        only_pointer.push(root(2, 51, "/crew registry-next #7"));
        let r = with(only_pointer);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(
            (r.chain.links[0].frozen_at, r.chain.links[1].from),
            (Some(51), 9)
        );
        assert!(resolve(&c, &r.comments).agents["claude@a"].rejected);
        // a `since=` above the comment itself never drops the comment
        let r = with(vec![
            root(7, 40, "/crew registry-from #2 since=99"),
            root(2, 41, "/crew registry-next #7"),
        ]);
        assert_eq!(r.chain.links[1].from, 40);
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
                "registry-next #7 (comment 10) ignored: #7 holds no valid `/crew registry-from #2` (a comment of an owner that was never edited); `crewboard registry-move` makes a registry issue with it"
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

    #[test]
    fn a_next_command_follows_the_maintainer_and_the_edit_rules() {
        let mut c = crate::registry::tests::crew_cfg(None);
        c.owner_id = Some(1);
        let by = |id: u64, who: &str, uid: u64, text: &str| {
            let mut x = owner(id, text);
            x.author = who.into();
            x.author_id = Some(uid);
            x
        };
        let root = |id: u64, text: &str| by(id, "owner-login", 1, text);
        // the back pointer of the issue 7, by the root owner
        let back = {
            let mut x = from(7, 50, 2);
            x.author_id = Some(1);
            x
        };
        let add = root(1, "/crew maintainer add maint-a id=501");
        let t = add.created_epoch;
        let later = |mut x: Comment, secs: i64| {
            x.created_epoch = t + secs;
            x.updated_epoch = t + secs;
            x
        };
        // a maintainer inside its stretch moves the registry, also with its own back pointer
        let r = read(
            &c,
            &[
                add.clone(),
                later(by(60, "maint-a", 501, "/crew registry-next #7"), 10),
                back.clone(),
            ],
        );
        assert_eq!(r.chain.issues(), [2, 7]);
        let own = later(at(by(50, "maint-a", 501, "/crew registry-from #2"), 7), 5);
        let r = read(
            &c,
            &[
                add.clone(),
                later(by(60, "maint-a", 501, "/crew registry-next #7"), 10),
                own.clone(),
            ],
        );
        assert_eq!(r.chain.issues(), [2, 7]);
        // a back pointer of the maintainer from before its add does not count
        let r = read(
            &c,
            &[
                add.clone(),
                later(root(60, "/crew registry-next #7"), 10),
                later(own, -5),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "a back pointer from before the add");
        // before the add, and after the remove: no move. The remove counts by its time
        let r = read(
            &c,
            &[
                later(add.clone(), 100),
                later(by(60, "maint-a", 501, "/crew registry-next #7"), 10),
                back.clone(),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "before the add");
        let r = read(
            &c,
            &[
                add.clone(),
                later(root(2, "/crew maintainer remove maint-a id=501"), 10),
                later(by(61, "maint-a", 501, "/crew registry-next #7"), 20),
                back.clone(),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "after the remove");
        // another account with the login of the maintainer
        let r = read(
            &c,
            &[
                add.clone(),
                later(by(60, "maint-a", 777, "/crew registry-next #7"), 10),
                back.clone(),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "the user id is the person");
        // an edited command does not count, whoever edited it
        let edited = |editors: &[(&str, u64)]| {
            let mut x = root(60, "/crew registry-next #7");
            x.updated_epoch += 60;
            x.updated = "2026-10-15T14:09:00Z".into();
            x.set_editors(editors);
            x
        };
        let r = read(
            &c,
            &[edited(&[("owner-login", 1), ("dev-a", 9)]), back.clone()],
        );
        assert_eq!(r.chain.issues(), [2], "edited by an agent account");
        let r = read(&c, &[edited(&[("owner-login", 1)]), back.clone()]);
        assert_eq!(r.chain.issues(), [2], "edited by its author");
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 60) ignored: the comment was edited, and an edited next-command never counts; post the command again as a new comment"
            ]
        );
        // control: the same command, never edited
        let r = read(&c, &[root(60, "/crew registry-next #7"), back]);
        assert_eq!(r.chain.issues(), [2, 7]);
    }

    /// A comment id says when a comment was created. A maintainer that edits an earlier own
    /// comment into a next-command must not freeze the issue at that earlier comment: the
    /// reject and the role change of the root owner after it would stop counting.
    #[test]
    fn an_earlier_comment_that_is_edited_into_a_next_command_does_not_set_the_log_back() {
        let mut c = crate::registry::tests::crew_cfg(None);
        c.owner_id = Some(1);
        let k = generate_key().unwrap();
        let by = |id: u64, who: &str, uid: u64, text: &str| {
            let mut x = owner(id, text);
            x.author = who.into();
            x.author_id = Some(uid);
            x
        };
        let root = |id: u64, text: &str| by(id, "owner-login", 1, text);
        let mut join = join_comment(2, "claude@a", &k, "PVTI_a");
        join.author = "dev-a".into();
        // the back pointer is older than the comment 4, so only the edit rule holds the command
        let mut back = from(7, 0, 2);
        back.author_id = Some(1);
        let log = |note: Comment| {
            vec![
                root(1, "/crew maintainer add maint-a id=501"),
                join.clone(),
                root(3, &approve(&k, "claude@a", "PVTI_a")),
                note,
                root(5, "/crew reject claude@a"),
                back.clone(),
            ]
        };
        // control: the comment 4 of the maintainer is a plain note; the reject counts
        let r = read(&c, &log(by(4, "maint-a", 501, "a note")));
        assert_eq!(r.chain.issues(), [2]);
        assert!(resolve(&c, &r.comments).agents["claude@a"].rejected);
        // the maintainer edits the comment 4 into a next-command after the reject
        let mut edited = by(4, "maint-a", 501, "/crew registry-next #7");
        edited.updated_epoch += 600;
        edited.updated = "2026-10-15T14:10:00Z".into();
        edited.set_editors(&[("maint-a", 501)]);
        let r = read(&c, &log(edited));
        assert_eq!(
            r.chain.issues(),
            [2],
            "the issue is not frozen at the comment 4"
        );
        assert!(
            resolve(&c, &r.comments).agents["claude@a"].rejected,
            "the reject of the root owner still counts"
        );
        assert_eq!(r.notes.len(), 1, "{:?}", r.notes);
    }

    #[test]
    fn a_higher_lower_bound_of_a_remembered_issue_is_a_cut() {
        let seen = [(2, Some(0)), (7, Some(9)), (8, None)];
        // equal, lower (the `since=` of the root owner), not remembered, a longer chain
        assert_eq!(bound_raised(&seen, &[(2, 0), (7, 9), (8, 70)]), None);
        assert_eq!(
            bound_raised(&seen, &[(2, 0), (7, 4), (8, 70), (9, 90)]),
            None
        );
        assert_eq!(bound_raised(&[], &[(2, 0), (7, 40)]), None);
        // the memory of another first issue is not the memory of this board
        assert_eq!(
            bound_raised(&[(3, Some(0)), (7, Some(9))], &[(2, 0), (7, 40)]),
            None
        );
        // higher: the part of the issue between the two bounds is not read any more
        let r = bound_raised(&seen, &[(2, 0), (7, 40), (8, 70)]).unwrap();
        assert_eq!((r.prev, r.issue, r.seen, r.now), (2, 7, 9, 40));
        assert_eq!(
            raised_text(
                "example-org/app",
                r,
                Some(std::path::Path::new("/cfg/state/t.agent.json"))
            ),
            "the registry chain is cut: this host read the registry issue example-org/app#7 from the comment 9 on, but its `/crew registry-from #2` now lets it count only from the comment 40 on (the back pointer was deleted or edited and posted again without `since=`). Nothing is read from this log: the part that is left out may hold a reject, and an agent that the log of this host rejected must not be trusted again. Two ways out. The repair, two comments in this order: first the root owner posts `/crew registry-from #2 since=9` in example-org/app#7, then the owner or a maintainer posts `/crew registry-next #7` again as a new comment in example-org/app#2. If the owner confirms that #7 counts only from the comment 40 on: the operator of this host removes the key `registry_chain_seen` from the state file /cfg/state/t.agent.json and runs the command again"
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
            "the registry issue example-org/app#2 has 4 of 6 comments; the owner or a maintainer moves the registry to a new issue: `crewboard registry-move`"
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
            "the registry issue example-org/app#2 has 5 comments; GitHub allows 6, and the last 1 are kept for the move. Nothing was posted. The owner or a maintainer moves the registry to a new issue: `crewboard registry-move`"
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

    #[test]
    fn a_chain_that_no_longer_reaches_a_remembered_issue_is_a_cut() {
        // no cut: no memory, the same chain, a longer chain (a move)
        assert_eq!(chain_cut(&[], &[2]), None);
        assert_eq!(chain_cut(&[2, 7], &[2, 7]), None);
        assert_eq!(chain_cut(&[2, 7], &[2, 7, 9]), None);
        // the memory of another first issue is not the memory of this board
        assert_eq!(chain_cut(&[3, 7], &[2]), None);
        // a cut: the chain is shorter, or it goes another way
        let short = chain_cut(&[2, 7, 9], &[2]).unwrap();
        assert_eq!((short.at, short.lost, short.now), (2, 7, None));
        let later = chain_cut(&[2, 7, 9], &[2, 7]).unwrap();
        assert_eq!((later.at, later.lost, later.now), (7, 9, None));
        let other = chain_cut(&[2, 7], &[2, 8, 9]).unwrap();
        assert_eq!((other.at, other.lost, other.now), (2, 7, Some(8)));
        assert_eq!(
            cut_text("example-org/app", short, None, None),
            "the registry chain is cut: this host read the registry in example-org/app#2 and then in #7, but the `/crew registry-next #7` of #2 does not count any more (deleted or edited; the log now ends in #2). Nothing is read from the other log: an agent that the log of this host rejected must not be trusted again. The repair: the owner or a maintainer posts `/crew registry-next #7` again as a new comment in example-org/app#2. If the `/crew registry-from #2` of #7 is gone too (deleted or edited), two comments, in this order: first the root owner posts `/crew registry-from #2 since=<id of the first comment of #7 that must count>` in example-org/app#7, then `/crew registry-next #7` as a new comment in example-org/app#2"
        );
        // the chain goes another way: both ways out, with the state file of the host
        let text = cut_text(
            "example-org/app",
            other,
            Some(9),
            Some(std::path::Path::new("/cfg/state/t.agent.json")),
        );
        assert!(
            text.contains("the log now goes on in #8")
                && text.contains("`/crew registry-from #2 since=9` in example-org/app#7")
                && text.contains("If #7 is the right registry: the owner or a maintainer posts `/crew registry-next #7` again")
                && text.contains("If the owner confirms that the log goes on in #8: the operator of this host removes the key `registry_chain_seen` from the state file /cfg/state/t.agent.json and runs the command again"),
            "{text}"
        );
        assert!(
            cut_text("example-org/app", other, None, None)
                .contains("from the state file of this agent")
        );
    }
}
