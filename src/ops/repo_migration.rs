//! `doctor --repo-move` (spec/messages#repository-moves): a read-only dry run for the
//! owner, before and after a repo transfer or rename.
//!
//! For the registry issue, the open tickets and a sample of the newest closed tickets it counts
//! the signed messages that verify under the current repo name and under each former name of
//! AUTHORITY.md, how many the crew accepts, and lists the messages that verify under no name and
//! the messages that verify but that the crew does not accept. It posts and changes nothing.
//!
//! The crew accepts a message that verifies under the current name or under a former name whose
//! cutoff is after its `ts` (`former_repos`), and that passes the other rules of a signed comment
//! ([`crate::registry::signed`]): a join request with the key that it carries; any other message
//! from an agent with a span of the registry log that covers the comment, by the account that the
//! approval bound, with the key of its approved join; inside the replay window; and no copy of an
//! earlier message of the issue.

use super::resolve_board_config;
use crate::backend::record::{IssueState, IssueSummary, Record};
use crate::base::BackendError;
use crate::comments::Comment;
use crate::config::BoardConfig;
use crate::ctx::{Global, fetch_authority_text, new_client};
use crate::error::CbResult;
use crate::feed;
use crate::github::Client;
use crate::protocol::former::{FormerRepo, under_name, verify_with_former};
use crate::protocol::header::Message;
use crate::protocol::replay::Seen;
use crate::protocol::signature::verify_any_spelling;
use crate::registry::signed::Senders;
use crate::registry::{CREW_PREFIX, parse_join};
use crate::ticket::WORK_LABEL;
use ssh_key::PublicKey;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;

/// How many of the newest closed tickets are sampled per repo.
pub const CLOSED_SAMPLE: usize = 20;

/// One signed message that verifies under no name, or that the crew does not accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub issue: String,
    pub comment_id: u64,
    pub why: String,
}

/// The counts of one issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueCount {
    pub key: String,
    /// Comments with a crew header from a crew author.
    pub messages: usize,
    /// Valid under the current name, then under each former name in list order. A former name
    /// counts here without its cutoff: the column shows what the old name would verify.
    pub under: Vec<usize>,
    /// What the crew accepts (the rules of the module).
    pub accepted: usize,
    /// Messages that verify under no name.
    pub orphans: Vec<Orphan>,
    /// Messages that verify under a name, but that the crew does not accept.
    pub refused: Vec<Orphan>,
}

/// The join messages of the registry issue by agent name: the public key and the GitHub login
/// that wrote the join (any account may post a join). For one name and one account the first
/// join wins, as in the registry.
pub fn join_keys(registry: &[Comment]) -> HashMap<String, Vec<(PublicKey, String)>> {
    let mut sorted: Vec<&Comment> = registry.iter().collect();
    sorted.sort_by_key(|c| c.id);
    let mut keys: HashMap<String, Vec<(PublicKey, String)>> = HashMap::new();
    for c in sorted {
        if !c.body.starts_with(CREW_PREFIX) {
            continue;
        }
        let Ok(msg) = Message::parse(&c.body) else {
            continue;
        };
        if let Some(k) = parse_join(&msg, c.id, &c.author).and_then(|j| j.key()) {
            let joins = keys.entry(msg.header.from.to_string()).or_default();
            if !joins.iter().any(|(_, l)| c.by(l)) {
                joins.push((k, c.author.clone()));
            }
        }
    }
    keys
}

/// The key of the join of `from` that the author of `c` wrote. The owner's comment uses the first
/// join of the name (the one-person trial). `None`: no join of that name from this account.
fn key_for<'a>(
    keys: &'a HashMap<String, Vec<(PublicKey, String)>>,
    from: &str,
    c: &Comment,
    owner: &str,
) -> Option<&'a PublicKey> {
    let joins = keys.get(from)?;
    joins
        .iter()
        .find(|(_, l)| c.by(l))
        .or_else(|| joins.first().filter(|_| c.by(owner)))
        .map(|(k, _)| k)
}

