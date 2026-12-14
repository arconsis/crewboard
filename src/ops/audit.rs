//! `audit` (owner, spec/cli#commands): reads every comment of the initiative's repos and lists what
//! the signed comments show. See [`crate::audit`] for what counts.
//!
//! `audit --since <t> --recent-only` is the limited read (spec/security-details): it reads a
//! part of the feed, and its output names every finding class that this part cannot judge in
//! full. See [`Limited`].

use super::{Backend, Ctx, Global, World, load_world, resolve_board_config};
use crate::audit::{
    BoardAgent, BoardTicket, BoardView, FindingKind, Report, audit, audit_with_outside,
    reported_events,
};
use crate::base::{BackendError, FEED_MAX_PAGES, MAX_PAGES};
use crate::clock::{format_ts, now_epoch, parse_ts};
use crate::comments::Comment;
use crate::error::{CbError, CbResult};
use crate::feed;
use crate::late::liveness::LATE_INTERVALS;
use crate::protocol::replay::COPY_LOOKBACK_SECS;
use crate::registry::CREW_PREFIX;
use crate::rules::fields::Field;
use crate::services::ticket_index::{discover_tickets, read_ticket_rows};
use crate::ticket::{out_of_window_messages, verified_messages};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// `--since` is an ISO time (`2026-10-16T08:00:00Z`) or a duration back from now (`90m`, `2h`,
/// `7d`). The one reader of `--since`, for `audit` and `retro`. The day unit exists only here:
/// the durations of the other commands (waits, intervals) have none.
pub fn parse_since(s: &str, now: i64) -> CbResult<i64> {
    if let Some(t) = parse_ts(s) {
        return Ok(t);
    }
    let days = s
        .strip_suffix('d')
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(86_400));
    if let Some(back) = days {
        return Ok(now.saturating_sub(back));
    }
    crate::clock::parse_duration(s)
        .map(|d| now - d.as_secs() as i64)
        .map_err(|_| {
            CbError::usage(format!(
                "bad --since '{s}' (use 2026-10-16T08:00:00Z or 90m, 2h or 7d)"
            ))
        })
}

/// What a limited read (`audit --since <t> --recent-only`) read, and what it could not judge.
///
/// The read: the comments of each repo that changed since `t - COPY_LOOKBACK_SECS`, the whole
/// comment list of each issue that has a crew message in that part or that is a board ticket
/// with a comment in that part, and the comments of the registry issues that count (the
/// registry log, which the command has already). What this judges, for the comments created since `t`:
///
/// - the checks of one comment (signature, window, sender, account, edit, header) need the
///   comment and the registry only;
/// - the copy rule: a copy is created at most `COPY_LOOKBACK_SECS` after its original, so the
///   original is in the read. A copy outside a registry issue has a crew header, so its issue
///   is read in full and the original is there in any case. The look-back is what finds the
///   original of a copy on a registry issue in the part that does not count (after a move of
///   the registry): that part comes from the feed only;
/// - wrong writer: a message with a crew header makes its issue one that is read in full, so
///   the assignment of the ticket is there, whatever its age. The signature binds the issue,
///   so every original of a copy on that issue is there too.
///
/// What it does not judge in full, and says so in the output:
///
/// - field mismatch of a board ticket without a comment in the part (not compared);
/// - a headerless owner-account comment outside the session windows that the read shows: a
///   window starts at the first signed message of the agent, which can be older than the read.
///   A comment inside a window of the read is a finding as in the full audit (a window of the
///   read is never longer than the real one);
/// - the session windows and every count are of the read part only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Limited {
    /// Always false: the mark of a limited read for a reader of the JSON.
    pub full_audit: bool,
    /// The feed was read from this time: `--since` less the look-back for copies.
    pub read_from: String,
    /// Issues whose whole comment list was read.
    pub issues_read_in_full: usize,
    pub board_tickets: usize,
    /// Board tickets whose fields were compared with the log: those read in full.
    pub board_tickets_compared: usize,
    /// Headerless owner-account comments since `--since` outside the session windows of the
    /// read: not judged.
    pub headerless_owner_not_judged: usize,
    /// Every finding class and number that the read does not give in full, in words.
    pub not_judged: Vec<NotJudged>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotJudged {
    pub class: &'static str,
    pub what: String,
}

