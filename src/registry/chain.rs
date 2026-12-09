//! The chain of registry issues from the comments (spec/board#registry-chain).
//!
//! The first registry issue is `registry_issue` of the board config. The first valid owner
//! command `/crew registry-next #<n>` of an issue freezes it at that comment and names the next
//! issue. [`read_chain`] follows the commands and returns the registry log: the comments of
//! every issue that count, issue by issue. The readers of the log sort it by comment id, as
//! they did for one issue: GitHub comment ids rise with time across all issues. Pure: the
//! caller reads the comments.

use super::{CREW_PREFIX, maintainer_list, standing_of};
use crate::comments::Comment;
use crate::config::{BoardConfig, Chain, Group, Link, RegistryLimits};
use crate::owner_cmd::{self, OwnerCommand};

/// What the comments of one registry issue say about the next one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextScan {
    /// `(comment id, issue)` of the valid next-command: the issue is frozen at the comment.
    pub next: Option<(u64, u64)>,
    /// The next-commands that do not count, and why.
    pub notes: Vec<String>,
}

/// The valid next-command among `here`, the comments of the registry issue `issue`. `before` is
/// the log of the earlier issues, `chain` their numbers.
///
/// A next-command counts like every other owner command: a headerless comment of the root owner
/// or of a maintainer inside its stretch. The group is the one of `before` and of every comment
/// of `here`: a remove of a maintainer counts by its time, also when its comment is after the
/// move. One rule is stricter than for the other owner commands: a next-command that was
/// edited, also by its author, does not count. A comment id says when a comment was created,
/// not when it got its text. An earlier comment that is edited into a next-command would freeze
/// the issue at that earlier comment: every later comment of the issue (a reject, a remove of a
/// maintainer, a role change of the root owner) would stop counting. The first valid command
/// wins. A command that names this issue or an earlier issue of the chain (a cycle) is ignored.
pub fn scan_next(
    cfg: &BoardConfig,
    before: &[Comment],
    here: &[Comment],
    issue: u64,
    chain: &[u64],
) -> NextScan {
    let mut sorted: Vec<&Comment> = before.iter().chain(here).collect();
    sorted.sort_by_key(|c| c.id);
    let list = maintainer_list(cfg, &sorted, &mut Vec::new());
    let group = Group::new(&cfg.owner_login, std::sync::Arc::new(list)).with_root_id(cfg.owner_id);
    let mut mine: Vec<&Comment> = here.iter().collect();
    mine.sort_by_key(|c| c.id);
    let mut out = NextScan::default();
    for c in mine {
        if c.body.starts_with(CREW_PREFIX)
            || !standing_of(&group, c).grants()
            || c.untrusted_owner_edit().is_some()
        {
            continue;
        }
        let Ok(Some(OwnerCommand::RegistryNext { issue: to })) = owner_cmd::parse(&c.body) else {
            continue;
        };
        let ignored =
            |why: String| format!("registry-next #{to} (comment {}) ignored: {why}", c.id);
        if c.edited() {
            out.notes.push(ignored(
                "the comment was edited, and an edited next-command never counts; post the command again as a new comment".into(),
            ));
        } else if let Some((first, moved_to)) = out.next {
            out.notes.push(ignored(format!(
                "comment {first} moved the registry of #{issue} to #{moved_to} already"
            )));
        } else if to == issue {
            out.notes
                .push(ignored(format!("#{to} is this registry issue")));
        } else if chain.contains(&to) {
            out.notes.push(ignored(format!(
                "#{to} is an earlier registry issue of the chain"
            )));
        } else {
            out.next = Some((c.id, to));
        }
    }
    out
}

/// The registry log of a chain read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRead {
    /// The comments that count, issue by issue in the order of the chain: each issue ascending
    /// by id. A comment that somebody put into a later issue before the move has a smaller id
    /// than the move; the readers sort by id, so it counts at the place of its id.
    pub comments: Vec<Comment>,
    pub chain: Chain,
    /// What was ignored: next-commands that do not count, and how many comments of an issue
    /// are outside the part that is read.
    pub notes: Vec<String>,
}