/// Count the messages of one issue. `current` is the current `owner/repo` of the issue;
/// `former` applies to it only if it is the main repo (`former_apply`). A message counts when its
/// author is the owner or an account that wrote a join. `senders` is the registry log: who was an
/// approved agent at which comment.
pub fn count_issue<S: Senders>(
    current: &str,
    number: u64,
    comments: &[Comment],
    cfg: &BoardConfig,
    senders: &S,
    keys: &HashMap<String, Vec<(PublicKey, String)>>,
    former: &[FormerRepo],
) -> IssueCount {
    let owner = cfg.owner_login.as_str();
    let mut seen = Seen::default();
    let key = format!("{current}#{number}");
    let mut out = IssueCount {
        key: key.clone(),
        messages: 0,
        under: vec![0; 1 + former.len()],
        accepted: 0,
        orphans: Vec::new(),
        refused: Vec::new(),
    };
    let Ok(cur) = under_name(current, number) else {
        return out;
    };
    let mut sorted: Vec<&Comment> = comments.iter().collect();
    sorted.sort_by_key(|c| c.id);
    let crew_author = |c: &Comment| c.by(owner) || keys.values().flatten().any(|(_, l)| c.by(l));
    for c in sorted {
        if !c.body.starts_with(CREW_PREFIX) || !crew_author(c) {
            continue;
        }
        out.messages += 1;
        let orphan = |why: &str| Orphan {
            issue: key.clone(),
            comment_id: c.id,
            why: why.to_string(),
        };
        let Ok(msg) = Message::parse(&c.body) else {
            out.orphans.push(orphan("malformed header"));
            continue;
        };
        // a join request is signed with the key that it carries; any other message with the key
        // of the approved join of its sender, when its author is the bound account; else with the
        // key of a join of its author
        let from = msg.header.from.as_str();
        let key: Option<Cow<'_, PublicKey>> = if crate::registry::join_shaped(c, &msg, cfg) {
            let Some(k) = parse_join(&msg, c.id, &c.author).and_then(|j| j.key()) else {
                out.orphans
                    .push(orphan("a join request whose key line is no key"));
                continue;
            };
            Some(Cow::Owned(k))
        } else {
            // the approved key first; a join key of the author that verifies when it does not
            // (the crew refuses that message: `refusal` says why)
            let bound = senders
                .at(from, c.id)
                .filter(|b| c.by(b.login))
                .and_then(|b| b.key);
            let joined = key_for(keys, from, c, owner).map(Cow::Borrowed);
            let verifies = |k: &PublicKey| {
                verify_any_spelling(&msg, &cur, c.reported_repo(), k).is_ok()
                    || former.iter().any(|f| {
                        under_name(&f.name, number)
                            .is_ok_and(|r| verify_any_spelling(&msg, &r, None, k).is_ok())
                    })
            };
            match (bound, joined) {
                (Some(b), Some(j)) if !verifies(&b) && verifies(&j) => Some(j),
                (b, j) => b.or(j),
            }
        };
        let Some(pk) = key.as_deref() else {
            out.orphans.push(orphan(&format!(
                "no join key for {} from the account {}",
                msg.header.from.as_str(),
                c.author
            )));
            continue;
        };
        if c.edited() {
            out.orphans.push(orphan("edited after posting"));
            continue;
        }
        if verify_any_spelling(&msg, &cur, c.reported_repo(), pk).is_ok() {
            out.under[0] += 1;
        }
        for (i, f) in former.iter().enumerate() {
            if under_name(&f.name, number)
                .is_ok_and(|r| verify_any_spelling(&msg, &r, None, pk).is_ok())
            {
                out.under[i + 1] += 1;
            }
        }
        if verify_with_former(&msg, &cur, c.reported_repo(), former, pk).is_ok() {
            match refusal(c, &msg, &cur, cfg, senders, former, &mut seen) {
                None => out.accepted += 1,
                Some(why) => out.refused.push(orphan(&why)),
            }
        } else {
            let after = former.iter().any(|f| {
                !f.covers(&msg.header.ts)
                    && under_name(&f.name, number)
                        .is_ok_and(|r| verify_any_spelling(&msg, &r, None, pk).is_ok())
            });
            out.orphans.push(orphan(if after {
                "signed under a former name, but at or after its cutoff"
            } else {
                "signature fails under every name"
            }));
        }
    }
    out
}

