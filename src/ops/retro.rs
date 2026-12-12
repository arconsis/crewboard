//! `retro` (spec/retro): reads the signed log of the tickets and prints a retrospective report.
//! See [`crate::retro`] for what counts. It writes nothing: no comment, no board field, no
//! cursor and no state file.
//!
//! Requests: the board, the authority file, the registry issue and the agent items (the reads of
//! every command that loads the registry), then one request per 100 comments of each repo.
//! With `--since`, the feed holds only the comments that changed since that time; each issue
//! that has a crew message among them is then read in full (one request per 100 comments of the
//! issue), because the report needs the whole log of a ticket.
//!
//! The section "Outcome" needs the commits of the default branch, to find a revert: one request
//! per 100 commits of each repo with a merged ticket, from the delivery of the earliest such
//! merge, at most [`REVERT_PAGES`] pages per repo. This read is soft, and each repo is judged
//! on its own: when the read of a repo fails or its list is longer, the report prints and
//! names the repo with the cause. Each page is asked for one time, without a repeat and
//! without a wait for a rate limit. No merged ticket: no request.
//!
//! The section "Checks that never failed" reads the signed lines of the check runs in the
//! comments above: no request of its own.
//!
//! The section "Review modes" reads the verify results in the comments above and the numbers
//! of "Outcome": no request of its own.
//!
//! The section "Expected and received" reads the assignments, the `done` messages, the verify
//! results and the closes in the comments above: no request of its own.
//!
//! The origin links of "Outcome" read the `origin:` line of the assignments in the comments
//! above: no request of its own.
//!
//! The section "Rules" reads `rules:` of the AUTHORITY.md text that the context read when it
//! loaded, and the verify results in the comments above: no request of its own. It counts only
//! what the read holds: with `--since`, a window that would start earlier starts at that time.
//!
//! The section "Suggestions" applies fixed thresholds to the numbers above, and reads
//! `owner_wait_days` of the same AUTHORITY.md text: no request of its own, no model call.
//! `--draft-rules` prints only the drafts of `rules:` of the suggestions `rule-candidate`.

use super::audit::parse_since;
use super::{Ctx, Global, load_world};
use crate::backend::hosting::Hosting;
use crate::base::BackendError;
use crate::base::TicketRef;
use crate::base::{FEED_MAX_PAGES, MAX_PAGES};
use crate::clock::{format_ts, now_epoch, parse_ts};
use crate::comments::Comment;
use crate::error::{CbError, CbResult};
use crate::feed;
use crate::registry::{CREW_PREFIX, Trust};
use crate::retro::suggest::{Input as SuggestInput, Num, Suggestion, suggestions};
use crate::retro::{
    BaseCommit, Event, OriginLink, RULE_REVIEW_DAYS, ReadFault, RepoCommits, RepoNames, Report,
    ReviewMode, RuleDef, RuleWindow, Rules, SUGGESTIONS_IN_TEXT, Spread, TicketLog, Unread, Window,
    fold,
};
use crate::state::StateCache;
use crate::ticket::{Sender, out_of_window_messages, verified_messages};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What `retro` prints, and whether the report has no ticket (exit 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    pub text: String,
    /// One line for stderr: `--draft-rules` could not read `rules:`. The exit code stays.
    pub note: Option<String>,
    pub empty: bool,
}

/// The context of a reader of the board, as `status` opens it: a joined agent reads with its own
/// config and token, anyone else (the owner) with the board config of the config dir and the
/// token of the caller. No role is asked for: the report holds only what the comments of the
/// repos show to every reader.
fn open(g: &Global) -> CbResult<Ctx> {
    super::open_reader(g)
}

/// The error of a comment list that is longer than the page limit (the feed of a repo:
/// `FEED_MAX_PAGES` pages over all its windows; the list of one ticket: `MAX_PAGES` pages): a
/// usage error (exit 64), because the fix is another command line (`--since`, or a later one),
/// not a retry. Any other error stays as it is.
fn too_many_comments(e: CbError, repo: &str, since: Option<i64>) -> CbError {
    let CbError::Network(BackendError::PageLimit(_)) = e else {
        return e;
    };
    let (feed, limit) = (FEED_MAX_PAGES * 100, MAX_PAGES * 100);
    CbError::usage(match since {
        None => format!(
            "{repo} has more than {feed} comments, and retro without --since reads them all. Pass --since, for example `crewboard retro --since 30d`"
        ),
        Some(t) => format!(
            "more than {feed} comments of {repo} changed since {}, or one ticket has more than {limit} comments. Pass a later --since",
            format_ts(t)
        ),
    })
}

/// The comments of the tickets, by issue. Without `since`: the whole feed of every repo. With
/// `since`: every issue with a crew message that changed since then, read in full.
fn read_comments(ctx: &Ctx, since: Option<i64>) -> CbResult<BTreeMap<TicketRef, Vec<Comment>>> {
    // the editors of an edited maintainer comment are read; retro counts the group, no name
    let owner = &ctx.cfg.maintainers().named_set();
    let mut by: BTreeMap<TicketRef, Vec<Comment>> = BTreeMap::new();
    for repo in &ctx.cfg.repos {
        let feed = feed::feed_since(ctx.client(), repo, since.unwrap_or(0), None, owner)
            .map_err(|e| too_many_comments(e, repo, since))?;
        if since.is_none() {
            for c in feed.comments {
                by.entry(TicketRef::new(repo.as_str(), c.issue))
                    .or_default()
                    .push(c);
            }
            continue;
        }
        let mut touched: Vec<u64> = feed
            .comments
            .iter()
            .filter(|c| c.body.starts_with(CREW_PREFIX))
            .map(|c| c.issue)
            .collect();
        touched.sort_unstable();
        touched.dedup();
        for issue in touched {
            let (comments, _) = feed::issue_comments(ctx.client(), repo, issue, None, owner)
                .map_err(|e| too_many_comments(e, repo, since))?;
            by.insert(TicketRef::new(repo.as_str(), issue), comments);
        }
    }
    // a registry issue holds joins and owner reports, no ticket
    by.retain(|t, _| !ctx.cfg.is_registry(&t.repo, t.issue));
    Ok(by)
}

/// The counted messages of one issue: the verified messages and the messages that fail only
/// the replay window, in comment order. `None` with `since` when no agent message of the issue
/// was created at or after that time.
fn ticket_log(
    ctx: &Ctx,
    trust: &Trust,
    ticket: TicketRef,
    comments: &[Comment],
    since: Option<i64>,
) -> Option<TicketLog> {
    let mut msgs = verified_messages(comments, &ctx.cfg, trust);
    let late = out_of_window_messages(comments, &ctx.cfg, trust);
    let outside_window = late.len();
    msgs.extend(late);
    msgs.sort_by_key(|m| m.comment_id);
    if let Some(t) = since
        && !msgs
            .iter()
            .any(|m| m.sender != Sender::Owner && m.created >= t)
    {
        return None;
    }
    Some(TicketLog {
        ticket,
        urls: comments.iter().map(|c| (c.id, c.url.clone())).collect(),
        msgs,
        outside_window,
    })
}

/// The most pages of commits that `retro` reads of one repo (100 commits each).
pub const REVERT_PAGES: usize = 10;

/// The names of the repos of the initiative: the repos of the config, and each former name of
/// the main repo (`former_repos` of AUTHORITY.md) with the name of the main repo. A close note
/// that was signed under a former name names its PR under that name.
fn repo_names(ctx: &Ctx) -> RepoNames {
    RepoNames {
        repos: ctx.cfg.repos.clone(),
        former: ctx
            .cfg
            .former_repos
            .iter()
            .map(|f| (f.name.clone(), ctx.main_repo().to_string()))
            .collect(),
    }
}

/// The short cause of a failed read, for the report.
fn fault_of(e: &BackendError) -> ReadFault {
    ReadFault::Failed(match e {
        BackendError::Http { status, .. } => format!("HTTP {status}"),
        BackendError::Auth(_) => "HTTP 401".to_string(),
        BackendError::Network(_) => "no connection".to_string(),
        _ => "bad answer".to_string(),
    })
}

/// The commits of the default branch of the repo of `w`, from `w.since` on. A list of more than
/// [`REVERT_PAGES`] pages is cut: no part of it counts.
fn read_window(ctx: &Ctx, w: &Window) -> Result<Vec<BaseCommit>, ReadFault> {
    let list = ctx
        .client()
        .commits_since(&w.repo, &format_ts(w.since), REVERT_PAGES)
        .map_err(|e| fault_of(&e))?;
    if list.truncated {
        return Err(ReadFault::Cut);
    }
    let bad = || ReadFault::Failed("bad answer".to_string());
    list.items
        .into_iter()
        .map(|c| {
            Some(BaseCommit {
                sha: c.sha,
                at: parse_ts(&c.date)?,
                message: c.message,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)
}

/// The start of a UTC day `YYYY-MM-DD` (checked by the parse of AUTHORITY.md), Unix seconds.
fn day_start(day: &str) -> Option<i64> {
    parse_ts(&format!("{day}T00:00:00Z"))
}

/// Has the front matter of `text` a line `rules:`? Only the lines between the first `---` and
/// the next one count: the free text below may name the key.
fn front_matter_has_rules(text: &str) -> bool {
    let mut lines = text.lines();
    lines.next().map(str::trim) == Some("---")
        && lines
            .take_while(|l| l.trim() != "---")
            .any(|l| l.starts_with("rules:"))
}

/// `rules:` of the AUTHORITY.md text that the context read when it loaded: no new request.
/// The section without its rows, the entries, and `owner_wait_days` (the default without a
/// file or without the key; `None` when the file is not read or is refused).
fn rule_defs(ctx: &Ctx) -> (Rules, Vec<RuleDef>, Option<u32>) {
    let file = &ctx.cfg.authority;
    let default_wait = Some(crate::authority::DEFAULT_OWNER_WAIT_DAYS);
    let unread = |reason: String, shown: bool| {
        (
            Rules {
                unread: Some(reason),
                unread_shown: shown,
                rows: Vec::new(),
            },
            Vec::new(),
            None,
        )
    };
    let text = match ctx.authority_text_cached() {
        Some(Some(t)) => t,
        // no file: no rule
        Some(None) => return (Rules::default(), Vec::new(), default_wait),
        None => return unread(format!("the read of {file} failed"), false),
    };
    let (entries, wait) = match crate::authority::parse(&text) {
        Ok(a) => a.map_or((Vec::new(), default_wait), |a| {
            (a.rules, Some(a.owner_wait_days))
        }),
        Err(r) => {
            // the refusal text quotes the file: name only the rule id
            let has_rules = front_matter_has_rules(&text);
            return unread(
                format!(
                    "the front matter of {file} is refused ({}); `crewboard start` names the cause",
                    r.rule
                ),
                has_rules,
            );
        }
    };
    let defs = entries
        .into_iter()
        .filter_map(|e| {
            Some(RuleDef {
                since: day_start(&e.since)?,
                review: day_start(&e.review)?,
                tag: e.tag,
                evidence: e.evidence,
                retire_when: e.retire_when,
                rule: e.rule,
            })
        })
        .collect();
    (Rules::default(), defs, wait)
}

/// How `retro` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
    /// Only the YAML of the drafts of `rules:` (`--draft-rules`).
    DraftRules,
}

pub fn run(g: &Global, format: Format, since: Option<&str>) -> CbResult<Out> {
    // a bad `--since` is a usage error, before any read
    let now = now_epoch();
    let since = since.map(|s| parse_since(s, now)).transpose()?;
    let ctx = open(g)?;
    let world = load_world(&ctx, &[], &mut StateCache::default())?;
    let logs: Vec<TicketLog> = read_comments(&ctx, since)?
        .into_iter()
        .filter_map(|(ticket, comments)| ticket_log(&ctx, &world.trust, ticket, &comments, since))
        .collect();
    let (folded, names) = (fold(&logs), repo_names(&ctx));
    // soft: a repo whose commits cannot be read is named in the report
    let lists: Vec<RepoCommits> = folded
        .windows(&names)
        .iter()
        .map(|w| RepoCommits {
            repo: w.repo.clone(),
            commits: read_window(&ctx, w),
        })
        .collect();
    let mut report = folded.report(&names, &lists);
    let (mut rules, defs, owner_wait_days) = rule_defs(&ctx);
    rules.rows = folded.rules(&defs, since, now);
    report.rules = rules;
    report.suggestions = suggestions(
        &report,
        &SuggestInput {
            main_repo: ctx.main_repo(),
            owner_wait_days,
            today: day_of(now),
            review_day: day_of(now + RULE_REVIEW_DAYS * 86400),
            is_rule_tag: crate::authority::is_rule_tag,
        },
    );
    let view = View {
        initiative: &ctx.cfg.initiative,
        main_repo: ctx.main_repo(),
        since,
    };
    Ok(match format {
        Format::Text => Out {
            empty: report.tickets == 0,
            text: render(&view, &report),
            note: None,
        },
        Format::Json => Out {
            empty: report.tickets == 0,
            text: render_json(&view, &report).to_string() + "\n",
            note: None,
        },
        // no draft is no error: exit 0 with no output
        Format::DraftRules => Out {
            empty: false,
            text: draft_rules(&report.suggestions),
            note: draft_note(&report.rules),
        },
    })
}

/// What the output needs besides the report.
pub struct View<'a> {
    pub initiative: &'a str,
    /// A ticket of this repo prints as `#n`, any other as `owner/repo#n`.
    pub main_repo: &'a str,
    pub since: Option<i64>,
}

impl View<'_> {
    fn ticket(&self, t: &TicketRef) -> String {
        if crate::base::same_repo(&t.repo, self.main_repo) {
            format!("#{}", t.issue)
        } else {
            t.to_string()
        }
    }
}