impl Limited {
    fn new(
        read_from: i64,
        issues_read_in_full: usize,
        board_tickets: usize,
        board_tickets_compared: usize,
        headerless_owner_not_judged: usize,
    ) -> Limited {
        let not_compared = board_tickets - board_tickets_compared;
        Limited {
            full_audit: false,
            read_from: format_ts(read_from),
            issues_read_in_full,
            board_tickets,
            board_tickets_compared,
            headerless_owner_not_judged,
            not_judged: vec![
                NotJudged {
                    class: FindingKind::FieldMismatch.word(),
                    what: format!(
                        "{not_compared} of {board_tickets} board ticket(s) NOT compared with the signed log (Status, Agent): they have no comment in the read part. The agent fields (Role, Key, State) are all compared"
                    ),
                },
                NotJudged {
                    class: FindingKind::HeaderlessOwner.word(),
                    what: format!(
                        "{headerless_owner_not_judged} headerless owner-account comment(s) since --since NOT judged: they are outside the session windows of the read part, and a session can have started before that part. A listed finding can name fewer agents than the full audit"
                    ),
                },
                NotJudged {
                    class: "session windows and counts",
                    what: "the session windows, the comments scanned and the foreign comments are of the read part only".to_string(),
                },
            ],
        }
    }
}

/// An issue as (repo key, number): one spelling for every case of the repo name.
type IssueKey = (String, u64);

/// The comments of a limited read from `from` (see [`Limited`]), each one time, and the issues
/// that were read in full as (repo key, issue).
fn read_recent(
    ctx: &Ctx,
    world: &World,
    board: &BoardView,
    from: i64,
) -> CbResult<(Vec<Comment>, BTreeSet<IssueKey>)> {
    let maintainers = ctx.cfg.maintainers().named_set();
    let tickets: BTreeSet<IssueKey> = board.tickets.iter().filter_map(ticket_of).collect();
    let mut by_id: BTreeMap<u64, Comment> = BTreeMap::new();
    let mut in_full = BTreeSet::new();
    for repo in &ctx.cfg.repos {
        let key = crate::base::repo_key(repo);
        let whole = |c: &Comment| {
            !ctx.cfg.is_registry(repo, c.issue)
                && (c.body.starts_with(CREW_PREFIX) || tickets.contains(&(key.clone(), c.issue)))
        };
        let feed = feed::feed_with_issues(ctx.client(), repo, from, &maintainers, &whole)
            .map_err(|e| recent_too_long(e, repo, from))?;
        by_id.extend(feed.comments.into_iter().map(|c| (c.id, c)));
        for (issue, list) in feed.issues {
            // the list of the issue as it is now takes the place of the comments of the feed
            by_id.extend(list.into_iter().map(|c| (c.id, c)));
            in_full.insert((key.clone(), issue));
        }
    }
    for c in &world.registry_comments {
        by_id.entry(c.id).or_insert_with(|| c.clone());
    }
    Ok((by_id.into_values().collect(), in_full))
}

/// The error of a limited read that is longer than the page limit (the feed of a repo from
/// `from`: `FEED_MAX_PAGES` pages; the list of one issue: `MAX_PAGES` pages): a usage error
/// (exit 64) that names the two ways out of `audit`. Any other error stays as it is.
fn recent_too_long(e: CbError, repo: &str, from: i64) -> CbError {
    let CbError::Network(BackendError::PageLimit(_)) = e else {
        return e;
    };
    CbError::usage(format!(
        "more than {} comments of {repo} changed since {}, or one issue of that part has more than {} comments, and `audit --recent-only` does not read that many. Pass a later --since, or run the audit without --recent-only: it reads the whole feed",
        FEED_MAX_PAGES * 100,
        format_ts(from),
        MAX_PAGES * 100
    ))
}

/// The (repo key, issue) of a board ticket.
fn ticket_of(t: &BoardTicket) -> Option<IssueKey> {
    let (repo, n) = t.key.rsplit_once('#')?;
    Some((crate::base::repo_key(repo), n.parse().ok()?))
}