/// Why the crew does not accept the message `msg` of the comment `c`, which verifies under a
/// name with the key of a join of its author; `None` when it accepts it. `cur` is the issue
/// under the current name. `seen` is the copy set of the issue, fed in the order of the ids.
fn refusal<S: Senders>(
    c: &Comment,
    msg: &Message,
    cur: &crate::protocol::canonical::IssueRef,
    cfg: &BoardConfig,
    senders: &S,
    former: &[FormerRepo],
    seen: &mut Seen,
) -> Option<String> {
    let from = msg.header.from.as_str();
    if !crate::registry::join_shaped(c, msg, cfg) {
        let Some(bound) = senders.at(from, c.id) else {
            return Some(format!("{from} is no approved agent at this comment"));
        };
        if !c.by(bound.login) {
            return Some(format!(
                "posted by {}, not by {}, the account of {from}",
                c.author, bound.login
            ));
        }
        let Some(key) = bound.key else {
            return Some(format!("the approved join of {from} has no readable key"));
        };
        if verify_with_former(msg, cur, c.reported_repo(), former, &key).is_err() {
            return Some(format!(
                "not signed with the key of the approved join of {from}"
            ));
        }
    }
    if let Err(r) = c.check_ts(msg) {
        return Some(r.to_string());
    }
    if let Err(r) = seen.first_use(from, &msg.header.sig, c.id) {
        return Some(r.to_string());
    }
    None
}

/// The table and the list of orphans. `sections` are `(title, counts)`.
pub fn render(
    current: &str,
    former: &[FormerRepo],
    sections: &[(String, Vec<IssueCount>)],
) -> String {
    let mut head = vec![
        "issue".to_string(),
        "messages".into(),
        format!("current {current}"),
    ];
    for f in former {
        head.push(format!("former {} (until {})", f.name, f.until));
    }
    head.push("accepted".into());
    head.push("none".into());
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut orphans: Vec<&Orphan> = Vec::new();
    let mut totals = vec![0usize; head.len() - 1];
    let mut section_rows: Vec<(usize, &str)> = Vec::new();
    let mut refused: Vec<&Orphan> = Vec::new();
    for (title, counts) in sections {
        section_rows.push((rows.len(), title));
        for c in counts {
            let mut r = vec![c.key.clone(), c.messages.to_string()];
            r.extend(c.under.iter().map(ToString::to_string));
            r.push(c.accepted.to_string());
            r.push(c.orphans.len().to_string());
            for (t, v) in totals.iter_mut().zip(r.iter().skip(1)) {
                *t += v.parse::<usize>().unwrap_or(0);
            }
            rows.push(r);
            orphans.extend(c.orphans.iter());
            refused.extend(c.refused.iter());
        }
    }
    let mut total = vec!["total".to_string()];
    total.extend(totals.iter().map(ToString::to_string));
    let widths: Vec<usize> = (0..head.len())
        .map(|i| {
            std::iter::once(&head)
                .chain(rows.iter())
                .chain(std::iter::once(&total))
                .map(|r| r[i].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |r: &[String]| {
        let cells: Vec<String> = r
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == 0 {
                    format!("{c:<w$}", w = widths[i])
                } else {
                    format!("{c:>w$}", w = widths[i])
                }
            })
            .collect();
        format!("{}\n", cells.join("  ").trim_end())
    };
    let mut out = format!("repo migration dry run (read only); current name {current}\n");
    if former.is_empty() {
        out.push_str("former_repos: none in AUTHORITY.md\n");
    }
    out.push('\n');
    out.push_str(&line(&head));
    for (i, r) in rows.iter().enumerate() {
        for (at, title) in &section_rows {
            if *at == i {
                writeln!(out, "-- {title}").ok(); // writing to a String cannot fail
            }
        }
        out.push_str(&line(r));
    }
    out.push_str(&line(&total));
    writeln!(
        out,
        "\nmessages that verify under no name: {}",
        orphans.len()
    )
    .ok(); // writing to a String cannot fail
    for o in orphans {
        writeln!(out, "  {} comment {}: {}", o.issue, o.comment_id, o.why).ok(); // writing to a String cannot fail
    }
    writeln!(
        out,
        "\nmessages that verify but that the crew does not accept: {}",
        refused.len()
    )
    .ok(); // writing to a String cannot fail
    for o in refused {
        writeln!(out, "  {} comment {}: {}", o.issue, o.comment_id, o.why).ok(); // writing to a String cannot fail
    }
    out
}

/// The numbers of the ticket issues of one repo: all open ones, and the newest closed ones.
fn ticket_issues(client: &Client, repo: &str) -> Result<(Vec<u64>, Vec<u64>), BackendError> {
    let numbers = |list: Vec<IssueSummary>| list.into_iter().map(|i| i.number).collect();
    let open = client.issues_labelled(repo, WORK_LABEL, IssueState::Open)?;
    // The closed list is a sample: one page, newest change first.
    let closed = client.newest_closed_issues(repo, WORK_LABEL, CLOSED_SAMPLE)?;
    Ok((numbers(open), numbers(closed)))
}

/// Read the board config, AUTHORITY.md and the issues, and print the table.
pub fn run(g: &Global) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let client = new_client()?;
    dry_run(&client, &cfg)
}