/// Seconds as hours with one decimal.
fn hours(s: i64) -> f64 {
    (s as f64 / 360.0).round() / 10.0
}

fn percent(part: usize, of: usize) -> String {
    (part * 100 + of / 2)
        .checked_div(of)
        .map_or(String::new(), |p| format!(" ({p}%)"))
}

/// How many events of one list the text prints. `--json` lists all.
pub const TEXT_EVENTS: usize = 5;

/// One line per event: the ticket and the URL of the comment. Never the agent. The text shows
/// the latest [`TEXT_EVENTS`] events of a list, the latest first, and then how many it left out.
fn event_lines(v: &View, events: &[Event]) -> String {
    let mut latest: Vec<&Event> = events.iter().collect();
    latest.sort_by_key(|e| std::cmp::Reverse((e.at, e.comment_id)));
    first_event_lines(v, &latest, events.len())
}

/// [`event_lines`] in the given order: the first [`TEXT_EVENTS`] of `events`, then how many it
/// left out. A suggestion orders its own events (the longest wait first, for example).
fn first_event_lines(v: &View, events: &[&Event], total: usize) -> String {
    let mut s: String = events
        .iter()
        .take(TEXT_EVENTS)
        .map(|e| format!("    {} {}\n", v.ticket(&e.ticket), e.url))
        .collect();
    if let Some(more) = total.checked_sub(TEXT_EVENTS).filter(|n| *n > 0) {
        s.push_str(&format!("    ... and {more} more (--json lists all)\n"));
    }
    s
}

fn spread_text(s: Option<Spread>) -> String {
    match s {
        Some(s) => format!(
            "median {:.1} h, p90 {:.1} h ({} ticket(s))",
            hours(s.median_s),
            hours(s.p90_s),
            s.tickets
        ),
        None => "no ticket".to_string(),
    }
}

fn since_text(v: &View) -> String {
    v.since.map_or(String::new(), |t| {
        format!(
            "Since {}: the tickets with a signed message since then, each with its whole log.\n",
            format_ts(t)
        )
    })
}

/// The line of the merged work without an assignment.
fn merged_unassigned_line(r: &Report) -> String {
    format!(
        "  merged work without an assignment (a drop note with a merged PR): {}\n",
        r.merged_unassigned.len()
    )
}

pub fn render(v: &View, r: &Report) -> String {
    if r.tickets == 0 {
        let mut s = format!(
            "retro of initiative {}: no ticket with a signed assignment\n{}",
            v.initiative,
            since_text(v)
        );
        // the one number that needs no assignment
        if !r.merged_unassigned.is_empty() {
            s.push_str(&merged_unassigned_line(r));
        }
        return s;
    }
    let mut s = format!(
        "retro of initiative {}: {} ticket(s), {} signed message(s), {} to {}\nSource: verified signed messages only. The report counts classes and ranks no agent.\n{}",
        v.initiative,
        r.tickets,
        r.messages,
        r.first.map_or("?".to_string(), format_ts),
        r.last.map_or("?".to_string(), format_ts),
        since_text(v)
    );
    if r.outside_window > 0 {
        s.push_str(&format!(
            "{} message(s) with a signed time outside the replay window count too (docs/design/spec/retro.md#what-counts).\n",
            r.outside_window
        ));
    }
    s.push_str(&format!(
        "\nVolume\n  tickets with an assignment: {}\n  delivered tickets (at least one done): {}\n{}",
        r.tickets,
        r.delivered,
        merged_unassigned_line(r)
    ));
    render_expected(v, r, &mut s);
    let y = &r.verify;
    // the second figure only when an accepted fail exists
    let first_accepted = if y.fails == y.rework_fails {
        String::new()
    } else {
        format!(
            "; {} of {}{} when a fail that is {} counts as a pass",
            y.first_pass_or_accepted,
            y.verified,
            percent(y.first_pass_or_accepted, y.verified),
            crate::retro::ACCEPTED_AFTER_HEAD_MOVED
        )
    };
    s.push_str(&format!(
        "\nVerify\n  tickets verified: {}\n  first verify passed: {} of {}{}{first_accepted}\n  tickets with a verify fail: {} ({} without {a})\n  verify fails: {} ({} without {a})\n",
        y.verified,
        y.first_pass,
        y.verified,
        percent(y.first_pass, y.verified),
        y.tickets_with_fail,
        y.rework_tickets,
        y.fails,
        y.rework_fails,
        a = crate::retro::ACCEPTED_AFTER_HEAD_MOVED,
    ));
    s.push_str(&format!(
        "  tickets that went back two times or more: {}\n",
        y.repeat_rework_tickets
    ));
    s.push_str(&format!(
        "  passes with checks that the tool ran (verify --run-check): {} of {}{}\n",
        y.tool_run_passes,
        y.passes,
        percent(y.tool_run_passes, y.passes)
    ));
    render_gates(r, &mut s);
    s.push_str("\nVerify fails by class (a fail with failures of two classes is in both)\n");
    if r.classes.is_empty() {
        s.push_str("  none\n");
    }
    for c in &r.classes {
        s.push_str(&format!("  {}: {}\n", c.class, c.events.len()));
        s.push_str(&event_lines(v, &c.events));
    }
    render_tags(r, v, &mut s);
    render_rules(r, &mut s);
    render_never_failed(r, v, &mut s);
    s.push_str("\nRounds (the tickets with the most verify fails)\n");
    if r.rounds.is_empty() {
        s.push_str("  none\n");
    }
    for x in &r.rounds {
        s.push_str(&format!(
            "  {}: {} fail(s) {}\n",
            v.ticket(&x.ticket),
            x.fails,
            x.latest.url
        ));
    }
    render_andon(v, r, &mut s);
    s.push_str(
        "\nRefusals mentioned (rule ids in question, blocked and report messages of dev agents)\n",
    );
    if r.refusals.is_empty() {
        s.push_str("  none\n");
    }
    for x in &r.refusals {
        s.push_str(&format!("  {}: {}\n", x.rule, x.events.len()));
        s.push_str(&event_lines(v, &x.events));
    }
    render_flow(r, &mut s);
    render_outcome(v, r, &mut s);
    render_review_modes(r, &mut s);
    render_suggestions(v, r, &mut s);
    s
}

/// A number of a suggestion in the text: a count, or hours with one decimal.
fn num_text(n: Num) -> String {
    match n {
        Num::Count(c) => c.to_string(),
        Num::Seconds(s) => format!("{:.1} h", hours(s)),
    }
}

