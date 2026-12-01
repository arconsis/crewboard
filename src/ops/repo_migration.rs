//! `doctor --repo-move` (spec/messages#repository-moves): a read-only dry run for the
//! owner, before and after a repo transfer or rename.
//!
//! For the registry issue, the open tickets and a sample of the newest closed tickets it counts
//! the signed messages that verify under the current repo name and under each former name of
//! AUTHORITY.md, how many the crew accepts (the rule of `former_repos`, cutoff included), and
//! lists the messages that verify under no name. It posts and changes nothing.

use super::resolve_board_config;
use crate::comments::Comment;
use crate::config::BoardConfig;
use crate::ctx::{Global, fetch_authority_text, new_client};
use crate::error::CbResult;
use crate::feed;
use crate::github::api::issues::{self, State};
use crate::github::{Client, GhError};
use crate::protocol::former::{FormerRepo, under_name, verify_with_former};
use crate::protocol::header::Message;
use crate::protocol::signature::verify_any_spelling;
use crate::registry::{CREW_PREFIX, parse_join};
use crate::ticket::WORK_LABEL;
use ssh_key::PublicKey;
use std::collections::HashMap;
use std::fmt::Write as _;

/// How many of the newest closed tickets are sampled per repo.
pub const CLOSED_SAMPLE: usize = 20;

/// One signed message that verifies under no name.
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
    /// What the crew accepts: current name, or a former name whose cutoff is after the `ts`.
    pub accepted: usize,
    pub orphans: Vec<Orphan>,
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
/// author is the owner or an account that wrote a join.
pub fn count_issue(
    current: &str,
    number: u64,
    comments: &[Comment],
    owner: &str,
    keys: &HashMap<String, Vec<(PublicKey, String)>>,
    former: &[FormerRepo],
) -> IssueCount {
    let key = format!("{current}#{number}");
    let mut out = IssueCount {
        key: key.clone(),
        messages: 0,
        under: vec![0; 1 + former.len()],
        accepted: 0,
        orphans: Vec::new(),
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
        let Some(pk) = key_for(keys, msg.header.from.as_str(), c, owner) else {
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
            out.accepted += 1;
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
    out
}

/// The numbers of the ticket issues of one repo: all open ones, and the newest closed ones.
fn ticket_issues(client: &Client, repo: &str) -> Result<(Vec<u64>, Vec<u64>), GhError> {
    let numbers = |list: Vec<issues::IssueSummary>| list.into_iter().map(|i| i.number).collect();
    let open = issues::list_labelled(client, repo, WORK_LABEL, State::Open)?;
    // The closed list is a sample: one page, newest change first.
    let closed = issues::newest_closed(client, repo, WORK_LABEL, CLOSED_SAMPLE)?;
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
    let former = match fetch_authority_text(client, &main, &cfg.authority)? {
        Some(t) => crate::authority::parse(&t)?
            .map(|a| a.former_repos)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let (registry, _) = feed::issue_comments(
        client,
        &main,
        cfg.registry_issue,
        None,
        &cfg.maintainers().named_set(),
    )?;
    let keys = join_keys(&registry);
    let count = |repo: &str, n: u64, comments: &[Comment]| {
        // former names belong to the main repo only
        let f: &[FormerRepo] = if cfg.is_main_repo(repo) { &former } else { &[] };
        let mut c = count_issue(repo, n, comments, &cfg.owner_login, &keys, f);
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
            vec![count(&main, cfg.registry_issue, &registry)],
        ),
        ("open tickets".to_string(), open_counts),
        (
            format!("closed tickets (newest {CLOSED_SAMPLE} per repo)"),
            closed_counts,
        ),
    ];
    Ok(render(&main, &former, &sections))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::canonical::IssueRef;
    use crate::protocol::names::{AgentName, Kind, Re, Timestamp, To};
    use crate::protocol::signature::{Outgoing, generate_key, sign_message};

    #[test]
    fn count_issue_accepts_a_message_signed_in_another_case_of_the_repo() {
        let key = generate_key().unwrap();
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
        let c = count_issue("acme/widgets", 2, &comments, "owner-login", &keys, &[]);
        assert_eq!(c.messages, 4);
        assert_eq!((c.under[0], c.accepted), (2, 2), "{c:?}");
        let orphans: Vec<u64> = c.orphans.iter().map(|o| o.comment_id).collect();
        assert_eq!(orphans, [3, 4]);
        // the reader with the GitHub spelling accepts the lower-case one too
        let mut upper = comments.clone();
        upper
            .iter_mut()
            .for_each(|c| c.repo = "Acme/Widgets".into());
        let c = count_issue("Acme/Widgets", 2, &upper, "owner-login", &keys, &[]);
        assert_eq!((c.under[0], c.accepted), (2, 2), "{c:?}");
    }
}