pub fn dry_run(client: &Client, cfg: &BoardConfig) -> CbResult<String> {
    let main = cfg.main_repo().to_string();
    let mut former = match fetch_authority_text(client, &main, &cfg.authority)? {
        Some(t) => crate::authority::parse(&t)?
            .map(|a| a.former_repos)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    // the crew ignores a list that names a repo of the board (`ctx`), so the dry run does too
    let mut ignored = None;
    if let Err(r) = crate::authority::check_former_against_repos(&former, &cfg.repos) {
        ignored = Some(crate::error::CbError::from(r).to_string());
        former.clear();
    }
    // every registry issue of the chain, each up to its freeze (spec/board#registry-chain)
    let registry =
        crate::ctx::read_registry(client, cfg, &mut crate::state::PollState::default(), None)?
            .comments;
    let chain: Vec<u64> = cfg
        .registry_chain
        .get()
        .map_or_else(|| vec![cfg.registry_issue], |c| c.issues());
    let keys = join_keys(&registry);
    // the crew checks the registry log with the former names of AUTHORITY.md, as `ctx` does
    let mut with_former = cfg.clone();
    with_former.former_repos = former.clone();
    let reg = crate::registry::resolve(&with_former, &registry);
    let count = |repo: &str, n: u64, comments: &[Comment]| {
        // former names belong to the main repo only
        let f: &[FormerRepo] = if cfg.is_main_repo(repo) { &former } else { &[] };
        let mut c = count_issue(repo, n, comments, cfg, &reg, &keys, f);
        c.under.resize(1 + former.len(), 0);
        c
    };
    let mut open_counts = Vec::new();
    let mut closed_counts = Vec::new();
    for repo in &cfg.repos {
        let (open, closed) = ticket_issues(client, repo)?;
        for (list, into) in [(open, &mut open_counts), (closed, &mut closed_counts)] {
            for n in list {
                let (comments, _) =
                    feed::issue_comments(client, repo, n, None, &cfg.maintainers().named_set())?;
                into.push(count(repo, n, &comments));
            }
        }
    }
    let sections = vec![
        (
            "registry issue".to_string(),
            chain
                .iter()
                .map(|n| {
                    let of: Vec<Comment> =
                        registry.iter().filter(|c| c.issue == *n).cloned().collect();
                    count(&main, *n, &of)
                })
                .collect(),
        ),
        ("open tickets".to_string(), open_counts),
        (
            format!("closed tickets (newest {CLOSED_SAMPLE} per repo)"),
            closed_counts,
        ),
    ];
    let mut text = render(&main, &former, &sections);
    if let Some(why) = ignored {
        let at = text.find('\n').map_or(0, |i| i + 1);
        text.insert_str(
            at,
            &format!("former_repos of AUTHORITY.md ignored, as the crew does: {why}\n"),
        );
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::canonical::IssueRef;
    use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
    use crate::protocol::signature::{Outgoing, generate_key, sign_message};

    /// claude@host-a, approved with the account `agent-a` and the key `.0`, at every comment.
    struct Approved(PublicKey);

    impl Senders for Approved {
        type Who<'a> = ();

        fn at<'a>(
            &'a self,
            name: &str,
            _comment_id: u64,
        ) -> Option<crate::registry::signed::Bound<'a, ()>> {
            (name == "claude@host-a").then_some(crate::registry::signed::Bound {
                login: "agent-a",
                key: Some(std::borrow::Cow::Borrowed(&self.0)),
                who: (),
            })
        }
    }

    /// A message of claude@host-a on issue 2 of `acme/widgets`, by `author`, created at the base
    /// time of the helpers and signed `ts_offset` seconds after it.
    fn message(key: &ssh_key::PrivateKey, id: u64, author: &str, ts_offset: i64) -> Comment {
        let mut c = crate::comments::tests::comment(id, author, "");
        c.repo = "acme/widgets".into();
        c.url = format!("https://github.com/acme/widgets/issues/2#issuecomment-{id}");
        let msg = sign_message(
            key,
            &IssueRef::new("acme", "widgets", 2),
            Outgoing {
                from: AgentName::parse("claude@host-a").unwrap(),
                to: To::Owner,
                kind: Kind::Info,
                re: Re::None,
                ts: Timestamp::parse(&crate::clock::format_ts(c.created_epoch + ts_offset))
                    .unwrap(),
            },
            &format!("message {id}"),
        )
        .unwrap();
        c.body = msg.to_comment();
        c
    }

    #[test]
    fn count_issue_accepts_only_what_the_crew_accepts() {
        let key = generate_key().unwrap();
        let other = generate_key().unwrap();
        let cfg = crate::registry::tests::cfg();
        let approved = Approved(key.public_key().clone());
        // the join keys by author: agent-a with the approved key, agent-b with another one
        let keys = HashMap::from([(
            "claude@host-a".to_string(),
            vec![
                (key.public_key().clone(), "agent-a".to_string()),
                (other.public_key().clone(), "agent-b".to_string()),
            ],
        )]);
        let good = message(&key, 1, "agent-a", 0);
        let mut copy = good.clone();
        copy.id = 2;
        copy.created_epoch += 60;
        copy.updated_epoch = copy.created_epoch;
        let comments = vec![
            good,
            copy,
            // signed an hour before its creation
            message(&key, 3, "agent-a", -3600),
            // the join of another account: it verifies, but the approval bound agent-a
            message(&other, 4, "agent-b", 0),
        ];
        let c = count_issue("acme/widgets", 2, &comments, &cfg, &approved, &keys, &[]);
        assert_eq!((c.messages, c.under[0], c.accepted), (4, 4, 1), "{c:?}");
        assert!(c.orphans.is_empty(), "{c:?}");
        let refused: Vec<(u64, &str)> = c
            .refused
            .iter()
            .map(|o| (o.comment_id, o.why.as_str()))
            .collect();
        assert_eq!(refused.len(), 3, "{refused:?}");
        assert!(
            refused[0].0 == 2
                && refused[0]
                    .1
                    .contains("same signature as the earlier comment 1")
        );
        assert!(refused[1].0 == 3 && refused[1].1.contains("60 min before"));
        assert!(refused[2].0 == 4 && refused[2].1.contains("not by agent-a"));
        // an agent that is not approved at the comment
        let none = count_issue("acme/widgets", 2, &comments[..1], &cfg, &NoOne, &keys, &[]);
        assert_eq!(none.accepted, 0);
        assert!(
            none.refused[0].why.contains("no approved agent"),
            "{none:?}"
        );
        // the text names the second list
        let text = render("acme/widgets", &[], &[("t".into(), vec![c])]);
        assert!(
            text.contains("messages that verify but that the crew does not accept: 3"),
            "{text}"
        );
    }

    #[test]
    fn a_message_signed_with_a_stale_key_of_the_bound_account_is_refused_not_an_orphan() {
        let (approved_key, stale) = (generate_key().unwrap(), generate_key().unwrap());
        let cfg = crate::registry::tests::cfg();
        let approved = Approved(approved_key.public_key().clone());
        // the first join of agent-a carried the stale key; the owner approved a later one
        let keys = HashMap::from([(
            "claude@host-a".to_string(),
            vec![(stale.public_key().clone(), "agent-a".to_string())],
        )]);
        let comments = [
            message(&stale, 1, "agent-a", 0),
            message(&approved_key, 2, "agent-a", 0),
        ];
        let c = count_issue("acme/widgets", 2, &comments, &cfg, &approved, &keys, &[]);
        assert_eq!((c.messages, c.under[0], c.accepted), (2, 2, 1), "{c:?}");
        assert!(c.orphans.is_empty(), "{c:?}");
        assert_eq!(c.refused.len(), 1, "{c:?}");
        assert_eq!(c.refused[0].comment_id, 1);
        assert!(
            c.refused[0]
                .why
                .contains("not signed with the key of the approved join")
        );
    }

    /// No approved agent at any comment.
    struct NoOne;

    impl Senders for NoOne {
        type Who<'a> = ();

        fn at<'a>(
            &'a self,
            _name: &str,
            _comment_id: u64,
        ) -> Option<crate::registry::signed::Bound<'a, ()>> {
            None
        }
    }

    #[test]
    fn count_issue_accepts_a_message_signed_in_another_case_of_the_repo() {
        let key = generate_key().unwrap();
        let approved = Approved(key.public_key().clone());
        let cfg = crate::registry::tests::cfg();
        let mut keys = HashMap::new();
        keys.insert(
            "claude@host-a".to_string(),
            vec![(key.public_key().clone(), "agent-a".to_string())],
        );
        let comment_for = |id: u64, owner: &str, name: &str, url_repo: &str| {
            let msg = sign_message(
                &key,
                &IssueRef::new(owner, name, 2),
                Outgoing {
                    from: AgentName::parse("claude@host-a").unwrap(),
                    to: To::Owner,
                    kind: Kind::Info,
                    re: Re::None,
                    ts: Timestamp::parse("2026-10-15T14:00:00Z").unwrap(),
                },
                "hi",
            )
            .unwrap();
            let mut c = crate::comments::tests::comment(id, "agent-a", &msg.to_comment());
            c.repo = "acme/widgets".into();
            c.url = format!("https://github.com/{url_repo}/issues/2#issuecomment-{id}");
            c
        };
        let comments = vec![
            // lower case: the reader's own spelling
            comment_for(1, "acme", "widgets", "Acme/Widgets"),
            // the GitHub spelling of the URL
            comment_for(2, "Acme", "Widgets", "Acme/Widgets"),
            // a third spelling: the stated limit
            comment_for(3, "ACME", "Widgets", "Acme/Widgets"),
            // another repo never counts
            comment_for(4, "acme", "gadgets", "Acme/Widgets"),
        ];
        let c = count_issue("acme/widgets", 2, &comments, &cfg, &approved, &keys, &[]);
        assert_eq!(c.messages, 4);
        assert_eq!((c.under[0], c.accepted), (2, 2), "{c:?}");
        let orphans: Vec<u64> = c.orphans.iter().map(|o| o.comment_id).collect();
        assert_eq!(orphans, [3, 4]);
        // the reader with the GitHub spelling accepts the lower-case one too
        let mut upper = comments.clone();
        upper
            .iter_mut()
            .for_each(|c| c.repo = "Acme/Widgets".into());
        let c = count_issue("Acme/Widgets", 2, &upper, &cfg, &approved, &keys, &[]);
        assert_eq!((c.under[0], c.accepted), (2, 2), "{c:?}");
    }
}