/// Follow the chain from `registry_issue`. `fetch(issue, log)` returns every comment of the
/// registry issue `issue`; `log` is the registry log of the earlier issues.
pub fn read_chain<E>(
    cfg: &BoardConfig,
    limits: RegistryLimits,
    mut fetch: impl FnMut(u64, &[Comment]) -> Result<Vec<Comment>, E>,
) -> Result<ChainRead, E> {
    let mut out = ChainRead {
        comments: Vec::new(),
        chain: Chain {
            links: Vec::new(),
            limits,
        },
        notes: Vec::new(),
    };
    let mut issue = cfg.registry_issue;
    loop {
        let mut here = fetch(issue, &out.comments)?;
        here.retain(|c| c.issue == issue && cfg.is_main_repo(&c.repo));
        here.sort_by_key(|c| c.id);
        let total = here.len();
        let scan = scan_next(cfg, &out.comments, &here, issue, &out.chain.issues());
        out.notes.extend(scan.notes);
        let frozen_at = scan.next.map(|(at, _)| at);
        if let Some((at, to)) = scan.next {
            here.retain(|c| c.id <= at);
            if here.len() < total {
                out.notes.push(format!(
                    "registry #{issue}: {} comment(s) after the move to #{to} (comment {at}) are not read",
                    total - here.len()
                ));
            }
        }
        out.chain.links.push(Link {
            issue,
            comments: total,
            frozen_at,
        });
        out.comments.extend(here);
        match scan.next {
            Some((_, to)) => issue = to,
            None => return Ok(out),
        }
    }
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

/// The text of the refusal `registry-chain-cut` for the main repo `repo`.
pub fn cut_text(repo: &str, cut: Cut) -> String {
    let now = match cut.now {
        Some(n) => format!("the log now goes on in #{n}"),
        None => format!("the log now ends in #{}", cut.at),
    };
    format!(
        "the registry chain is cut: this host read the registry in {repo}#{at} and then in #{lost}, but the `/crew registry-next #{lost}` of #{at} does not count any more (deleted, edited or replaced; {now}). Nothing is read from the shorter log: an agent that the later log rejected must not be trusted again. The owner or a maintainer posts `/crew registry-next #{lost}` again as a new comment in {repo}#{at}",
        at = cut.at,
        lost = cut.lost
    )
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

    /// Read the chain from `all` (the comments of every issue) and keep it in `cfg`.
    fn read(cfg: &BoardConfig, all: &[Comment]) -> ChainRead {
        let r = read_chain::<()>(cfg, L, |issue, _| {
            Ok(all.iter().filter(|c| c.issue == issue).cloned().collect())
        })
        .unwrap();
        cfg.registry_chain.set(r.chain.clone());
        r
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
            // the next issue: the log goes on
            join_in(7, 20, "hermes@b", &kb, "PVTI_b"),
            at(owner(21, &approve(&kb, "hermes@b", "PVTI_b")), 7),
        ];
        let r = read(&c, &all);
        assert_eq!(r.chain.issues(), [2, 7]);
        assert_eq!(r.chain.links[0].frozen_at, Some(10));
        assert_eq!(r.chain.links[0].comments, 6);
        assert_eq!(
            (r.chain.links[1].comments, r.chain.links[1].frozen_at),
            (2, None)
        );
        let ids: Vec<u64> = r.comments.iter().map(|c| c.id).collect();
        assert_eq!(ids, [1, 2, 10, 20, 21]);
        assert_eq!(
            r.notes,
            [
                "registry-next #9 (comment 12) ignored: comment 10 moved the registry of #2 to #7 already",
                "registry #2: 3 comment(s) after the move to #7 (comment 10) are not read",
            ]
        );
        // the writers go to the last issue, the readers know both
        assert_eq!(c.registry_post().unwrap(), 7);
        assert_eq!(c.registry_shown(), 7);
        assert!(c.is_registry("example-org/app", 2) && c.is_registry("EXAMPLE-ORG/app", 7));
        assert!(!c.is_registry("example-org/app-2", 7));
        assert!(c.registry_unread("example-org/app", 2, 11));
        assert!(!c.registry_unread("example-org/app", 7, 9));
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
        // a comment that the owner put into the next issue before the move counts at the place
        // of its id, not at the end of the log: here a role change between the approval and the
        // move
        let mut early = all.clone();
        early.retain(|x| x.id != 30);
        early.push(at(owner(5, "/crew role claude@a coordinator"), 7));
        let r = read(&c, &early);
        let ids: Vec<u64> = r.comments.iter().map(|x| x.id).collect();
        assert_eq!(ids, [1, 2, 10, 5, 40], "issue by issue");
        let reg = resolve(&c, &r.comments);
        assert_eq!(
            reg.agents["claude@a"]
                .spans
                .iter()
                .map(|s| (s.from, s.to))
                .collect::<Vec<_>>(),
            [(2, Some(5)), (5, Some(40))],
            "replayed in the order of the ids"
        );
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
                at(owner(5, "/crew registry-next #2"), 7),
                at(owner(6, "/crew registry-next #8"), 7),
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
        let add = root(1, "/crew maintainer add maint-a id=501");
        let t = add.created_epoch;
        let later = |mut x: Comment, secs: i64| {
            x.created_epoch = t + secs;
            x.updated_epoch = t + secs;
            x
        };
        // a maintainer inside its stretch moves the registry
        let r = read(
            &c,
            &[
                add.clone(),
                later(by(2, "maint-a", 501, "/crew registry-next #7"), 10),
            ],
        );
        assert_eq!(r.chain.issues(), [2, 7]);
        // before the add, and after the remove: no move. The remove counts by its time
        let r = read(
            &c,
            &[
                later(add.clone(), 100),
                later(by(2, "maint-a", 501, "/crew registry-next #7"), 10),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "before the add");
        let r = read(
            &c,
            &[
                add.clone(),
                later(root(2, "/crew maintainer remove maint-a id=501"), 10),
                later(by(3, "maint-a", 501, "/crew registry-next #7"), 20),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "after the remove");
        // another account with the login of the maintainer
        let r = read(
            &c,
            &[
                add.clone(),
                later(by(2, "maint-a", 777, "/crew registry-next #7"), 10),
            ],
        );
        assert_eq!(r.chain.issues(), [2], "the user id is the person");
        // an edited command does not count, whoever edited it
        let edited = |editors: &[(&str, u64)]| {
            let mut x = root(2, "/crew registry-next #7");
            x.updated_epoch += 60;
            x.updated = "2026-10-15T14:09:00Z".into();
            x.set_editors(editors);
            x
        };
        let r = read(&c, &[edited(&[("owner-login", 1), ("dev-a", 9)])]);
        assert_eq!(r.chain.issues(), [2], "edited by an agent account");
        let r = read(&c, &[edited(&[("owner-login", 1)])]);
        assert_eq!(r.chain.issues(), [2], "edited by its author");
        assert_eq!(
            r.notes,
            [
                "registry-next #7 (comment 2) ignored: the comment was edited, and an edited next-command never counts; post the command again as a new comment"
            ]
        );
        // control: the same command, never edited
        let r = read(&c, &[root(2, "/crew registry-next #7")]);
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
        let log = |note: Comment| {
            vec![
                root(1, "/crew maintainer add maint-a id=501"),
                join.clone(),
                root(3, &approve(&k, "claude@a", "PVTI_a")),
                note,
                root(5, "/crew reject claude@a"),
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
        read(&c, &[owner(1, "/crew registry-next #7")]);
        assert_eq!(c.registry_post().unwrap(), 7);
        // a clone of the config shares the chain
        assert_eq!(c.clone().registry_post().unwrap(), 7);
    }

    /// `n` comments in the issue 2, read with the limits `warn 3, reserve 5, full 6`.
    fn with_count(n: u64) -> BoardConfig {
        let c = cfg();
        let all: Vec<Comment> = (1..=n).map(|i| owner(i, "x")).collect();
        let limits = RegistryLimits::parse("3,5,6").unwrap();
        let r = read_chain::<()>(&c, limits, |_, _| Ok(all.clone())).unwrap();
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
            cut_text("example-org/app", short),
            "the registry chain is cut: this host read the registry in example-org/app#2 and then in #7, but the `/crew registry-next #7` of #2 does not count any more (deleted, edited or replaced; the log now ends in #2). Nothing is read from the shorter log: an agent that the later log rejected must not be trusted again. The owner or a maintainer posts `/crew registry-next #7` again as a new comment in example-org/app#2"
        );
        assert!(cut_text("example-org/app", other).contains("the log now goes on in #8"));
    }

    #[test]
    fn a_read_that_fails_is_an_error_and_keeps_no_chain() {
        let c = cfg();
        let r = read_chain(&c, L, |issue, _| {
            if issue == 7 {
                Err("no such issue")
            } else {
                Ok(vec![owner(1, "/crew registry-next #7")])
            }
        });
        assert_eq!(r.unwrap_err(), "no such issue");
        assert!(c.registry_post().is_err(), "no chain was kept");
    }
}