pub fn run(g: &Global, json_out: bool, since: Option<&str>, recent_only: bool) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let backend = Backend::owner()?;
    let now = now_epoch();
    let since = since.map(|s| parse_since(s, now)).transpose()?;
    if recent_only && since.is_none() {
        return Err(CbError::usage(
            "--recent-only needs --since: it reads the feed from that time only",
        ));
    }
    let ctx = Ctx::load(backend, cfg, g.dir()?)?;
    let world = load_world(&ctx, &[], &mut crate::state::StateCache::default())?;
    super::require_maintainer(&ctx, "may run the audit")?;
    let mut comments = Vec::new();
    for repo in ctx.cfg.repos.iter().filter(|_| !recent_only) {
        // the deep check: always the whole feed from GitHub, never the local copy of `status`
        comments.extend(
            feed::whole_feed(
                ctx.client(),
                repo,
                None,
                true,
                &ctx.cfg.maintainers().named_set(),
            )?
            .comments,
        );
    }
    let mut heartbeats: BTreeMap<String, i64> = BTreeMap::new();
    for e in world.reg.agents.values() {
        let item = e.join.as_ref().and_then(|j| world.items.get(&j.item_id));
        let running = item
            .and_then(|i| i.get(Field::State))
            .is_some_and(crate::late::liveness::heartbeat_state);
        if let (true, Some(hb)) = (
            running,
            item.and_then(|i| i.get(Field::Heartbeat))
                .and_then(parse_ts),
        ) {
            heartbeats.insert(e.name.clone(), hb);
        }
    }
    let mut board = board_view(&ctx, &world)?;
    // the limited read: a part of the feed, and only the tickets that were read in full are
    // compared with the board
    let mut limited_read = None;
    if let (true, Some(t)) = (recent_only, since) {
        // a time before 1970 is no time of the feed
        let from = t.saturating_sub(COPY_LOOKBACK_SECS).max(0);
        let (read, in_full) = read_recent(&ctx, &world, &board, from)?;
        comments = read;
        let all = board.tickets.len();
        board
            .tickets
            .retain(|b| ticket_of(b).is_some_and(|k| in_full.contains(&k)));
        limited_read = Some((from, in_full.len(), all, board.tickets.len()));
    }
    let reg_msgs = verified_messages(&world.registry_comments, &ctx.cfg, &world.trust);
    let late = out_of_window_messages(&world.registry_comments, &ctx.cfg, &world.trust);
    let reported = reported_events(&reg_msgs, &late);
    let grace = LATE_INTERVALS * ctx.hb_interval;
    if let (Some((from, in_full, tickets, compared)), Some(t)) = (limited_read, since) {
        let (mut report, outside) = audit_with_outside(
            &ctx.cfg,
            &world.reg,
            &comments,
            &heartbeats,
            grace,
            &reported,
            &board,
        );
        report.findings.retain(|f| f.created_epoch >= t);
        let not_judged = outside.iter().filter(|at| **at >= t).count();
        let limited = Limited::new(from, in_full, tickets, compared, not_judged);
        return Ok(if json_out {
            json!({"initiative": ctx.cfg.initiative, "since": format_ts(t), "limited": limited, "limited_report": report})
                .to_string()
                + "\n"
        } else {
            render_limited(&ctx.cfg.initiative, &report, t, grace, &limited)
        });
    }
    let mut report = audit(
        &ctx.cfg,
        &world.reg,
        &comments,
        &heartbeats,
        grace,
        &reported,
        &board,
    );
    if let Some(t) = since {
        report.findings.retain(|f| f.created_epoch >= t);
    }
    Ok(if json_out {
        json!({"initiative": ctx.cfg.initiative, "since": since.map(format_ts), "report": report})
            .to_string()
            + "\n"
    } else {
        render(&ctx.cfg.initiative, &report, since, grace)
    })
}

/// The ticket and agent fields as the board shows them now. The tickets are found as `prune`
/// finds them and read by id; the agent items are in the world already.
fn board_view(ctx: &Ctx, world: &World) -> CbResult<BoardView> {
    let mut cache = crate::state::StateCache::default();
    discover_tickets(&ctx.reader(), &world.trust, &mut cache.index)?;
    let tickets = read_ticket_rows(&ctx.reader(), &mut cache.index.tickets)?
        .into_iter()
        .map(|r| BoardTicket {
            key: format!("{}#{}", r.repo, r.issue),
            item_id: r.item_id,
            status: r.status.map(|s| s.as_str().to_string()),
            agent: r.agent,
        })
        .collect();
    let agents = world
        .reg
        .agents
        .values()
        .filter_map(|e| {
            let item = world.items.get(&e.join.as_ref()?.item_id)?;
            Some(BoardAgent {
                name: e.name.clone(),
                role: item.get(Field::Role).map(str::to_string),
                key: item.get(Field::Key).map(str::to_string),
                state: item.get(Field::State).map(str::to_string),
            })
        })
        .collect();
    Ok(BoardView { tickets, agents })
}