/// `name value, ...` for the text: `_` is a space, and the unit `_h` follows the value.
fn nums_text(nums: &[(&str, Num)]) -> String {
    nums.iter()
        .map(|(k, n)| {
            format!(
                "{} {}",
                k.strip_suffix("_h").unwrap_or(k).replace('_', " "),
                num_text(*n)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The section "Suggestions", always the last one: at most [`SUGGESTIONS_IN_TEXT`] suggestions,
/// the most evidence first. Each one names its kind, its subject, its counts and the threshold
/// that fired, what it suggests, and its events as tickets and URLs. Never an agent, never note
/// text.
fn render_suggestions(v: &View, r: &Report, s: &mut String) {
    s.push_str("\nSuggestions (fixed thresholds over the counts above, see docs/design/spec/retro.md#suggestions; the owner decides, retro changes nothing)\n");
    if r.suggestions.is_empty() {
        s.push_str("  none\n");
    }
    for x in r.suggestions.iter().take(SUGGESTIONS_IN_TEXT) {
        let reasons = if x.reasons.is_empty() {
            String::new()
        } else {
            format!(" ({})", x.reasons.join("; "))
        };
        let cut = if x.cut {
            "; a window is cut at the start of the read (--since)"
        } else {
            ""
        };
        s.push_str(&format!(
            "  {} {}{reasons}: {} (threshold: {}){cut}\n    {}\n",
            x.kind.word(),
            x.subject,
            nums_text(&x.counts),
            nums_text(&x.threshold),
            x.kind.advice()
        ));
        let events: Vec<&Event> = x.events.iter().collect();
        s.push_str(&first_event_lines(v, &events, events.len()));
    }
    if let Some(more) = r
        .suggestions
        .len()
        .checked_sub(SUGGESTIONS_IN_TEXT)
        .filter(|n| *n > 0)
    {
        s.push_str(&format!("  ... and {more} more (--json lists all)\n"));
    }
}

/// The YAML of the drafts of `rules:` (`--draft-rules`): one entry per `rule-candidate`, in the
/// order of the suggestions. Empty when there is none. The owner pastes it into the front
/// matter of AUTHORITY.md in a PR, and writes the rule.
pub fn draft_rules(list: &[Suggestion]) -> String {
    let drafts: Vec<_> = list.iter().filter_map(|x| x.draft.as_ref()).collect();
    if drafts.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "# paste the entries under rules: in AUTHORITY.md; at most {} rules\nrules:\n",
        crate::authority::MAX_RULES
    );
    for d in drafts {
        s.push_str(&format!(
            "  - tag: {}\n    since: {}  # the day of the report: write the day of the merge\n    review: {}  # since + {RULE_REVIEW_DAYS} days\n    evidence: \"{}\"\n    retire_when: \"{}\"\n    rule: \"{}\"\n",
            d.tag, d.since, d.review, d.evidence, d.retire_when, d.rule
        ));
    }
    s
}

/// The stderr line of `--draft-rules` when `rules:` was not read: no draft is made then, so an
/// empty output must not look like "no candidate". `None` when `rules:` was read.
pub fn draft_note(rules: &Rules) -> Option<String> {
    rules.unread.as_ref().map(|why| {
        format!(
            "retro --draft-rules: rules: of AUTHORITY.md was not read ({why}), so no rule candidate is drafted"
        )
    })
}

/// An event of a suggestion in the JSON: the ticket and the comment, never the sender.
fn suggestion_event_json(e: &Event) -> Value {
    json!({"ticket": e.ticket.to_string(), "issue": e.ticket.issue, "url": e.url,
           "at": format_ts(e.at)})
}

/// `name: value` pairs as a JSON object; a duration in hours with one decimal.
fn nums_json(nums: &[(&str, Num)]) -> Value {
    Value::Object(
        nums.iter()
            .map(|(k, n)| {
                let v = match n {
                    Num::Count(c) => json!(c),
                    Num::Seconds(s) => json!(hours(*s)),
                };
                ((*k).to_string(), v)
            })
            .collect(),
    )
}

/// `report.suggestions` of the JSON: every suggestion, in the order of the text (the text
/// prints the first `in_text`).
fn suggestions_json(r: &Report) -> Value {
    json!({
        "in_text": SUGGESTIONS_IN_TEXT,
        "rows": r.suggestions.iter().map(|x| {
            let mut row = json!({
                "kind": x.kind.word(), "subject": x.subject,
                "threshold": nums_json(&x.threshold), "counts": nums_json(&x.counts),
                "reasons": x.reasons, "cut": x.cut, "advice": x.kind.advice(),
                "events": x.events.iter().map(suggestion_event_json).collect::<Vec<_>>(),
            });
            if let Some(d) = &x.draft {
                row["draft"] = json!({"tag": d.tag, "since": d.since, "review": d.review,
                    "evidence": d.evidence, "retire_when": d.retire_when, "rule": d.rule});
            }
            row
        }).collect::<Vec<_>>(),
    })
}

/// The section "Expected and received": each step against the step before it. A gap on a
/// ticket that has not ended is listed with the message that waits; a gap on a ticket that
/// ended is only counted.
fn render_expected(v: &View, r: &Report, s: &mut String) {
    let x = &r.expected;
    s.push_str("\nExpected and received (each step against the step before it; a gap on an open ticket is listed with the message that waits)\n");
    for (name, of, row) in [
        ("done", "assigned ticket(s)", &x.done),
        ("verify result", "done(s)", &x.verify),
        (
            "merge",
            "ticket(s) whose latest verify result is a pass",
            &x.merge,
        ),
    ] {
        s.push_str(&format!(
            "  {name}: {} of {} {of}{}; missing {}, on an open ticket {}\n",
            row.received,
            row.expected,
            percent(row.received, row.expected),
            row.missing(),
            row.waiting.len()
        ));
        s.push_str(&event_lines(v, &row.waiting));
    }
}

/// What a review mode means, for the text.
fn mode_text(m: ReviewMode) -> &'static str {
    match m {
        ReviewMode::Tool => "the tool ran the checks",
        ReviewMode::Ci => "the tick, Gate `ci`: CI alone decided",
        ReviewMode::Model => "the unattended coordinator, stamped",
        ReviewMode::Attended => "an attended coordinator: a person or an interactive model session",
    }
}

/// The section "Review modes": how each verify result was judged, and whether the merged work
/// of each mode stayed. Left out when the period has no verify result.
fn render_review_modes(r: &Report, s: &mut String) {
    let m = &r.review_modes;
    if m.rows.is_empty() {
        return;
    }
    s.push_str("\nReview modes (verify results by how they were judged; a merged ticket under the mode of its pass)\n");
    let merged = |merged: usize, came_back: usize, reverted: usize| {
        format!(
            "merged {merged}, came back {came_back} of {merged}{}, reverted {reverted}",
            percent(came_back, merged)
        )
    };
    for x in &m.rows {
        s.push_str(&format!(
            "  {} ({}): {} pass(es), {} fail(s); {}\n",
            x.mode.word(),
            mode_text(x.mode),
            x.passes,
            x.fails,
            merged(x.merged, x.came_back, x.reverted)
        ));
    }
    s.push_str(&format!(
        "  merged without a pass: {}\n",
        merged(
            m.merged_without_pass,
            m.without_pass_came_back,
            m.without_pass_reverted
        )
    ));
    if m.reverted_later_merge > 0 {
        s.push_str(&format!(
            "  reverted after a later merge (under no mode): {}\n",
            m.reverted_later_merge
        ));
    }
    let y = &r.outcome.reverted;
    if !y.read() || y.outside > 0 {
        s.push_str("  reverted counts only the repos whose commits were read (see Outcome)\n");
    }
}

/// The section "Repeated faults": the review fails by the tag of their note. A tag with
/// [`crate::retro::REPEATED_FROM`] fails or more is a candidate for a rule of the owner.
fn render_tags(r: &Report, v: &View, s: &mut String) {
    let t = &r.tags;
    if t.rows.is_empty() && t.untagged == 0 {
        return;
    }
    s.push_str(&format!(
        "\nRepeated faults (review fails by the tag of their note; {} or more of one tag is a candidate for a rule, see docs/guides/lessons.md)\n",
        crate::retro::REPEATED_FROM
    ));
    let repeated: Vec<_> = t
        .rows
        .iter()
        .filter(|x| x.events.len() >= crate::retro::REPEATED_FROM)
        .collect();
    if repeated.is_empty() {
        s.push_str("  none\n");
    }
    for x in repeated {
        s.push_str(&format!("  {}: {}\n", x.tag, x.events.len()));
        s.push_str(&event_lines(v, &x.events));
    }
    let below: Vec<String> = t
        .rows
        .iter()
        .filter(|x| x.events.len() < crate::retro::REPEATED_FROM)
        .map(|x| format!("{} {}", x.tag, x.events.len()))
        .collect();
    if !below.is_empty() {
        s.push_str(&format!(
            "  below {}: {}\n",
            crate::retro::REPEATED_FROM,
            below.join(", ")
        ));
    }
    if t.untagged > 0 {
        s.push_str(&format!(
            "  review fails without a tag: {} (the note of verify --fail starts with a tag in brackets, for example [formatter])\n",
            t.untagged
        ));
    }
}

/// `text`, at most `max` bytes: a longer text ends with `...` at a character boundary.
fn shortened(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub(3);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// The day of a time: `YYYY-MM-DD`.
fn day_of(t: i64) -> String {
    format_ts(t)[..10].to_string()
}

/// One window of a rule in the text: `before` or `after`.
fn rule_window_line(name: &str, w: &RuleWindow) -> String {
    if w.is_empty() {
        return format!("    {name}: no time in the read\n");
    }
    let to = if name == "after" {
        "now".to_string()
    } else {
        format_ts(w.to)
    };
    let cut = if w.cut {
        "; cut at the start of the read (--since)"
    } else {
        ""
    };
    format!(
        "    {name}: {} fail(s) in {} verified ticket(s), {} to {to}{cut}\n",
        w.fails.len(),
        w.verified,
        format_ts(w.from)
    )
}

/// The section "Rules": for each rule of AUTHORITY.md, the review fails of its tag that are
/// rework before and after the rule, the review date, and the owner text as quoted data. Left
/// out when `rules:` has no entry; when `rules:` was not read, one line says why, but only when
/// the file has a line `rules:`.
fn render_rules(r: &Report, s: &mut String) {
    let x = &r.rules;
    let unread = x.unread.as_ref().filter(|_| x.unread_shown);
    if x.rows.is_empty() && unread.is_none() {
        return;
    }
    s.push_str("\nRules (rules: of AUTHORITY.md, information only: crewboard enforces nothing from it; the review fails of each tag that are rework, before and after the day of the rule)\n");
    if let Some(why) = unread {
        s.push_str(&format!("  not read: {why}\n"));
        return;
    }
    s.push_str(&format!("  {}\n", crate::base::quoted::DATA_NOTE));
    let max = crate::authority::MAX_RULE_TEXT;
    for row in &x.rows {
        let d = &row.def;
        let due = if row.review_due { ", review due" } else { "" };
        s.push_str(&format!(
            "  {}: since {}, review {}{due}\n",
            d.tag,
            day_of(d.since),
            day_of(d.review)
        ));
        if !row.started {
            s.push_str("    not in effect yet\n");
        } else {
            s.push_str(&rule_window_line("before", &row.before));
            s.push_str(&rule_window_line("after", &row.after));
        }
        for (label, text) in [
            ("rule", &d.rule),
            ("retire when", &d.retire_when),
            ("evidence", &d.evidence),
        ] {
            s.push_str(&crate::base::quoted::line(&format!(
                "{label}: {}",
                shortened(text, max)
            )));
        }
    }
}

/// The section "Checks that never failed": the checks of the tool with runs on
/// [`crate::retro::NEVER_FAILED_FROM`] commits or more and not one red result. Like "Repeated
/// faults", it is left out when it has nothing to count (no signed line of a check run). With
/// runs but no such check it says `none`, as the sections Rounds and Refusals do, and gives the
/// reason in brackets: no line named a check, or no check met the rule.
fn render_never_failed(r: &Report, v: &View, s: &mut String) {
    let c = &r.checks;
    if c.rows.is_empty() && c.unnamed == 0 {
        return;
    }
    let from = crate::retro::NEVER_FAILED_FROM;
    s.push_str(&format!(
        "\nChecks that never failed (checks of the tool with runs on {from} or more commits, no failed run and no red proof; --must-fail-at proves that a check can fail)\n"
    ));
    let mut any = false;
    for x in c.never_failed() {
        any = true;
        let repo = if x.repo.eq_ignore_ascii_case(v.main_repo) {
            String::new()
        } else {
            format!(" in {}", x.repo)
        };
        s.push_str(&format!(
            "  {}{repo}: {} commit(s) {}\n",
            x.name, x.commits, x.latest.url
        ));
    }
    if !any && c.rows.is_empty() {
        s.push_str("  none (no line of the tool named a check)\n");
    } else if !any {
        s.push_str(&format!(
            "  none (every check failed at least once, has a red proof, or ran on fewer than {from} commits)\n"
        ));
    }
    for x in c.rows.iter().filter(|x| x.flaky > 0) {
        let repo = if x.repo.eq_ignore_ascii_case(v.main_repo) {
            String::new()
        } else {
            format!(" in {}", x.repo)
        };
        s.push_str(&format!(
            "  flaky: {}{repo} passed and then failed on {} commit(s) (check_passes; fault tag flaky-check) {}\n",
            x.name, x.flaky, x.latest.url
        ));
    }
    if c.unnamed > 0 {
        s.push_str(&format!(
            "  lines of the tool that name only the count of their checks: {} (they count for no check)\n",
            c.unnamed
        ));
    }
}

/// The section "Gates": how much of the work CI alone can decide.
fn render_gates(r: &Report, s: &mut String) {
    let g = &r.gates;
    s.push_str(&format!(
        "\nGates (the signed gate line of the assignment)\n  Gate `ci` (CI alone decides; the headless coordinator can verify and merge): {} of {}{}\n",
        g.ci_only.tickets,
        r.tickets,
        percent(g.ci_only.tickets, r.tickets)
    ));
    let mut row = |name: &str, x: &crate::retro::GateRow| {
        if x.tickets > 0 {
            s.push_str(&format!(
                "  {name}: {} ticket(s), first verify passed {} of {}{}\n",
                x.tickets,
                x.first_pass,
                x.verified,
                percent(x.first_pass, x.verified)
            ));
        }
    };
    row("Gate `ci`", &g.ci_only);
    row(
        "Gate `checks: ...` (the tool runs them; the headless coordinator can verify)",
        &g.checks,
    );
    row("another Gate", &g.other);
    row("no signed gate line", &g.unsigned);
}

fn render_andon(v: &View, r: &Report, s: &mut String) {
    let a = &r.andon;
    s.push_str(&format!(
        "\nAndon\n  questions to the owner: {}\n  round-limit stops: {}\n  questions to the coordinator: {}\n  questions to another agent: {}\n  blocked: {}\n  parked: {}\n  questions to the owner still open: {}\n",
        a.questions_owner.len(),
        a.round_limit_stops.len(),
        a.questions_coordinator.len(),
        a.questions_other.len(),
        a.blocked.len(),
        a.parked.len(),
        a.open_questions.len()
    ));
    s.push_str(&event_lines(v, &a.open_questions));
}

fn render_flow(r: &Report, s: &mut String) {
    let f = &r.flow;
    let closes = if f.closes.is_empty() {
        "none".to_string()
    } else {
        f.closes
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    s.push_str(&format!(
        "\nFlow\n  reassigned tickets: {}\n  dropped tickets: {}\n  dropped with a merged PR: {}\n  closes: {closes}\n  late notes: {}\n  assignment to first done: {}\n  first done to close: {}\n",
        f.reassigned_tickets,
        f.dropped.len(),
        f.dropped_merged.len(),
        f.late_notes.len(),
        spread_text(f.assign_to_done),
        spread_text(f.done_to_close)
    ));
}

/// The section "Outcome": whether merged work stayed, and how much the owner had to do.
fn render_outcome(v: &View, r: &Report, s: &mut String) {
    let o = &r.outcome;
    s.push_str(&format!(
        "\nOutcome\n  merged tickets: {}\n  came back after the merge: {} of {}{}\n",
        o.merged,
        o.came_back.len(),
        o.merged,
        percent(o.came_back.len(), o.merged)
    ));
    s.push_str(&event_lines(v, &o.came_back));
    let y = &o.reverted;
    let closes: Vec<Event> = y.reverts.iter().map(|x| x.close.clone()).collect();
    let outside = if y.outside == 0 {
        String::new()
    } else {
        format!("; {} in a repo outside the crew, not looked up", y.outside)
    };
    s.push_str(&format!(
        "  reverted on the default branch: {} of {}{} (the merged tickets with a known PR or merge commit){outside}\n",
        closes.len(),
        y.known,
        percent(closes.len(), y.known)
    ));
    s.push_str(&event_lines(v, &closes));
    for u in &y.unread {
        s.push_str(&format!(
            "  reverts not read in {}: {}\n",
            u.repo,
            match &u.fault {
                ReadFault::Cut => format!(
                    "{} since {}; a later --since may shorten it",
                    unread_reason(u),
                    format_ts(u.since)
                ),
                ReadFault::Failed(_) => format!(
                    "{}; the commits since {} were asked for",
                    unread_reason(u),
                    format_ts(u.since)
                ),
            }
        ));
    }
    let comments = o.owner_comments.map_or(String::new(), |c| {
        format!(
            "; comments on such a ticket: median {}, p90 {}",
            c.median_s, c.p90_s
        )
    });
    s.push_str(&format!(
        "  tickets with an owner comment: {} of {}{}{comments}\n",
        o.owner_touched,
        r.tickets,
        percent(o.owner_touched, r.tickets)
    ));
    let wait = o
        .owner_wait
        .map_or("no answered question".to_string(), |w| {
            format!(
                "median {:.1} h, p90 {:.1} h ({} question(s))",
                hours(w.median_s),
                hours(w.p90_s),
                w.tickets
            )
        });
    s.push_str(&format!(
        "  wait for the answer to a question to the owner: {wait}\n"
    ));
    render_origins(v, r, s);
}

/// The lines of the origin links in "Outcome": the tickets that repair another ticket, and the
/// tickets that were found during other work (spec/retro#outcome).
fn render_origins(v: &View, r: &Report, s: &mut String) {
    let o = &r.outcome.origins;
    let unknown = match o.repairs_unknown() {
        0 => String::new(),
        n => format!("; {n} repair a ticket that is not in the report"),
    };
    s.push_str(&format!(
        "  tickets that repair another ticket: {} of {}{}; {} repair a merged ticket{unknown}\n",
        o.repairs.len(),
        r.tickets,
        percent(o.repairs.len(), r.tickets),
        o.repairs_merged()
    ));
    s.push_str(&origin_lines(v, &o.repairs, "repairs"));
    s.push_str(&format!(
        "  tickets found during other work: {} of {}{}\n",
        o.found_during.len(),
        r.tickets,
        percent(o.found_during.len(), r.tickets)
    ));
    s.push_str(&origin_lines(v, &o.found_during, "found during"));
}

/// [`event_lines`] for the origin links: each line names the ticket, its origin and the URL of
/// the assignment that signs it.
fn origin_lines(v: &View, links: &[OriginLink], word: &str) -> String {
    let mut latest: Vec<&OriginLink> = links.iter().collect();
    latest.sort_by_key(|l| std::cmp::Reverse((l.event.at, l.event.comment_id)));
    let mut s: String = latest
        .iter()
        .take(TEXT_EVENTS)
        .map(|l| {
            let merged = if l.merged == Some(true) {
                " (merged)"
            } else {
                ""
            };
            format!(
                "    {} {word} {}{merged} {}\n",
                v.ticket(&l.event.ticket),
                v.ticket(&l.origin),
                l.event.url
            )
        })
        .collect();
    if let Some(more) = links.len().checked_sub(TEXT_EVENTS).filter(|n| *n > 0) {
        s.push_str(&format!("    ... and {more} more (--json lists all)\n"));
    }
    s
}

/// `report.outcome.origins` of the JSON: each event is the assignment that signs the line,
/// with the ticket that it names (`origin`) and, for a repair, whether that ticket is a merged
/// ticket of the report (`merged`, `null`: not in the report).
fn origins_json(r: &Report) -> Value {
    let o = &r.outcome.origins;
    let links = |ls: &[OriginLink], with_merged: bool| -> Vec<Value> {
        ls.iter()
            .map(|l| {
                let mut e = event_json(&l.event);
                e["origin"] = json!(l.origin.to_string());
                if with_merged {
                    e["merged"] = json!(l.merged);
                }
                e
            })
            .collect()
    };
    json!({
        "repairs": {
            "count": o.repairs.len(),
            "merged": o.repairs_merged(),
            "unknown": o.repairs_unknown(),
            "events": links(&o.repairs, true),
        },
        "found_during": {
            "count": o.found_during.len(),
            "events": links(&o.found_during, false),
        },
    })
}

/// Why the commits of a repo are not known, in words.
fn unread_reason(u: &Unread) -> String {
    match &u.fault {
        ReadFault::Cut => format!("more than {} commits", REVERT_PAGES * 100),
        ReadFault::Failed(cause) => format!("the read failed ({cause})"),
    }
}

/// `report.outcome` of the JSON. An event of `reverted` is the close note, with the commit that
/// reverts the merge (`revert`).
fn outcome_json(r: &Report) -> Value {
    let o = &r.outcome;
    let reverts: Vec<Value> = o
        .reverted
        .reverts
        .iter()
        .map(|x| {
            let mut e = event_json(&x.close);
            e["revert"] = json!({"sha": x.sha, "at": format_ts(x.at)});
            e
        })
        .collect();
    json!({
        "merged": o.merged,
        "came_back": events_json(&o.came_back),
        "reverted": {
            "read": o.reverted.read(), "known": o.reverted.known,
            "outside": o.reverted.outside,
            "unread": o.reverted.unread.iter().map(|u| json!({
                "repo": u.repo, "reason": unread_reason(u), "since": format_ts(u.since)}))
                .collect::<Vec<_>>(),
            "count": reverts.len(), "events": reverts},
        "owner": {
            "touched": o.owner_touched,
            "comments": o.owner_comments.map_or(Value::Null, |c| json!({
                "tickets": c.tickets, "median": c.median_s, "p90": c.p90_s})),
            "wait": o.owner_wait.map_or(Value::Null, |w| json!({
                "questions": w.tickets, "median_h": hours(w.median_s), "p90_h": hours(w.p90_s)})),
        },
        "origins": origins_json(r),
    })
}

fn event_json(e: &Event) -> Value {
    json!({"ticket": e.ticket.to_string(), "issue": e.ticket.issue, "url": e.url,
           "at": format_ts(e.at), "from": e.from, "to": e.to})
}

/// A list of events with its count.
fn events_json(events: &[Event]) -> Value {
    json!({"count": events.len(), "events": events.iter().map(event_json).collect::<Vec<_>>()})
}

fn spread_json(s: Option<Spread>) -> Value {
    s.map_or(
        Value::Null,
        |s| json!({"tickets": s.tickets, "median_h": hours(s.median_s), "p90_h": hours(s.p90_s)}),
    )
}

/// The same data as [`render`]. Every listed event carries the URL of its comment and, only
/// here, the sender and the addressee.
fn gate_json(x: &crate::retro::GateRow) -> Value {
    json!({"tickets": x.tickets, "verified": x.verified, "first_pass": x.first_pass})
}

pub fn render_json(v: &View, r: &Report) -> Value {
    let (y, a, f) = (&r.verify, &r.andon, &r.flow);
    let rows = |class: &str, events: &[Event]| {
        let mut row = events_json(events);
        row["class"] = json!(class);
        row
    };
    json!({
        "initiative": v.initiative,
        "since": v.since.map(format_ts),
        "report": {
            "period": {"first": r.first.map(format_ts), "last": r.last.map(format_ts),
                       "messages": r.messages, "outside_window": r.outside_window},
            "tickets": r.tickets,
            "delivered": r.delivered,
            "expected_received": expected_json(r),
            "merged_unassigned": events_json(&r.merged_unassigned),
            "verify": {"verified": y.verified, "first_pass": y.first_pass,
                       "first_pass_or_accepted": y.first_pass_or_accepted,
                       "tickets_with_fail": y.tickets_with_fail, "fails": y.fails,
                       "rework_tickets": y.rework_tickets, "rework_fails": y.rework_fails,
                       "repeat_rework_tickets": y.repeat_rework_tickets,
                       "passes": y.passes, "tool_run_passes": y.tool_run_passes},
            "gates": {"ci_only": gate_json(&r.gates.ci_only),
                      "checks": gate_json(&r.gates.checks),
                      "other": gate_json(&r.gates.other),
                      "unsigned": gate_json(&r.gates.unsigned)},
            "classes": r.classes.iter().map(|c| rows(c.class, &c.events)).collect::<Vec<_>>(),
            "tags": {"untagged": r.tags.untagged,
                     "rows": r.tags.rows.iter().map(|x| rows(&x.tag, &x.events)).collect::<Vec<_>>()},
            "rounds": r.rounds.iter().map(|x| json!({
                "ticket": x.ticket.to_string(), "issue": x.ticket.issue, "fails": x.fails,
                "url": x.latest.url})).collect::<Vec<_>>(),
            "andon": {"questions_owner": events_json(&a.questions_owner),
                      "round_limit_stops": events_json(&a.round_limit_stops),
                      "questions_coordinator": events_json(&a.questions_coordinator),
                      "questions_other": events_json(&a.questions_other),
                      "blocked": events_json(&a.blocked),
                      "parked": events_json(&a.parked),
                      "open_questions": events_json(&a.open_questions)},
            "refusals": r.refusals.iter().map(|x| {
                let mut row = events_json(&x.events);
                row["rule"] = json!(x.rule);
                row
            }).collect::<Vec<_>>(),
            "flow": {"reassigned_tickets": f.reassigned_tickets,
                     "reassigns": events_json(&f.reassigns),
                     "dropped": events_json(&f.dropped),
                     "dropped_merged": events_json(&f.dropped_merged),
                     "closes": f.closes,
                     "late_notes": events_json(&f.late_notes),
                     "assign_to_done": spread_json(f.assign_to_done),
                     "done_to_close": spread_json(f.done_to_close)},
            "outcome": outcome_json(r),
            "checks": checks_json(r),
            "review_modes": review_modes_json(r),
            "rules": rules_json(r),
            "suggestions": suggestions_json(r),
        },
    })
}

/// `report.expected_received` of the JSON: for each step (`done`, `verify`, `merge`) the
/// expected and the received count, the gap (`missing`) and its part on open tickets with
/// every waiting message (`waiting`).
fn expected_json(r: &Report) -> Value {
    let x = &r.expected;
    let row = |row: &crate::retro::ExpectRow| {
        json!({"expected": row.expected, "received": row.received, "missing": row.missing(),
               "waiting": events_json(&row.waiting)})
    };
    json!({"done": row(&x.done), "verify": row(&x.verify), "merge": row(&x.merge)})
}

/// `report.review_modes` of the JSON: one row per mode, in the order of the text. Empty rows:
/// the period has no verify result. Whether every repo was read is `outcome.reverted.read`.
fn review_modes_json(r: &Report) -> Value {
    let m = &r.review_modes;
    json!({
        "rows": m.rows.iter().map(|x| json!({
            "mode": x.mode.word(), "passes": x.passes, "fails": x.fails, "merged": x.merged,
            "came_back": x.came_back, "reverted": x.reverted,
            "came_back_or_reverted": x.came_back_or_reverted})).collect::<Vec<_>>(),
        "without_pass": {"merged": m.merged_without_pass,
                         "came_back": m.without_pass_came_back,
                         "reverted": m.without_pass_reverted},
        "reverted_later_merge": m.reverted_later_merge,
    })
}

/// `report.rules` of the JSON: `read` (false: `unread` says why) and one row per rule, each with
/// its two windows. A window has its times, `cut`, the tickets with a verify result
/// (`verified_tickets`) and the fails of the tag with their events.
fn rules_json(r: &Report) -> Value {
    let x = &r.rules;
    let window = |w: &RuleWindow| {
        json!({"from": format_ts(w.from), "to": format_ts(w.to), "cut": w.cut,
               "empty": w.is_empty(), "verified_tickets": w.verified,
               "fails": events_json(&w.fails)})
    };
    let max = crate::authority::MAX_RULE_TEXT;
    json!({
        "read": x.unread.is_none(),
        "unread": x.unread,
        "rows": x.rows.iter().map(|row| {
            let d = &row.def;
            json!({"tag": d.tag, "since": day_of(d.since), "review": day_of(d.review),
                   "review_due": row.review_due, "started": row.started,
                   "rule": shortened(&d.rule, max),
                   "retire_when": shortened(&d.retire_when, max),
                   "evidence": shortened(&d.evidence, max),
                   "before": window(&row.before), "after": window(&row.after)})
        }).collect::<Vec<_>>(),
    })
}

/// `report.checks` of the JSON: every check of the tool with a run in a repo of the
/// initiative, each with its counts of commits and the latest message with a run (`latest`).
/// `never_failed` marks the rows of the section.
fn checks_json(r: &Report) -> Value {
    let c = &r.checks;
    json!({
        "never_failed_from": crate::retro::NEVER_FAILED_FROM,
        "unnamed": c.unnamed,
        "rows": c.rows.iter().map(|x| json!({
            "repo": x.repo, "check": x.name, "commits": x.commits, "failed": x.failed,
            "red": x.red, "flaky": x.flaky, "never_failed": x.never_failed(),
            "latest": event_json(&x.latest)})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retro::{
        Andon, CheckRow, CheckRuns, ClassRow, ExpectRow, ExpectedReceived, Flow, Outcome,
        RefusalRow, Revert, Reverted, Round, Unread, VerifyStats,
    };

    const VIEW: View = View {
        initiative: "t",
        main_repo: "a/b",
        since: None,
    };

    fn event(repo: &str, issue: u64, comment: u64) -> Event {
        Event {
            ticket: TicketRef::new(repo, issue),
            comment_id: comment,
            url: format!("https://github.com/{repo}/issues/{issue}#issuecomment-{comment}"),
            at: 3600,
            from: "agent-a@host-a".into(),
            to: "agent-b@host-b".into(),
        }
    }

    fn report() -> Report {
        Report {
            tickets: 4,
            delivered: 3,
            expected: ExpectedReceived {
                done: ExpectRow {
                    expected: 4,
                    received: 3,
                    waiting: vec![event("a/b", 10, 101)],
                },
                verify: ExpectRow {
                    expected: 4,
                    received: 3,
                    waiting: vec![],
                },
                merge: ExpectRow {
                    expected: 3,
                    received: 3,
                    waiting: vec![],
                },
            },
            messages: 40,
            outside_window: 0,
            first: Some(0),
            last: Some(86400),
            verify: VerifyStats {
                verified: 3,
                first_pass: 2,
                first_pass_or_accepted: 3,
                tickets_with_fail: 2,
                fails: 3,
                rework_tickets: 1,
                rework_fails: 2,
                repeat_rework_tickets: 1,
                passes: 3,
                tool_run_passes: 1,
            },
            gates: crate::retro::GateStats::default(),
            tags: crate::retro::Tags::default(),
            classes: vec![
                ClassRow {
                    class: "review",
                    events: vec![event("a/b", 7, 71), event("a/b", 7, 72)],
                },
                ClassRow {
                    class: crate::retro::ACCEPTED_AFTER_HEAD_MOVED,
                    events: vec![event("a/c", 2, 21)],
                },
            ],
            rounds: vec![Round {
                ticket: TicketRef::new("a/b", 7),
                fails: 2,
                latest: event("a/b", 7, 72),
            }],
            andon: Andon {
                questions_owner: vec![event("a/b", 8, 81)],
                round_limit_stops: vec![event("a/b", 8, 81)],
                open_questions: vec![event("a/b", 8, 81)],
                ..Andon::default()
            },
            refusals: vec![RefusalRow {
                rule: "done-needs-pr",
                events: vec![event("a/b", 7, 73)],
            }],
            flow: Flow {
                reassigned_tickets: 1,
                reassigns: vec![event("a/b", 9, 91)],
                closes: BTreeMap::from([("merged", 2), ("dropped", 1)]),
                dropped: vec![event("a/b", 9, 92)],
                dropped_merged: vec![event("a/b", 9, 92)],
                assign_to_done: Some(Spread {
                    tickets: 3,
                    median_s: 7560,
                    p90_s: 28440,
                }),
                ..Flow::default()
            },
            merged_unassigned: vec![event("a/b", 11, 111), event("a/b", 12, 121)],
            outcome: Outcome {
                merged: 3,
                came_back: vec![event("a/b", 7, 74)],
                reverted: Reverted {
                    known: 2,
                    reverts: vec![Revert {
                        close: event("a/c", 2, 22),
                        sha: "0123456789abcdef".into(),
                        at: 7200,
                    }],
                    ..Reverted::default()
                },
                owner_touched: 2,
                owner_comments: Some(Spread {
                    tickets: 2,
                    median_s: 1,
                    p90_s: 3,
                }),
                owner_wait: Some(Spread {
                    tickets: 3,
                    median_s: 7200,
                    p90_s: 18000,
                }),
                owner_waited: Vec::new(),
                origins: crate::retro::Origins {
                    repairs: vec![
                        crate::retro::OriginLink {
                            event: event("a/b", 13, 131),
                            origin: TicketRef::new("a/b", 7),
                            merged: Some(true),
                        },
                        crate::retro::OriginLink {
                            event: event("a/b", 14, 141),
                            origin: TicketRef::new("a/c", 1),
                            merged: None,
                        },
                    ],
                    found_during: vec![crate::retro::OriginLink {
                        event: event("a/b", 15, 151),
                        origin: TicketRef::new("a/b", 8),
                        merged: None,
                    }],
                },
            },
            checks: crate::retro::CheckRuns::default(),
            review_modes: crate::retro::ReviewModes::default(),
            rules: Rules::default(),
            groups: Vec::new(),
            suggestions: Vec::new(),
        }
    }

    fn check_row(repo: &str, name: &str, commits: usize, failed: usize, red: usize) -> CheckRow {
        CheckRow {
            repo: repo.into(),
            name: name.into(),
            commits,
            failed,
            red,
            flaky: 0,
            latest: event(repo, 5, commits as u64),
        }
    }

    #[test]
    fn the_checks_that_never_failed_are_listed_with_their_commits_and_the_section_hides_without_a_run()
     {
        // no signed line of a check run: no section
        let t = render(&VIEW, &report());
        assert!(!t.contains("Checks that never failed"), "{t}");
        let j = render_json(&VIEW, &report());
        assert_eq!(
            j["report"]["checks"],
            json!({"never_failed_from": 5, "unnamed": 0, "rows": []})
        );
        let with = Report {
            checks: CheckRuns {
                rows: vec![
                    check_row("a/b", "tests", 7, 0, 0),
                    check_row("a/c", "lint", 5, 0, 0),
                    check_row("a/b", "lint", 5, 1, 0),
                    check_row("a/b", "e2e", 4, 0, 0),
                ],
                unnamed: 2,
            },
            ..report()
        };
        let t = render(&VIEW, &with);
        assert!(
            t.contains("\nChecks that never failed (checks of the tool with runs on 5 or more commits, no failed run and no red proof; --must-fail-at proves that a check can fail)\n  tests: 7 commit(s) https://github.com/a/b/issues/5#issuecomment-7\n  lint in a/c: 5 commit(s) https://github.com/a/c/issues/5#issuecomment-5\n  lines of the tool that name only the count of their checks: 2 (they count for no check)\n\nRounds"),
            "{t}"
        );
        let rows = &render_json(&VIEW, &with)["report"]["checks"]["rows"];
        assert_eq!(rows.as_array().unwrap().len(), 4);
        assert_eq!(
            (&rows[0]["repo"], &rows[0]["check"], &rows[0]["commits"]),
            (&json!("a/b"), &json!("tests"), &json!(7))
        );
        assert_eq!(rows[0]["never_failed"], true);
        assert_eq!(
            (&rows[2]["failed"], &rows[2]["never_failed"]),
            (&json!(1), &json!(false))
        );
        assert_eq!(rows[3]["never_failed"], false);
        assert_eq!(rows[1]["latest"]["issue"], 5);
        // runs, but no check without a red result: one line says so
        let none = Report {
            checks: CheckRuns {
                rows: vec![check_row("a/b", "tests", 9, 0, 1)],
                unnamed: 0,
            },
            ..report()
        };
        assert!(
            render(&VIEW, &none).contains("proves that a check can fail)\n  none (every check failed at least once, has a red proof, or ran on fewer than 5 commits)\n\nRounds"),
        );
        // a flaky check gets a line of its own, after the rows of the rule
        let flaky = Report {
            checks: CheckRuns {
                rows: vec![CheckRow {
                    flaky: 2,
                    ..check_row("a/b", "tests", 9, 3, 0)
                }],
                unnamed: 0,
            },
            ..report()
        };
        let t = render(&VIEW, &flaky);
        assert!(
            t.contains("or ran on fewer than 5 commits)\n  flaky: tests passed and then failed on 2 commit(s) (check_passes; fault tag flaky-check) https://github.com/a/b/issues/5#issuecomment-9\n\nRounds"),
            "{t}"
        );
        assert_eq!(
            render_json(&VIEW, &flaky)["report"]["checks"]["rows"][0]["flaky"],
            2
        );
        // only lines that name no check: the line says that, not the rule
        let unnamed = Report {
            checks: CheckRuns {
                rows: vec![],
                unnamed: 3,
            },
            ..report()
        };
        assert!(
            render(&VIEW, &unnamed).contains("proves that a check can fail)\n  none (no line of the tool named a check)\n  lines of the tool that name only the count of their checks: 3 (they count for no check)\n\nRounds"),
        );
    }

    #[test]
    fn the_review_modes_print_one_row_per_mode_and_the_section_hides_without_a_verify_result() {
        use crate::retro::{ModeRow, ReviewModes};
        // no verify result: no section, and empty rows in the JSON
        let t = render(&VIEW, &report());
        assert!(!t.contains("Review modes"), "{t}");
        let j = render_json(&VIEW, &report());
        assert_eq!(j["report"]["review_modes"]["rows"], json!([]));
        let row = |mode, passes, fails, merged, came_back, reverted| ModeRow {
            mode,
            passes,
            fails,
            merged,
            came_back,
            reverted,
            came_back_or_reverted: came_back,
        };
        let with = Report {
            review_modes: ReviewModes {
                rows: vec![
                    row(ReviewMode::Tool, 3, 1, 2, 1, 0),
                    row(ReviewMode::Ci, 0, 0, 0, 0, 0),
                    row(ReviewMode::Model, 2, 0, 1, 0, 1),
                    row(ReviewMode::Attended, 1, 2, 0, 0, 0),
                ],
                merged_without_pass: 1,
                without_pass_came_back: 0,
                without_pass_reverted: 0,
                reverted_later_merge: 0,
            },
            ..report()
        };
        let t = render(&VIEW, &with);
        assert!(
            t.contains("\nReview modes (verify results by how they were judged; a merged ticket under the mode of its pass)\n  tool (the tool ran the checks): 3 pass(es), 1 fail(s); merged 2, came back 1 of 2 (50%), reverted 0\n  ci (the tick, Gate `ci`: CI alone decided): 0 pass(es), 0 fail(s); merged 0, came back 0 of 0, reverted 0\n  model (the unattended coordinator, stamped): 2 pass(es), 0 fail(s); merged 1, came back 0 of 1 (0%), reverted 1\n  attended (an attended coordinator: a person or an interactive model session): 1 pass(es), 2 fail(s); merged 0, came back 0 of 0, reverted 0\n  merged without a pass: merged 1, came back 0 of 1 (0%), reverted 0\n\nSuggestions ("),
            "{t}"
        );
        let m = &render_json(&VIEW, &with)["report"]["review_modes"];
        assert_eq!(
            m["rows"][0],
            json!({"mode": "tool", "passes": 3, "fails": 1, "merged": 2, "came_back": 1,
                   "reverted": 0, "came_back_or_reverted": 1})
        );
        assert_eq!(m["rows"][3]["mode"], "attended");
        assert_eq!(
            m["without_pass"],
            json!({"merged": 1, "came_back": 0, "reverted": 0})
        );
        // a repo whose commits were not read: the section says that "reverted" is short
        let unread = Report {
            outcome: Outcome {
                reverted: Reverted {
                    unread: vec![Unread {
                        repo: "a/b".into(),
                        fault: ReadFault::Cut,
                        since: 0,
                    }],
                    ..Reverted::default()
                },
                ..Outcome::default()
            },
            ..with
        };
        assert!(
            render(&VIEW, &unread).contains(
                "  reverted counts only the repos whose commits were read (see Outcome)\n\nSuggestions ("
            )
        );
        // a revert of a later merge: one line, only when it exists
        assert!(!render(&VIEW, &unread).contains("later merge"));
        let later = Report {
            review_modes: ReviewModes {
                reverted_later_merge: 1,
                ..unread.review_modes.clone()
            },
            ..unread
        };
        assert!(render(&VIEW, &later).contains(
            "  merged without a pass: merged 1, came back 0 of 1 (0%), reverted 0\n  reverted after a later merge (under no mode): 1\n  reverted counts only"
        ));
        assert_eq!(
            render_json(&VIEW, &later)["report"]["review_modes"]["reverted_later_merge"],
            1
        );
    }

    #[test]
    fn the_rules_print_both_windows_the_review_mark_and_the_owner_text_as_quoted_data() {
        use crate::retro::{RuleDef, RuleRow};
        let day = 86_400;
        let window = |from: i64, to: i64, cut: bool, fails: Vec<Event>, verified| RuleWindow {
            from,
            to,
            cut,
            fails,
            verified,
        };
        let def = |tag: &str, since: i64, review: i64| RuleDef {
            tag: tag.into(),
            since,
            review,
            evidence: "#41, #44, #47".into(),
            retire_when: "no formatter fail in 30 days".into(),
            rule: "checks: fmt in every Gate".into(),
        };
        // no rule: no section, and empty rows in the JSON
        let t = render(&VIEW, &report());
        assert!(!t.contains("\nRules ("), "{t}");
        assert_eq!(
            render_json(&VIEW, &report())["report"]["rules"],
            json!({"read": true, "unread": null, "rows": []})
        );
        let with = Report {
            rules: Rules {
                unread: None,
                unread_shown: false,
                rows: vec![
                    RuleRow {
                        def: def("formatter", 20 * day, 30 * day),
                        review_due: true,
                        started: true,
                        before: window(
                            8 * day,
                            20 * day,
                            true,
                            vec![event("a/b", 7, 71), event("a/b", 8, 81)],
                            4,
                        ),
                        after: window(20 * day, 32 * day, false, vec![], 3),
                    },
                    RuleRow {
                        def: def("scope", 40 * day, 50 * day),
                        review_due: false,
                        started: false,
                        before: window(40 * day, 40 * day, false, vec![], 0),
                        after: window(40 * day, 40 * day, false, vec![], 0),
                    },
                ],
            },
            ..report()
        };
        let t = render(&VIEW, &with);
        let want = format!(
            "\nRules (rules: of AUTHORITY.md, information only: crewboard enforces nothing from it; the review fails of each tag that are rework, before and after the day of the rule)\n  {}\n  formatter: since 1970-01-21, review 1970-01-31, review due\n    before: 2 fail(s) in 4 verified ticket(s), 1970-01-09T00:00:00Z to 1970-01-21T00:00:00Z; cut at the start of the read (--since)\n    after: 0 fail(s) in 3 verified ticket(s), 1970-01-21T00:00:00Z to now\n    | rule: checks: fmt in every Gate\n    | retire when: no formatter fail in 30 days\n    | evidence: #41, #44, #47\n  scope: since 1970-02-10, review 1970-02-20\n    not in effect yet\n    | rule: checks: fmt in every Gate\n",
            crate::base::quoted::DATA_NOTE
        );
        assert!(t.contains(&want), "{t}");
        // after "Repeated faults" and before "Checks that never failed" and "Rounds"
        assert!(t.contains("    | evidence: #41, #44, #47\n\nRounds"), "{t}");
        // a window that the read does not reach
        let cut = Report {
            rules: Rules {
                rows: vec![RuleRow {
                    before: window(25 * day, 20 * day, true, vec![], 0),
                    ..with.rules.rows[0].clone()
                }],
                ..with.rules.clone()
            },
            ..report()
        };
        assert!(
            render(&VIEW, &cut)
                .contains("review due\n    before: no time in the read\n    after: 0 fail(s)")
        );
        // the JSON: every fail with its event, the days and the owner text
        let j = render_json(&VIEW, &with);
        let row = &j["report"]["rules"]["rows"][0];
        assert_eq!(
            (
                &row["tag"],
                &row["since"],
                &row["review"],
                &row["review_due"]
            ),
            (
                &json!("formatter"),
                &json!("1970-01-21"),
                &json!("1970-01-31"),
                &json!(true)
            )
        );
        assert_eq!(row["rule"], "checks: fmt in every Gate");
        assert_eq!(row["evidence"], "#41, #44, #47");
        assert_eq!(
            (
                &row["before"]["from"],
                &row["before"]["cut"],
                &row["before"]["verified_tickets"]
            ),
            (&json!("1970-01-09T00:00:00Z"), &json!(true), &json!(4))
        );
        assert_eq!(row["before"]["fails"]["count"], 2);
        assert_eq!(row["before"]["fails"]["events"][1]["issue"], 8);
        assert_eq!(row["after"]["fails"]["count"], 0);
        assert_eq!(j["report"]["rules"]["rows"][1]["started"], false);
        // a text with a line break prints on one quoted line, and a long text is shortened
        let odd = Report {
            rules: Rules {
                rows: vec![RuleRow {
                    def: RuleDef {
                        rule: format!("one\nsigned: two {}", "y".repeat(300)),
                        ..def("formatter", 20 * day, 30 * day)
                    },
                    ..with.rules.rows[0].clone()
                }],
                ..with.rules.clone()
            },
            ..report()
        };
        let t = render(&VIEW, &odd);
        let line = t.lines().find(|l| l.contains("| rule: one")).unwrap();
        assert!(
            line.starts_with("    | rule: one signed: two yyy") && line.ends_with("..."),
            "{line}"
        );
        assert!(!t.lines().any(|l| l.starts_with("signed:")), "{t}");
        assert_eq!(
            line.len(),
            "    | rule: ".len() + crate::authority::MAX_RULE_TEXT
        );
        // not read: one line, and only when the file has a line `rules:`
        let unread = |shown| {
            Report {
            rules: Rules {
                unread: Some("the front matter of AUTHORITY.md is refused (authority-bad-front-matter); `crewboard start` names the cause".into()),
                unread_shown: shown,
                rows: vec![],
            },
            ..report()
        }
        };
        assert!(render(&VIEW, &unread(true)).contains("the day of the rule)\n  not read: the front matter of AUTHORITY.md is refused (authority-bad-front-matter); `crewboard start` names the cause\n\nRounds"));
        assert!(!render(&VIEW, &unread(false)).contains("\nRules ("));
        let j = render_json(&VIEW, &unread(false));
        assert_eq!(j["report"]["rules"]["read"], false);
        assert!(
            j["report"]["rules"]["unread"]
                .as_str()
                .unwrap()
                .contains("refused")
        );
    }

    #[test]
    fn only_a_rules_line_of_the_front_matter_counts() {
        assert!(front_matter_has_rules(
            "---\nowner: o\nrules:\n  - tag: x\n---\ntext\n"
        ));
        // the free text below the front matter names the key: not counted
        assert!(!front_matter_has_rules(
            "---\nowner: o\n---\nrules: see the guide\n"
        ));
        // no front matter at all
        assert!(!front_matter_has_rules("rules:\n"));
        // an indented or commented line is no key
        assert!(!front_matter_has_rules("---\n# rules:\n  rules:\n---\n"));
    }

    #[test]
    fn shortened_keeps_a_short_text_and_cuts_at_a_character_boundary() {
        assert_eq!(shortened("abc", 3), "abc");
        assert_eq!(shortened("abcdef", 5), "ab...");
        // a cut inside a character of two bytes moves back to its start
        assert_eq!(shortened("aaäbbb", 6), "aa...");
        assert!(shortened(&"ä".repeat(150), 200).len() <= 200);
    }

    #[test]
    fn the_text_has_every_section_and_names_no_agent() {
        let t = render(&VIEW, &report());
        for want in [
            "retro of initiative t: 4 ticket(s), 40 signed message(s), 1970-01-01T00:00:00Z to 1970-01-02T00:00:00Z\n",
            "  tickets with an assignment: 4\n  delivered tickets (at least one done): 3\n  merged work without an assignment (a drop note with a merged PR): 2\n\nExpected and received (each step against the step before it; a gap on an open ticket is listed with the message that waits)\n  done: 3 of 4 assigned ticket(s) (75%); missing 1, on an open ticket 1\n    #10 https://github.com/a/b/issues/10#issuecomment-101\n  verify result: 3 of 4 done(s) (75%); missing 1, on an open ticket 0\n  merge: 3 of 3 ticket(s) whose latest verify result is a pass (100%); missing 0, on an open ticket 0\n\nVerify\n",
            "  first verify passed: 2 of 3 (67%); 3 of 3 (100%) when a fail that is accepted-after-head-moved counts as a pass\n",
            "  tickets with a verify fail: 2 (1 without accepted-after-head-moved)\n",
            "  verify fails: 3 (2 without accepted-after-head-moved)\n",
            // two events of one second: the later comment first
            "  review: 2\n    #7 https://github.com/a/b/issues/7#issuecomment-72\n    #7 https://github.com/a/b/issues/7#issuecomment-71\n",
            // a ticket of another repo prints with its repo
            "  accepted-after-head-moved: 1\n    a/c#2 https://github.com/a/c/issues/2#issuecomment-21\n",
            "  #7: 2 fail(s) https://github.com/a/b/issues/7#issuecomment-72\n",
            "  questions to the owner: 1\n  round-limit stops: 1\n",
            "  questions to the owner still open: 1\n    #8 https://github.com/a/b/issues/8#issuecomment-81\n",
            "  done-needs-pr: 1\n    #7 https://github.com/a/b/issues/7#issuecomment-73\n",
            "  reassigned tickets: 1\n  dropped tickets: 1\n  dropped with a merged PR: 1\n  closes: dropped 1, merged 2\n  late notes: 0\n",
            "  assignment to first done: median 2.1 h, p90 7.9 h (3 ticket(s))\n",
            "  first done to close: no ticket\n\nOutcome\n  merged tickets: 3\n",
            "  came back after the merge: 1 of 3 (33%)\n    #7 https://github.com/a/b/issues/7#issuecomment-74\n",
            "  reverted on the default branch: 1 of 2 (50%) (the merged tickets with a known PR or merge commit)\n    a/c#2 https://github.com/a/c/issues/2#issuecomment-22\n",
            "  tickets with an owner comment: 2 of 4 (50%); comments on such a ticket: median 1, p90 3\n",
            "  wait for the answer to a question to the owner: median 2.0 h, p90 5.0 h (3 question(s))\n",
        ] {
            assert!(t.contains(want), "missing {want:?} in:\n{t}");
        }
        // blameless: classes, not agents
        assert!(
            !t.contains("agent-a@host-a") && !t.contains("agent-b@host-b"),
            "{t}"
        );
        assert!(!t.contains("outside the replay window"), "{t}");
        // the JSON has the same numbers of "Expected and received"
        let j = &render_json(&VIEW, &report())["report"]["expected_received"];
        assert_eq!(
            (&j["done"]["expected"], &j["done"]["missing"]),
            (&json!(4), &json!(1))
        );
        assert_eq!(j["done"]["waiting"]["events"][0]["issue"], 10);
        assert_eq!(j["merge"]["received"], 3);
        let late = Report {
            outside_window: 2,
            ..report()
        };
        assert!(
            render(&VIEW, &late)
                .contains("2 message(s) with a signed time outside the replay window"),
        );
    }

    #[test]
    fn the_text_lists_the_latest_five_events_of_a_list_and_counts_the_rest() {
        // seven fails of one class, at rising times; the list is not in time order
        let at = |issue: u64, hour: i64| Event {
            at: hour * 3600,
            ..event("a/b", issue, issue * 10)
        };
        let events = vec![
            at(3, 3),
            at(1, 1),
            at(7, 7),
            at(5, 5),
            at(2, 2),
            at(6, 6),
            at(4, 4),
        ];
        let many = Report {
            classes: vec![ClassRow {
                class: "review",
                events: events.clone(),
            }],
            refusals: vec![RefusalRow {
                rule: "done-needs-pr",
                events: events[..6].to_vec(),
            }],
            andon: Andon::default(),
            ..report()
        };
        let t = render(&VIEW, &many);
        let link = |n: u64| {
            format!(
                "    #{n} https://github.com/a/b/issues/{n}#issuecomment-{}\n",
                n * 10
            )
        };
        // the count is the full count; the links are the latest five, the latest first
        let want = format!(
            "  review: 7\n{}{}{}{}{}    ... and 2 more (--json lists all)\n",
            link(7),
            link(6),
            link(5),
            link(4),
            link(3)
        );
        assert!(t.contains(&want), "{t}");
        let want = format!(
            "  done-needs-pr: 6\n{}{}{}{}{}    ... and 1 more (--json lists all)\n",
            link(7),
            link(6),
            link(5),
            link(3),
            link(2)
        );
        assert!(t.contains(&want), "{t}");
        // exactly five: no line about more (the report() fixture has lists of one and two)
        let five = Report {
            classes: vec![ClassRow {
                class: "review",
                events: events[..5].to_vec(),
            }],
            refusals: vec![],
            ..report()
        };
        let t = render(&VIEW, &five);
        assert!(!t.contains("more (--json lists all)"), "{t}");
        // and the one waiting ticket of "Expected and received", and the three origin links
        assert_eq!(
            t.matches("#issuecomment-").count(),
            5 + 1 + 1 + 2 + 1 + 3,
            "{t}"
        );
        // the JSON keeps every event
        let j = render_json(&VIEW, &many);
        assert_eq!(j["report"]["classes"][0]["count"], 7);
        assert_eq!(
            j["report"]["classes"][0]["events"]
                .as_array()
                .unwrap()
                .len(),
            7
        );
        assert_eq!(
            j["report"]["refusals"][0]["events"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
    }

    #[test]
    fn a_report_without_an_accepted_fail_prints_one_first_verify_figure() {
        let plain = Report {
            verify: VerifyStats {
                verified: 3,
                first_pass: 2,
                first_pass_or_accepted: 2,
                tickets_with_fail: 1,
                fails: 2,
                rework_tickets: 1,
                rework_fails: 2,
                repeat_rework_tickets: 1,
                passes: 2,
                tool_run_passes: 0,
            },
            ..report()
        };
        let t = render(&VIEW, &plain);
        assert!(t.contains("  first verify passed: 2 of 3 (67%)\n"), "{t}");
    }

    #[test]
    fn the_outcome_names_each_repo_that_was_not_read_with_its_cause() {
        // one repo is cut, one failed, and one ticket is in a repo outside the crew; the repo
        // that was read still has its count
        let part = Report {
            outcome: Outcome {
                reverted: Reverted {
                    outside: 1,
                    unread: vec![
                        Unread {
                            repo: "a/b".into(),
                            fault: ReadFault::Cut,
                            since: 3600,
                        },
                        Unread {
                            repo: "a/d".into(),
                            fault: ReadFault::Failed("HTTP 404".into()),
                            since: 7200,
                        },
                    ],
                    ..report().outcome.reverted
                },
                ..report().outcome
            },
            ..report()
        };
        let t = render(&VIEW, &part);
        assert!(
            t.contains("  reverted on the default branch: 1 of 2 (50%) (the merged tickets with a known PR or merge commit); 1 in a repo outside the crew, not looked up\n    a/c#2 https://github.com/a/c/issues/2#issuecomment-22\n  reverts not read in a/b: more than 1000 commits since 1970-01-01T01:00:00Z; a later --since may shorten it\n  reverts not read in a/d: the read failed (HTTP 404); the commits since 1970-01-01T02:00:00Z were asked for\n  tickets with an owner comment"),
            "{t}"
        );
        let y = &render_json(&VIEW, &part)["report"]["outcome"]["reverted"];
        assert_eq!(
            (&y["read"], &y["known"], &y["outside"], &y["count"]),
            (&json!(false), &json!(2), &json!(1), &json!(1))
        );
        assert_eq!(
            y["unread"],
            json!([
                {"repo": "a/b", "reason": "more than 1000 commits",
                 "since": "1970-01-01T01:00:00Z"},
                {"repo": "a/d", "reason": "the read failed (HTTP 404)",
                 "since": "1970-01-01T02:00:00Z"}])
        );
        // no merged ticket, no owner comment, no answered question
        let none = Report {
            outcome: Outcome::default(),
            ..report()
        };
        let t = render(&VIEW, &none);
        assert!(
            t.contains("\nOutcome\n  merged tickets: 0\n  came back after the merge: 0 of 0\n  reverted on the default branch: 0 of 0 (the merged tickets with a known PR or merge commit)\n  tickets with an owner comment: 0 of 4 (0%)\n  wait for the answer to a question to the owner: no answered question\n  tickets that repair another ticket: 0 of 4 (0%); 0 repair a merged ticket\n  tickets found during other work: 0 of 4 (0%)\n\nSuggestions ("),
            "{t}"
        );
        // the origin links of the fixture: one repair of a merged ticket, one of a ticket
        // outside the report, one found during
        let t = render(&VIEW, &report());
        assert!(
            t.contains("  tickets that repair another ticket: 2 of 4 (50%); 1 repair a merged ticket; 1 repair a ticket that is not in the report\n    #14 repairs a/c#1 https://github.com/a/b/issues/14#issuecomment-141\n    #13 repairs #7 (merged) https://github.com/a/b/issues/13#issuecomment-131\n  tickets found during other work: 1 of 4 (25%)\n    #15 found during #8 https://github.com/a/b/issues/15#issuecomment-151\n\nSuggestions ("),
            "{t}"
        );
        let og = &render_json(&VIEW, &report())["report"]["outcome"]["origins"];
        assert_eq!(
            (
                &og["repairs"]["count"],
                &og["repairs"]["merged"],
                &og["repairs"]["unknown"]
            ),
            (&json!(2), &json!(1), &json!(1))
        );
        assert_eq!(og["repairs"]["events"][1]["merged"], Value::Null);
        assert_eq!(og["repairs"]["events"][0]["origin"], "a/b#7");
        assert_eq!(og["found_during"]["count"], 1);
        let o = &render_json(&VIEW, &none)["report"]["outcome"];
        assert_eq!(
            o["reverted"],
            json!({"read": true, "known": 0, "outside": 0, "unread": [], "count": 0,
                   "events": []})
        );
        assert_eq!(
            o["owner"],
            json!({"touched": 0, "comments": null, "wait": null})
        );
    }

    #[test]
    fn the_cause_of_a_failed_read_is_short() {
        let http = |status| BackendError::Http {
            status,
            message: "long text".into(),
            accepted_permissions: None,
        };
        let cause = |e: BackendError| match fault_of(&e) {
            ReadFault::Failed(c) => c,
            ReadFault::Cut => unreachable!(),
        };
        assert_eq!(cause(http(404)), "HTTP 404");
        assert_eq!(cause(http(429)), "HTTP 429");
        assert_eq!(cause(BackendError::Auth("x".into())), "HTTP 401");
        assert_eq!(cause(BackendError::Network("x".into())), "no connection");
        assert_eq!(cause(BackendError::Shape("x".into())), "bad answer");
    }

    #[test]
    fn an_empty_report_says_so_and_names_the_since_time() {
        let v = View {
            since: Some(3600),
            ..VIEW
        };
        let t = render(&v, &Report::default());
        assert_eq!(
            t,
            "retro of initiative t: no ticket with a signed assignment\nSince 1970-01-01T01:00:00Z: the tickets with a signed message since then, each with its whole log.\n"
        );
        // merged work without an assignment needs no ticket: the line stays
        let only_merged = Report {
            merged_unassigned: vec![event("a/b", 11, 111)],
            ..Report::default()
        };
        assert_eq!(
            render(&VIEW, &only_merged),
            "retro of initiative t: no ticket with a signed assignment\n  merged work without an assignment (a drop note with a merged PR): 1\n"
        );
        let j = render_json(&v, &Report::default());
        assert_eq!(j["since"], "1970-01-01T01:00:00Z");
        assert_eq!(j["report"]["tickets"], 0);
        assert_eq!(j["report"]["merged_unassigned"]["count"], 0);
        assert_eq!(j["report"]["flow"]["dropped_merged"]["count"], 0);
        assert_eq!(j["report"]["period"]["first"], Value::Null);
        assert_eq!(j["report"]["flow"]["assign_to_done"], Value::Null);
    }

    #[test]
    fn the_json_has_the_same_numbers_and_the_url_and_the_agents_of_every_event() {
        let j = render_json(&VIEW, &report());
        let r = &j["report"];
        assert_eq!(j["initiative"], "t");
        assert_eq!(j["since"], Value::Null);
        assert_eq!(r["period"]["messages"], 40);
        assert_eq!(r["period"]["last"], "1970-01-02T00:00:00Z");
        assert_eq!((&r["tickets"], &r["delivered"]), (&json!(4), &json!(3)));
        assert_eq!(
            r["verify"],
            json!({"verified": 3, "first_pass": 2, "first_pass_or_accepted": 3,
                   "tickets_with_fail": 2, "fails": 3,
                   "rework_tickets": 1, "rework_fails": 2, "repeat_rework_tickets": 1,
                   "passes": 3, "tool_run_passes": 1})
        );
        assert_eq!(r["classes"][0]["class"], "review");
        assert_eq!(r["classes"][0]["count"], 2);
        assert_eq!(
            r["classes"][0]["events"][0],
            json!({"ticket": "a/b#7", "issue": 7,
                   "url": "https://github.com/a/b/issues/7#issuecomment-71",
                   "at": "1970-01-01T01:00:00Z", "from": "agent-a@host-a",
                   "to": "agent-b@host-b"})
        );
        assert_eq!(r["classes"][1]["class"], "accepted-after-head-moved");
        assert_eq!(
            r["rounds"][0],
            json!({"ticket": "a/b#7", "issue": 7, "fails": 2,
                   "url": "https://github.com/a/b/issues/7#issuecomment-72"})
        );
        assert_eq!(r["andon"]["questions_owner"]["count"], 1);
        assert_eq!(r["andon"]["round_limit_stops"]["count"], 1);
        assert_eq!(r["andon"]["round_limit_stops"]["events"][0]["issue"], 8);
        assert_eq!(r["andon"]["open_questions"]["events"][0]["issue"], 8);
        assert_eq!(r["andon"]["blocked"]["count"], 0);
        assert_eq!(r["refusals"][0]["rule"], "done-needs-pr");
        assert_eq!(r["refusals"][0]["events"][0]["issue"], 7);
        assert_eq!(r["flow"]["closes"], json!({"merged": 2, "dropped": 1}));
        assert_eq!(r["flow"]["dropped"]["events"][0]["issue"], 9);
        assert_eq!(r["flow"]["dropped"]["count"], 1);
        assert_eq!(r["flow"]["dropped_merged"]["count"], 1);
        assert_eq!(r["flow"]["dropped_merged"]["events"][0]["issue"], 9);
        assert_eq!(r["merged_unassigned"]["count"], 2);
        assert_eq!(
            r["merged_unassigned"]["events"][1]["url"],
            "https://github.com/a/b/issues/12#issuecomment-121"
        );
        assert_eq!(
            r["flow"]["assign_to_done"],
            json!({"tickets": 3, "median_h": 2.1, "p90_h": 7.9})
        );
        let o = &r["outcome"];
        assert_eq!(o["merged"], 3);
        assert_eq!(o["came_back"]["count"], 1);
        assert_eq!(o["came_back"]["events"][0]["issue"], 7);
        assert_eq!(
            o["reverted"],
            json!({"read": true, "known": 2, "outside": 0, "unread": [], "count": 1,
                   "events": [{
                "ticket": "a/c#2", "issue": 2,
                "url": "https://github.com/a/c/issues/2#issuecomment-22",
                "at": "1970-01-01T01:00:00Z", "from": "agent-a@host-a", "to": "agent-b@host-b",
                "revert": {"sha": "0123456789abcdef", "at": "1970-01-01T02:00:00Z"}}]})
        );
        assert_eq!(
            o["owner"],
            json!({"touched": 2,
                   "comments": {"tickets": 2, "median": 1, "p90": 3},
                   "wait": {"questions": 3, "median_h": 2.0, "p90_h": 5.0}})
        );
    }

    #[test]
    fn a_comment_list_over_the_page_limit_is_a_usage_error_that_names_since() {
        let limit = || CbError::Network(BackendError::PageLimit("comments of a/b".into()));
        let e = too_many_comments(limit(), "a/b", None);
        assert_eq!(e.exit(), crate::exit::Exit::Usage);
        let text = e.to_string();
        assert!(
            text.contains("a/b has more than 40000 comments")
                && text.contains("crewboard retro --since 30d"),
            "{text}"
        );
        let e = too_many_comments(limit(), "a/b", Some(3600));
        assert_eq!(e.exit(), crate::exit::Exit::Usage);
        let text = e.to_string();
        assert!(
            text.contains("more than 40000 comments of a/b changed since 1970-01-01T01:00:00Z")
                && text.contains("one ticket has more than 5000 comments")
                && text.contains("later --since"),
            "{text}"
        );
        // any other error keeps its kind and its exit code
        let e = too_many_comments(
            CbError::Network(BackendError::Shape("x".into())),
            "a/b",
            None,
        );
        assert_eq!(e.exit(), crate::exit::Exit::Network);
        let e = too_many_comments(CbError::config("x"), "a/b", None);
        assert_eq!(e.exit(), crate::exit::Exit::Config);
    }

    #[test]
    fn hours_round_to_one_decimal_and_a_share_of_nothing_prints_nothing() {
        assert_eq!(hours(0), 0.0);
        assert_eq!(hours(3600), 1.0);
        assert_eq!(hours(5400), 1.5);
        assert_eq!(hours(180), 0.1);
        assert_eq!(percent(1, 3), " (33%)");
        assert_eq!(percent(2, 3), " (67%)");
        assert_eq!(percent(0, 0), "");
    }

    /// A suggestion of the kind `rule-candidate` for `tag`, with a draft, from fails on the
    /// tickets `issues`.
    fn candidate(tag: &str, issues: &[u64]) -> Suggestion {
        use crate::retro::suggest::{Kind, RuleDraft};
        let events: Vec<Event> = issues.iter().map(|n| event("a/b", *n, n * 10)).collect();
        Suggestion {
            kind: Kind::RuleCandidate,
            subject: format!("tag {tag}"),
            threshold: vec![("rework_fails", Num::Count(3)), ("tickets", Num::Count(2))],
            counts: vec![
                ("rework_fails", Num::Count(issues.len())),
                ("tickets", Num::Count(issues.len())),
            ],
            reasons: Vec::new(),
            events,
            cut: false,
            draft: Some(RuleDraft {
                tag: tag.into(),
                since: "2026-12-01".into(),
                review: "2026-12-31".into(),
                evidence: issues
                    .iter()
                    .map(|n| format!("#{n}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                retire_when: format!("no {tag} fail in 30 days"),
                rule: crate::retro::suggest::DRAFT_RULE,
            }),
        }
    }

    fn slow() -> Suggestion {
        Suggestion {
            kind: crate::retro::suggest::Kind::SlowStep,
            subject: "step done to close".into(),
            threshold: vec![
                ("tickets", Num::Count(5)),
                ("p90_over_h", Num::Seconds(24 * 3600)),
            ],
            counts: vec![
                ("tickets_at_p90", Num::Count(2)),
                ("p90_h", Num::Seconds(30 * 3600)),
            ],
            reasons: Vec::new(),
            // the longest time first: not the order of the comments
            events: vec![event("a/c", 3, 31), event("a/b", 9, 95)],
            cut: false,
            draft: None,
        }
    }

    /// A `rule-review` that is due and rests on a window that `--since` cut.
    fn review() -> Suggestion {
        Suggestion {
            kind: crate::retro::suggest::Kind::RuleReview,
            subject: "tag scope".into(),
            threshold: vec![("verified_per_window", Num::Count(5))],
            counts: vec![("fails", Num::Count(0))],
            reasons: vec!["review due"],
            events: Vec::new(),
            cut: true,
            draft: None,
        }
    }

    #[test]
    fn the_suggestions_are_the_last_section_and_say_none_when_empty() {
        let t = render(&VIEW, &report());
        assert!(
            t.ends_with("\nSuggestions (fixed thresholds over the counts above, see docs/design/spec/retro.md#suggestions; the owner decides, retro changes nothing)\n  none\n"),
            "{t}"
        );
        let with = Report {
            suggestions: vec![candidate("formatter", &[41, 44, 47]), review(), slow()],
            ..report()
        };
        let t = render(&VIEW, &with);
        let at = t.find("\nSuggestions (").unwrap();
        assert_eq!(
            &t[at..],
            "\nSuggestions (fixed thresholds over the counts above, see docs/design/spec/retro.md#suggestions; the owner decides, retro changes nothing)\n  rule-candidate tag formatter: rework fails 3, tickets 3 (threshold: rework fails 3, tickets 2)\n    Make a rule from the table of docs/guides/lessons.md. `crewboard retro --draft-rules` prints a draft entry for `rules:`.\n    #41 https://github.com/a/b/issues/41#issuecomment-410\n    #44 https://github.com/a/b/issues/44#issuecomment-440\n    #47 https://github.com/a/b/issues/47#issuecomment-470\n  rule-review tag scope (review due): fails 0 (threshold: verified per window 5); a window is cut at the start of the read (--since)\n    Look at the rule again: retire it, or make it stricter.\n  slow-step step done to close: tickets at p90 2, p90 30.0 h (threshold: tickets 5, p90 over 24.0 h)\n    Make the tickets smaller, or look at the schedule of the coordinator.\n    a/c#3 https://github.com/a/c/issues/3#issuecomment-31\n    #9 https://github.com/a/b/issues/9#issuecomment-95\n"
        );
        // blameless: no agent in the section
        assert!(!t[at..].contains("agent-"), "{t}");
    }

    #[test]
    fn the_text_prints_ten_suggestions_and_the_json_lists_all() {
        let list: Vec<Suggestion> = (0..12)
            .map(|i| candidate(&format!("tag{i}"), &[1, 2, 3]))
            .collect();
        let with = Report {
            suggestions: list,
            ..report()
        };
        let t = render(&VIEW, &with);
        assert_eq!(
            t.matches("  rule-candidate tag").count(),
            SUGGESTIONS_IN_TEXT
        );
        assert!(t.contains("tag tag9:") && !t.contains("tag tag10:"), "{t}");
        assert!(
            t.ends_with("\n  ... and 2 more (--json lists all)\n"),
            "{t}"
        );
        let j = render_json(&VIEW, &with);
        assert_eq!(
            j["report"]["suggestions"]["rows"].as_array().unwrap().len(),
            12
        );
        assert_eq!(j["report"]["suggestions"]["in_text"], 10);
        // ten: no line about more
        let ten = Report {
            suggestions: with.suggestions[..10].to_vec(),
            ..report()
        };
        assert!(!render(&VIEW, &ten).ends_with("more (--json lists all)\n"));
    }

    #[test]
    fn a_suggestion_row_of_the_json_has_its_kind_subject_threshold_counts_events_and_draft() {
        let with = Report {
            suggestions: vec![candidate("formatter", &[41, 44, 47]), slow(), review()],
            ..report()
        };
        let rows = &render_json(&VIEW, &with)["report"]["suggestions"]["rows"];
        assert_eq!(
            rows[0],
            json!({
                "kind": "rule-candidate", "subject": "tag formatter",
                "threshold": {"rework_fails": 3, "tickets": 2},
                "counts": {"rework_fails": 3, "tickets": 3},
                "reasons": [], "cut": false,
                "advice": crate::retro::suggest::Kind::RuleCandidate.advice(),
                "events": [
                    {"ticket": "a/b#41", "issue": 41,
                     "url": "https://github.com/a/b/issues/41#issuecomment-410",
                     "at": "1970-01-01T01:00:00Z"},
                    {"ticket": "a/b#44", "issue": 44,
                     "url": "https://github.com/a/b/issues/44#issuecomment-440",
                     "at": "1970-01-01T01:00:00Z"},
                    {"ticket": "a/b#47", "issue": 47,
                     "url": "https://github.com/a/b/issues/47#issuecomment-470",
                     "at": "1970-01-01T01:00:00Z"},
                ],
                "draft": {"tag": "formatter", "since": "2026-12-01", "review": "2026-12-31",
                          "evidence": "#41, #44, #47",
                          "retire_when": "no formatter fail in 30 days",
                          "rule": "TODO: the owner writes the rule"},
            })
        );
        // hours with one decimal, and no draft for another kind
        assert_eq!(
            rows[1]["counts"],
            json!({"tickets_at_p90": 2, "p90_h": 30.0})
        );
        assert_eq!(rows[1]["threshold"]["p90_over_h"], 24.0);
        assert_eq!(
            (&rows[1]["reasons"], &rows[1]["cut"]),
            (&json!([]), &json!(false))
        );
        assert!(rows[1].get("draft").is_none());
        // the reasons and the cut of a rule-review
        assert_eq!(
            (&rows[2]["reasons"], &rows[2]["cut"]),
            (&json!(["review due"]), &json!(true))
        );
        // the JSON of a suggestion names no agent, unlike the events of the other sections
        let text = rows.to_string();
        assert!(
            !text.contains("agent-") && !text.contains("\"from\""),
            "{text}"
        );
        // no suggestion: empty rows
        assert_eq!(
            render_json(&VIEW, &report())["report"]["suggestions"]["rows"],
            json!([])
        );
    }

    #[test]
    fn the_draft_rules_parse_with_the_rules_parser_of_authority_md() {
        let list = vec![
            slow(),
            candidate("formatter", &[41, 44, 47]),
            candidate("check-tests", &[5, 6, 7]),
        ];
        let yaml = draft_rules(&list);
        assert!(
            yaml.starts_with("# paste the entries under rules: in AUTHORITY.md; at most 50 rules\nrules:\n  - tag: formatter\n"),
            "{yaml}"
        );
        // the placeholder parses as it is: the owner replaces it in the PR
        let text = format!("---\ninitiative: t\n{yaml}---\n");
        let a = crate::authority::parse(&text).unwrap().unwrap();
        assert_eq!(a.rules.len(), 2);
        let r = &a.rules[0];
        assert_eq!(
            (r.tag.as_str(), r.since.as_str(), r.review.as_str()),
            ("formatter", "2026-12-01", "2026-12-31")
        );
        assert_eq!(r.evidence, "#41, #44, #47");
        assert_eq!(r.retire_when, "no formatter fail in 30 days");
        assert_eq!(r.rule, crate::retro::suggest::DRAFT_RULE);
        assert_eq!(a.rules[1].tag, "check-tests");
        // and with the rule written by the owner
        let owned = text.replace(
            crate::retro::suggest::DRAFT_RULE,
            "checks: fmt in every Gate",
        );
        let a = crate::authority::parse(&owned).unwrap().unwrap();
        assert_eq!(a.rules[0].rule, "checks: fmt in every Gate");
        // the longest evidence of a draft is the limit of the parser
        assert_eq!(
            crate::retro::suggest::DRAFT_EVIDENCE_MAX,
            crate::authority::MAX_RULE_TEXT
        );
        // no rule candidate: no output
        assert_eq!(draft_rules(&[slow()]), "");
        assert_eq!(draft_rules(&[]), "");
    }

    #[test]
    fn a_cut_draft_evidence_still_parses() {
        let issues: Vec<u64> = (10_000..10_100).collect();
        let r = Report {
            tags: crate::retro::Tags {
                rows: vec![crate::retro::TagRow {
                    tag: "scope".into(),
                    events: issues.iter().map(|n| event("a/b", *n, *n)).collect(),
                }],
                ..crate::retro::Tags::default()
            },
            verify: VerifyStats::default(),
            ..report()
        };
        let list = suggestions(
            &r,
            &SuggestInput {
                main_repo: "a/b",
                owner_wait_days: Some(3),
                today: day_of(0),
                review_day: day_of(RULE_REVIEW_DAYS * 86400),
                is_rule_tag: crate::authority::is_rule_tag,
            },
        );
        let yaml = draft_rules(&list);
        let a = crate::authority::parse(&format!("---\n{yaml}---\n"))
            .unwrap()
            .unwrap();
        assert!(a.rules[0].evidence.ends_with(", ..."));
        assert_eq!(
            (a.rules[0].since.as_str(), a.rules[0].review.as_str()),
            ("1970-01-01", "1970-01-31")
        );
    }

    #[test]
    fn many_checks_that_never_failed_do_not_push_a_rule_candidate_past_the_cap() {
        let mut r = Report {
            tags: crate::retro::Tags {
                rows: vec![crate::retro::TagRow {
                    tag: "formatter".into(),
                    events: vec![
                        event("a/b", 1, 11),
                        event("a/b", 2, 21),
                        event("a/b", 3, 31),
                    ],
                }],
                ..crate::retro::Tags::default()
            },
            ..report()
        };
        r.checks = CheckRuns {
            rows: (0..12)
                .map(|i| check_row("a/b", &format!("check{i}"), 20 + i, 0, 0))
                .collect(),
            unnamed: 0,
        };
        r.suggestions = suggestions(
            &r,
            &SuggestInput {
                main_repo: "a/b",
                owner_wait_days: Some(3),
                today: "2026-12-01".into(),
                review_day: "2026-12-31".into(),
                is_rule_tag: crate::authority::is_rule_tag,
            },
        );
        assert_eq!(r.suggestions.len(), 13);
        let t = render(&VIEW, &r);
        let at = t.find("\nSuggestions (").unwrap();
        assert!(t[at..].contains("  rule-candidate tag formatter:"), "{t}");
        assert_eq!(t[at..].matches("  check-never-failed ").count(), 9, "{t}");
        assert!(t.ends_with("  ... and 3 more (--json lists all)\n"), "{t}");
    }

    #[test]
    fn draft_rules_says_on_stderr_when_rules_was_not_read() {
        assert_eq!(draft_note(&Rules::default()), None);
        let unread = Rules {
            unread: Some("the read of AUTHORITY.md failed".into()),
            ..Rules::default()
        };
        assert_eq!(
            draft_note(&unread).as_deref(),
            Some(
                "retro --draft-rules: rules: of AUTHORITY.md was not read (the read of AUTHORITY.md failed), so no rule candidate is drafted"
            )
        );
    }
}