/// The session windows in one line, or `none`.
fn windows_text(r: &Report) -> String {
    if r.windows.is_empty() {
        "none".to_string()
    } else {
        r.windows
            .iter()
            .map(|w| format!("{} {}..{}", w.agent, format_ts(w.from), format_ts(w.to)))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

pub fn render(initiative: &str, r: &Report, since: Option<i64>, grace: i64) -> String {
    let mut s = format!(
        "audit of initiative {initiative}: {} comment(s) scanned{}\nSource: signed comments (GitHub keeps no history of field values, docs/design/spec/cli.md#commands), and the board fields for field-mismatch.\nSession windows (first to last signed message of an agent, plus {grace} s): {}\n",
        r.scanned,
        since.map_or(String::new(), |t| format!(
            ", findings since {}",
            format_ts(t)
        )),
        windows_text(r)
    );
    s.push_str(&sections(r, None));
    s.push_str(&format!(
        "\nheaderless owner-account comments outside every agent session: {} (not listed)\nforeign comments without a crew header: {}\nfindings: {}\n",
        r.owner_comments_outside_sessions,
        r.foreign_comments,
        r.findings.len()
    ));
    s
}

/// The text of a limited read (`--since <t> --recent-only`). The first and the last line say
/// that it is no full audit, and the lines after the first name what was not judged.
pub fn render_limited(initiative: &str, r: &Report, since: i64, grace: i64, l: &Limited) -> String {
    let mut s = format!(
        "LIMITED audit of initiative {initiative} (--recent-only: NOT a full audit): {} comment(s) read, findings since {}\nRead: the comments that changed since {} ({} min before --since, for the copy rule), the whole comment list of {} issue(s) with a crew message or a board ticket comment in that part, and the registry issue.\nNot judged in full (`crewboard audit` without --recent-only judges all of it):\n",
        r.scanned,
        format_ts(since),
        l.read_from,
        COPY_LOOKBACK_SECS / 60,
        l.issues_read_in_full,
    );
    for n in &l.not_judged {
        s.push_str(&format!("  [{}] {}\n", n.class, n.what));
    }
    s.push_str(&format!(
        "Source: signed comments (GitHub keeps no history of field values, docs/design/spec/cli.md#commands), and the board fields for field-mismatch.\nSession windows of the read part (first to last signed message of an agent in it, plus {grace} s; a session can have started earlier): {}\n",
        windows_text(r)
    ));
    s.push_str(&sections(r, Some(l)));
    s.push_str(&format!(
        "\nheaderless owner-account comments since {} outside the session windows of the read part: {} (NOT judged, not listed)\nforeign comments without a crew header in the read part: {}\nfindings in the read part: {} (limited read, NOT a full audit: see the lines \"Not judged in full\" above)\n",
        format_ts(since),
        l.headerless_owner_not_judged,
        r.foreign_comments,
        r.findings.len()
    ));
    s
}

/// The finding kinds that have a section with a title of their own, in the order of the text.
/// Such a section is always printed, also with the count 0.
const TITLED: [(FindingKind, &str); 9] = [
    (
        FindingKind::HeaderlessOwner,
        "headerless comments by the owner's account while an agent session ran (in one-account mode an agent with the owner's token may have posted them; confirm each)",
    ),
    (FindingKind::BadSignature, "bad signatures"),
    (FindingKind::Edited, "edited messages"),
    (FindingKind::UnknownSender, "messages of unknown senders"),
    (
        FindingKind::ForeignAuthor,
        "crew headers by a foreign author",
    ),
    (FindingKind::Malformed, "malformed crew headers"),
    // the three causes: the signed `ts` of a message or of a join request is outside the window
    // around the creation time of the comment, or the issue already shows the sender and the
    // signature (spec/messages#signature)
    (
        FindingKind::Replayed,
        "replayed messages (a signed time outside the time window, or a copy of a signed message)",
    ),
    (
        FindingKind::WrongWriter,
        "transitions by the wrong writer (derived from signed messages)",
    ),
    (
        FindingKind::FieldMismatch,
        "board fields that the log does not support (the log is the truth, the board is a view)",
    ),
];

/// One section for each finding kind, with its count and its findings, so that the sections
/// list every finding that the last line counts. A kind of [`TITLED`] has its title and is
/// always printed: today that is every kind. A kind that is not there (one that a later release
/// adds and forgets here) gets a section with its word ([`FindingKind::word`]) as the title,
/// after the titled ones, in the order of the first finding; it is printed only when it has a
/// finding. `limited`: the two headings that a part of the feed does not judge in full say so.
fn sections(r: &Report, limited: Option<&Limited>) -> String {
    sections_of(r, limited, &TITLED)
}

/// [`sections`] with the titled kinds as a parameter, for the test of the rule for the others.
fn sections_of(r: &Report, limited: Option<&Limited>, titled: &[(FindingKind, &str)]) -> String {
    let mut s = String::new();
    let mut all: Vec<(FindingKind, &str)> = titled.to_vec();
    for f in &r.findings {
        if !all.iter().any(|(k, _)| *k == f.kind) {
            all.push((f.kind, f.kind.word()));
        }
    }
    for (kind, title) in all {
        let list: Vec<_> = r.findings.iter().filter(|f| f.kind == kind).collect();
        let part = match (limited, kind) {
            (Some(l), FindingKind::FieldMismatch) => format!(
                " (only the {} compared tickets of {})",
                l.board_tickets_compared, l.board_tickets
            ),
            (Some(_), FindingKind::HeaderlessOwner) => {
                " (only the sessions of the read part)".to_string()
            }
            _ => String::new(),
        };
        s.push_str(&format!("\n{title}{part}: {}\n", list.len()));
        for f in list {
            if kind == FindingKind::FieldMismatch {
                s.push_str(&format!(
                    "  [{}] {}\n    {}\n",
                    kind.word(),
                    f.detail,
                    f.url
                ));
                continue;
            }
            s.push_str(&format!(
                "  [{}] {}#{} comment {} by {} at {}\n    {}\n    {}{}\n",
                kind.word(),
                f.repo,
                f.issue,
                f.comment_id,
                f.author,
                f.created,
                f.url,
                f.detail,
                match f.reported_to_owner {
                    Some(true) =>
                        "\n    reported to the owner: yes (a signed kind=info exists)".to_string(),
                    Some(false) =>
                        "\n    reported to the owner: NO signed kind=info exists yet".to_string(),
                    None => String::new(),
                }
            ));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn since_is_a_time_or_a_duration_back_from_now() {
        let now = parse_ts("2026-10-16T12:00:00Z").unwrap();
        assert_eq!(
            parse_since("2026-10-16T08:00:00Z", now).unwrap(),
            now - 4 * 3600
        );
        assert_eq!(parse_since("90m", now).unwrap(), now - 5400);
        assert_eq!(parse_since("2h", now).unwrap(), now - 7200);
        assert_eq!(parse_since("7d", now).unwrap(), now - 7 * 86400);
        assert_eq!(parse_since("1d", now).unwrap(), now - 86400);
        for bad in [
            "",
            "yesterday",
            "0m",
            "2026-10-16",
            "0d",
            "d",
            "-1d",
            "1.5d",
            "1 d",
            "7D",
        ] {
            assert!(parse_since(bad, now).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_text_lists_each_finding_with_its_url_and_says_when_nothing_was_found() {
        let empty = Report {
            scanned: 3,
            windows: vec![],
            findings: vec![],
            owner_comments_outside_sessions: 1,
            foreign_comments: 0,
        };
        let t = render("t", &empty, None, 60);
        assert!(
            t.contains("findings: 0") && t.contains("bad signatures: 0"),
            "{t}"
        );
        assert!(t.contains("outside every agent session: 1"));
        let r = Report {
            findings: vec![crate::audit::Finding {
                kind: FindingKind::BadSignature,
                comment_id: 9,
                repo: "a/b".into(),
                issue: 2,
                url: "https://github.com/a/b/issues/2#issuecomment-9".into(),
                author: "o".into(),
                created: "2026-10-16T08:00:00Z".into(),
                created_epoch: 0,
                detail: "claims from=x".into(),
                reported_to_owner: Some(false),
            }],
            ..empty
        };
        let t = render("t", &r, None, 60);
        assert!(
            t.contains("bad signatures: 1") && t.contains("comment 9 by o"),
            "{t}"
        );
        assert!(
            t.contains("issuecomment-9") && t.contains("NO signed kind=info exists yet"),
            "{t}"
        );
        assert!(t.contains("findings: 1"));
    }

    fn one_finding() -> Report {
        Report {
            scanned: 3,
            windows: vec![crate::audit::Window {
                agent: "a@h".into(),
                from: 0,
                to: 60,
            }],
            findings: vec![crate::audit::Finding {
                kind: FindingKind::BadSignature,
                comment_id: 9,
                repo: "a/b".into(),
                issue: 2,
                url: "https://github.com/a/b/issues/2#issuecomment-9".into(),
                author: "o".into(),
                created: "2026-10-16T08:00:00Z".into(),
                created_epoch: 0,
                detail: "claims from=x".into(),
                reported_to_owner: Some(true),
            }],
            owner_comments_outside_sessions: 1,
            foreign_comments: 2,
        }
    }

    /// The text of the full audit, with and without `--since`, byte for byte. It is the text
    /// that release 0.28.0 printed, plus the section of the replayed messages after the
    /// malformed crew headers: 0.28.0 counted these findings and did not list them.
    #[test]
    fn the_text_of_the_full_audit_is_the_one_of_0_28_0_plus_the_section_of_replayed_messages() {
        let head = "Source: signed comments (GitHub keeps no history of field values, docs/design/spec/cli.md#commands), and the board fields for field-mismatch.\nSession windows (first to last signed message of an agent, plus 60 s): a@h 1970-01-01T00:00:00Z..1970-01-01T00:01:00Z\n";
        let rest = "\nheaderless comments by the owner's account while an agent session ran (in one-account mode an agent with the owner's token may have posted them; confirm each): 0\n\nbad signatures: 1\n  [bad-signature] a/b#2 comment 9 by o at 2026-10-16T08:00:00Z\n    https://github.com/a/b/issues/2#issuecomment-9\n    claims from=x\n    reported to the owner: yes (a signed kind=info exists)\n\nedited messages: 0\n\nmessages of unknown senders: 0\n\ncrew headers by a foreign author: 0\n\nmalformed crew headers: 0\n\nreplayed messages (a signed time outside the time window, or a copy of a signed message): 0\n\ntransitions by the wrong writer (derived from signed messages): 0\n\nboard fields that the log does not support (the log is the truth, the board is a view): 0\n\nheaderless owner-account comments outside every agent session: 1 (not listed)\nforeign comments without a crew header: 2\nfindings: 1\n";
        assert_eq!(
            render("t", &one_finding(), Some(3600), 60),
            format!(
                "audit of initiative t: 3 comment(s) scanned, findings since 1970-01-01T01:00:00Z\n{head}{rest}"
            )
        );
        assert_eq!(
            render("t", &one_finding(), None, 60),
            format!("audit of initiative t: 3 comment(s) scanned\n{head}{rest}")
        );
        // the same report with one replayed message: its entry, and the two counts
        let mut r = one_finding();
        r.findings.push(finding(FindingKind::Replayed, 12));
        let empty = "\nreplayed messages (a signed time outside the time window, or a copy of a signed message): 0\n";
        let section = "\nreplayed messages (a signed time outside the time window, or a copy of a signed message): 1\n  [replayed-message] a/b#2 comment 12 by o at 2026-10-16T08:00:00Z\n    https://github.com/a/b/issues/2#issuecomment-12\n    detail of 12\n    reported to the owner: NO signed kind=info exists yet\n";
        assert_eq!(rest.matches(empty).count(), 1);
        let rest = rest
            .replace(empty, section)
            .replace("findings: 1\n", "findings: 2\n");
        assert_eq!(
            render("t", &r, None, 60),
            format!("audit of initiative t: 3 comment(s) scanned\n{head}{rest}")
        );
    }

    fn finding(kind: FindingKind, id: u64) -> crate::audit::Finding {
        crate::audit::Finding {
            kind,
            comment_id: id,
            repo: "a/b".into(),
            issue: 2,
            url: format!("https://github.com/a/b/issues/2#issuecomment-{id}"),
            author: "o".into(),
            created: "2026-10-16T08:00:00Z".into(),
            created_epoch: 0,
            detail: format!("detail of {id}"),
            reported_to_owner: Some(false),
        }
    }

    /// Every finding kind. The `match` does not compile when a kind is new: add the kind to
    /// the list too, and the test below then checks that the text lists it.
    const ALL_KINDS: [FindingKind; 9] = [
        FindingKind::HeaderlessOwner,
        FindingKind::BadSignature,
        FindingKind::Edited,
        FindingKind::UnknownSender,
        FindingKind::Malformed,
        FindingKind::Replayed,
        FindingKind::ForeignAuthor,
        FindingKind::WrongWriter,
        FindingKind::FieldMismatch,
    ];

    fn all_kinds() -> Vec<FindingKind> {
        for k in ALL_KINDS {
            match k {
                FindingKind::HeaderlessOwner
                | FindingKind::BadSignature
                | FindingKind::Edited
                | FindingKind::UnknownSender
                | FindingKind::Malformed
                | FindingKind::Replayed
                | FindingKind::ForeignAuthor
                | FindingKind::WrongWriter
                | FindingKind::FieldMismatch => {}
            }
        }
        let mut words: Vec<&str> = ALL_KINDS.iter().map(|k| k.word()).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), ALL_KINDS.len(), "a kind is in the list twice");
        ALL_KINDS.to_vec()
    }

    /// The findings that the sections of `text` list: (the sum of the counts in the section
    /// headings, the number of finding entries). `text` starts after the head lines.
    fn listed(text: &str) -> (usize, usize) {
        let lines: Vec<&str> = text.lines().collect();
        let mut counts = 0;
        let mut entries = 0;
        for (i, l) in lines.iter().enumerate() {
            if l.starts_with("  [") {
                entries += 1;
            } else if i > 0 && lines[i - 1].is_empty() {
                // a section heading ends with `: <count>`; the lines after the sections do not
                counts += l
                    .rsplit_once(": ")
                    .and_then(|(_, n)| n.parse::<usize>().ok())
                    .unwrap_or(0);
            }
        }
        (counts, entries)
    }

    #[test]
    fn the_text_lists_the_findings_of_every_kind_and_as_many_as_the_last_line_counts() {
        // two findings of each kind, and the kinds mixed
        let mut findings = Vec::new();
        for round in 0..2u64 {
            for (i, kind) in all_kinds().into_iter().enumerate() {
                findings.push(finding(kind, 100 * (round + 1) + i as u64));
            }
        }
        let n = findings.len();
        let r = Report {
            findings,
            ..one_finding()
        };
        let l = Limited::new(2400, 4, 5, 2, 7);
        let full = render("t", &r, None, 60);
        let limited = render_limited("t", &r, 3600, 60, &l);
        assert!(full.ends_with(&format!("\nfindings: {n}\n")), "{full}");
        assert!(
            limited.contains(&format!("\nfindings in the read part: {n} (limited read")),
            "{limited}"
        );
        for text in [&full, &limited] {
            // the sections start after the line of the session windows
            let body = text.split_once("\nSession windows").unwrap().1;
            assert_eq!(listed(body), (n, n), "{text}");
            for f in &r.findings {
                let word = f.kind.word();
                // the entry of each finding, with the kind, the comment and the detail
                let entry = if f.kind == FindingKind::FieldMismatch {
                    format!("  [{word}] {}\n    {}\n", f.detail, f.url)
                } else {
                    format!(
                        "  [{word}] a/b#2 comment {} by o at 2026-10-16T08:00:00Z\n    {}\n    {}\n    reported to the owner: NO",
                        f.comment_id, f.url, f.detail
                    )
                };
                assert_eq!(text.matches(&entry).count(), 1, "{word}: {text}");
            }
            // each kind has one section, and its heading has the count of the kind
            for kind in all_kinds() {
                let first = format!(": 2\n  [{}] ", kind.word());
                assert_eq!(text.matches(&first).count(), 1, "{}: {text}", kind.word());
            }
        }
        let heading = "\n\nmalformed crew headers: 2\n";
        let replayed = "\n\nreplayed messages (a signed time outside the time window, or a copy of a signed message): 2\n  [replayed-message] ";
        for text in [&full, &limited] {
            assert!(text.contains(replayed), "{text}");
            assert!(text.find(heading) < text.find(replayed), "{text}");
            assert!(!text.contains("\nreplayed-message: "), "{text}");
        }
    }

    /// Every kind has a titled section, so each section is printed also with the count 0, in
    /// the full audit and in the limited read.
    #[test]
    fn every_kind_has_a_titled_section_that_is_printed_also_without_a_finding() {
        for kind in all_kinds() {
            assert_eq!(
                TITLED.iter().filter(|(k, _)| *k == kind).count(),
                1,
                "{}",
                kind.word()
            );
        }
        let none = Report {
            findings: vec![],
            ..one_finding()
        };
        let l = Limited::new(2400, 4, 5, 2, 7);
        for text in [
            render("t", &none, None, 60),
            render_limited("t", &none, 3600, 60, &l),
        ] {
            let body = text.split_once("\nSession windows").unwrap().1;
            assert_eq!(listed(body), (0, 0), "{text}");
            // a section heading comes after an empty line; the last line `findings: 0` does not
            let lines: Vec<&str> = body.lines().collect();
            let headings = (1..lines.len())
                .filter(|i| lines[i - 1].is_empty() && lines[*i].ends_with(": 0"))
                .count();
            assert_eq!(headings, TITLED.len(), "{text}");
            assert!(
                text.contains("\n\nreplayed messages (a signed time outside the time window, or a copy of a signed message): 0\n"),
                "{text}"
            );
        }
    }

    /// The rule for a kind that has no titled section (none today, so the test takes one out):
    /// a section with the word of the kind as the heading, after the titled ones, and only
    /// when the kind has a finding. No finding is counted and not listed.
    #[test]
    fn a_kind_without_a_titled_section_is_listed_under_its_word_when_it_has_a_finding() {
        let titled: Vec<_> = TITLED
            .iter()
            .copied()
            .filter(|(k, _)| *k != FindingKind::Replayed)
            .collect();
        assert_eq!(titled.len(), TITLED.len() - 1);
        let without = sections_of(&one_finding(), None, &titled);
        assert!(!without.contains("replayed"), "{without}");
        assert_eq!(listed(&without), (1, 1), "{without}");
        let mut r = one_finding();
        r.findings.push(finding(FindingKind::Replayed, 12));
        let with = sections_of(&r, None, &titled);
        assert_eq!(listed(&with), (2, 2), "{with}");
        assert!(
            with.ends_with("(the log is the truth, the board is a view): 0\n\nreplayed-message: 1\n  [replayed-message] a/b#2 comment 12 by o at 2026-10-16T08:00:00Z\n    https://github.com/a/b/issues/2#issuecomment-12\n    detail of 12\n    reported to the owner: NO signed kind=info exists yet\n"),
            "{with}"
        );
    }

    #[test]
    fn a_limited_read_over_the_page_limit_is_a_usage_error_with_the_ways_out_of_audit() {
        let e = recent_too_long(
            CbError::Network(BackendError::PageLimit("comments of a/b".into())),
            "a/b",
            3600,
        );
        assert_eq!(e.exit(), crate::exit::Exit::Usage);
        let text = e.to_string();
        assert!(
            text.contains("more than 40000 comments of a/b changed since 1970-01-01T01:00:00Z")
                && text.contains("one issue of that part has more than 5000 comments")
                && text.contains("Pass a later --since, or run the audit without --recent-only"),
            "{text}"
        );
        for other in ["poll", "watch", "retro"] {
            assert!(!text.contains(other), "{other}: {text}");
        }
        // any other error keeps its kind
        let e = recent_too_long(CbError::Network(BackendError::Shape("x".into())), "a/b", 0);
        assert_eq!(e.exit(), crate::exit::Exit::Network);
    }

    #[test]
    fn the_text_of_a_limited_read_says_so_first_and_last_and_names_what_it_left_out() {
        let l = Limited::new(2400, 4, 5, 2, 7);
        let t = render_limited("t", &one_finding(), 3600, 60, &l);
        let lines: Vec<&str> = t.lines().collect();
        assert!(
            lines[0].starts_with("LIMITED audit of initiative t (--recent-only: NOT a full audit): 3 comment(s) read, findings since 1970-01-01T01:00:00Z"),
            "{t}"
        );
        assert!(
            lines[1].contains("changed since 1970-01-01T00:40:00Z (20 min before --since")
                && lines[1].contains("4 issue(s)"),
            "{t}"
        );
        // each class that is not judged in full, with its number
        assert!(
            t.contains("  [field-mismatch] 3 of 5 board ticket(s) NOT compared"),
            "{t}"
        );
        assert!(
            t.contains("  [headerless-owner-comment] 7 headerless owner-account comment(s) since --since NOT judged"),
            "{t}"
        );
        assert!(t.contains("  [session windows and counts] "), "{t}");
        // no line of the full audit that a reader can take for a judgement of everything
        assert!(!t.contains("outside every agent session"), "{t}");
        assert!(!t.lines().any(|l| l.starts_with("findings: ")), "{t}");
        assert_eq!(
            *lines.last().unwrap(),
            "findings in the read part: 1 (limited read, NOT a full audit: see the lines \"Not judged in full\" above)"
        );
        assert!(t.contains(": 7 (NOT judged, not listed)"), "{t}");
        // the two headings that are not judged in full say so
        assert!(
            t.contains("(the log is the truth, the board is a view) (only the 2 compared tickets of 5): 0\n"),
            "{t}"
        );
        assert!(
            t.contains("confirm each) (only the sessions of the read part): 0\n"),
            "{t}"
        );
        // the findings are listed as in the full audit
        assert!(
            t.contains("bad signatures: 1") && t.contains("comment 9 by o"),
            "{t}"
        );
        // the JSON names the same, and says that this is no full audit
        let v = serde_json::to_value(&l).unwrap();
        assert_eq!(v["full_audit"], false);
        assert_eq!(v["read_from"], "1970-01-01T00:40:00Z");
        assert_eq!(v["board_tickets"], 5);
        assert_eq!(v["board_tickets_compared"], 2);
        assert_eq!(v["headerless_owner_not_judged"], 7);
        let classes: Vec<&str> = v["not_judged"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["class"].as_str().unwrap())
            .collect();
        assert_eq!(
            classes,
            [
                "field-mismatch",
                "headerless-owner-comment",
                "session windows and counts"
            ]
        );
    }
}
