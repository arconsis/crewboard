//! The section "Suggestions" of `retro` (spec/retro#suggestions): fixed thresholds over the
//! counts that the report already has. Each suggestion names a kind, a subject, the threshold
//! that fired, the counts and the events (tickets and comment URLs). It names no agent and no
//! owner, and it copies no note text. A suggestion may add a check, a protected path, a guard or
//! a sentence for the coordinator; it never suggests a permission.
//!
//! Pure: no reads, no writes, no clock. The caller passes the day of the report.

use super::{
    BACK_PERCENT, Event, FLAKY_FROM, MODE_MERGED_FROM, NEVER_FAILED_FROM, REPEATED_FROM,
    RULE_REVIEW_DAYS, RULE_REVIEW_VERIFIED_FROM, Report, SLOW_SPREAD_FROM, SLOW_TO_CLOSE_HOURS,
    SLOW_TO_DONE_HOURS, SUGGEST_TICKETS_FROM, SUGGEST_VERIFIED_FROM, Spread, UNTAGGED_FROM,
};
use crate::base::TicketRef;
use std::collections::BTreeSet;

/// The kinds of a suggestion, in the order of the table of the spec (the order of the
/// variants). The text lists the suggestions in this order, the most evidence first in a kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    RuleCandidate,
    RuleReview,
    CheckNeverFailed,
    CheckFlaky,
    SlowStep,
    OwnerWait,
    ComesBack,
    UntaggedFails,
    ModeHoldsUpBadly,
}

impl Kind {
    /// The word of the kind in the report.
    pub fn word(self) -> &'static str {
        match self {
            Self::RuleCandidate => "rule-candidate",
            Self::RuleReview => "rule-review",
            Self::CheckNeverFailed => "check-never-failed",
            Self::CheckFlaky => "check-flaky",
            Self::SlowStep => "slow-step",
            Self::OwnerWait => "owner-wait",
            Self::ComesBack => "comes-back",
            Self::UntaggedFails => "untagged-fails",
            Self::ModeHoldsUpBadly => "mode-holds-up-badly",
        }
    }

    /// What the kind suggests: a fixed text. It adds a check, a path, a guard or a sentence,
    /// never a permission.
    pub fn advice(self) -> &'static str {
        match self {
            Self::RuleCandidate => {
                "Make a rule from the table of docs/guides/lessons.md. `crewboard retro --draft-rules` prints a draft entry for `rules:`."
            }
            Self::RuleReview => "Look at the rule again: retire it, or make it stricter.",
            Self::CheckNeverFailed => {
                "Prove that the check can fail with `crewboard verify <ticket> --run-check <name> --must-fail-at <sha>`, or repair the check."
            }
            Self::CheckFlaky => "Repair the check or its host.",
            Self::SlowStep => {
                "Make the tickets smaller, or look at the schedule of the coordinator."
            }
            Self::OwnerWait => {
                "Answer the questions in one pass per day, or add a rule that removes the cause of the questions."
            }
            Self::ComesBack => "Add a check or a protected_paths glob for this group.",
            Self::UntaggedFails => {
                "Start the note of each verify --fail with a tag in brackets (step 1 of docs/guides/lessons.md)."
            }
            Self::ModeHoldsUpBadly => {
                "Add a check for the Gate, or use a stricter mode (for example unattended_coordinator: verify instead of verify-and-merge)."
            }
        }
    }
}

/// A number of a suggestion: a count, or a duration in seconds that the output prints in hours
/// (its key ends with `_h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Num {
    Count(usize),
    Seconds(i64),
}

/// A draft entry of `rules:` for a `rule-candidate`. Every value is one that `retro` can prove:
/// the tag, the ticket numbers and the day of the report. The rule is a fixed placeholder, so no
/// note text goes into the draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDraft {
    pub tag: String,
    /// The UTC day of the report, `YYYY-MM-DD`. The owner replaces it with the day of the merge.
    pub since: String,
    /// `since` + [`RULE_REVIEW_DAYS`].
    pub review: String,
    /// The tickets of the fails, at most [`DRAFT_EVIDENCE_MAX`] bytes.
    pub evidence: String,
    pub retire_when: String,
    /// Always [`DRAFT_RULE`].
    pub rule: &'static str,
}

/// The rule of a draft: the owner writes the rule.
pub const DRAFT_RULE: &str = "TODO: the owner writes the rule";

/// The longest evidence of a draft, in bytes: the limit of a text of `rules:`
/// (`authority::MAX_RULE_TEXT`).
pub const DRAFT_EVIDENCE_MAX: usize = 200;

/// One suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Kind,
    /// What the suggestion is about: `tag formatter`, `check tests`, `Gate ci`, `repo a/b`,
    /// `mode model`. One suggestion per subject.
    pub subject: String,
    /// The threshold that fired, by name.
    pub threshold: Vec<(&'static str, Num)>,
    /// The counts, by name. The first one is the evidence that orders the rows of a kind.
    pub counts: Vec<(&'static str, Num)>,
    /// Why a `rule-review` fired; empty for every other kind.
    pub reasons: Vec<&'static str>,
    /// The events that the suggestion cites. Only the ticket and the URL are printed.
    pub events: Vec<Event>,
    /// The suggestion rests on a window that the start of the read (`--since`) cut.
    pub cut: bool,
    /// For a `rule-candidate`: a draft entry of `rules:`.
    pub draft: Option<RuleDraft>,
}

impl Suggestion {
    /// The evidence for the order of the rows of a kind: the first count.
    pub fn evidence(&self) -> usize {
        match self.counts.first() {
            Some((_, Num::Count(n))) => *n,
            _ => 0,
        }
    }
}

/// What the suggestions need besides the report.
pub struct Input<'a> {
    /// A ticket of this repo is `#n` in a draft, any other `owner/repo#n`; a check of this repo
    /// is named without its repo.
    pub main_repo: &'a str,
    /// `owner_wait_days` of AUTHORITY.md: the default without a file, `None` when the file
    /// could not be read or its front matter is refused (no `owner-wait` then: the owner may
    /// have set another value).
    pub owner_wait_days: Option<u32>,
    /// The UTC day of the report, `YYYY-MM-DD`.
    pub today: String,
    /// The day [`RULE_REVIEW_DAYS`] after `today`.
    pub review_day: String,
    /// Can a rule of `rules:` name this tag? (`authority::is_rule_tag`.) A tag that no rule can
    /// name gives no `rule-candidate`.
    pub is_rule_tag: fn(&str) -> bool,
}

/// The number of different tickets of `events`.
fn tickets(events: &[Event]) -> usize {
    events
        .iter()
        .map(|e| &e.ticket)
        .collect::<BTreeSet<_>>()
        .len()
}

/// `part` is `percent` percent of `of`, or more.
fn at_least_percent(part: usize, of: usize, percent: usize) -> bool {
    of > 0 && part * 100 >= percent * of
}

fn hours(h: i64) -> Num {
    Num::Seconds(h * 3600)
}

/// A ticket as a draft names it: `#n` in the main repo, else `owner/repo#n`.
fn ticket_text(main_repo: &str, t: &TicketRef) -> String {
    if crate::base::same_repo(&t.repo, main_repo) {
        format!("#{}", t.issue)
    } else {
        t.to_string()
    }
}

/// The evidence of a draft: the different tickets of `events`, in the order of the events,
/// joined with `, `. A longer list is cut after a whole ticket and ends with `, ...`, so the
/// text has at most [`DRAFT_EVIDENCE_MAX`] bytes.
fn draft_evidence(main_repo: &str, events: &[Event]) -> String {
    let mut seen = BTreeSet::new();
    let all: Vec<String> = events
        .iter()
        .filter(|e| seen.insert(&e.ticket))
        .map(|e| ticket_text(main_repo, &e.ticket))
        .collect();
    let joined = all.join(", ");
    if joined.len() <= DRAFT_EVIDENCE_MAX {
        return joined;
    }
    const MORE: &str = ", ...";
    let mut out = String::new();
    for t in &all {
        let sep = if out.is_empty() { "" } else { ", " };
        if out.len() + sep.len() + t.len() + MORE.len() > DRAFT_EVIDENCE_MAX {
            break;
        }
        out.push_str(sep);
        out.push_str(t);
    }
    out.push_str(MORE);
    out
}

/// The suggestions of `r`, in the order of the text: the kind order of [`Kind`], then the most
/// evidence first, then the order in which each kind lists its subjects. One suggestion
/// per subject. `r.rules` must be filled.
pub fn suggestions(r: &Report, input: &Input) -> Vec<Suggestion> {
    let mut out = Vec::new();
    // the sample floor of the period
    let enough = r.verify.verified >= SUGGEST_VERIFIED_FROM;
    let rules_read = r.rules.unread.is_none();
    rule_candidates(r, input, rules_read, &mut out);
    if rules_read {
        rule_reviews(r, enough, &mut out);
    }
    checks(r, input, &mut out);
    if enough {
        slow_steps(r, &mut out);
    }
    owner_wait(r, input, &mut out);
    if enough {
        comes_back(r, &mut out);
    }
    untagged(r, &mut out);
    if enough {
        modes(r, &mut out);
    }
    // one suggestion per subject: the first kind wins
    let mut subjects = BTreeSet::new();
    out.retain(|s: &Suggestion| subjects.insert(s.subject.clone()));
    // the kind order first, so one kind with many rows cannot push the others past the cap;
    // stable: the same evidence stays in the order of the subjects
    out.sort_by_key(|s| (s.kind, std::cmp::Reverse(s.evidence())));
    out
}

/// `rule-candidate`: a tag with [`REPEATED_FROM`] review fails that are rework or more, on
/// [`SUGGEST_TICKETS_FROM`] tickets or more, and no entry in `rules:`. The tag of a flaky check
/// is never a candidate: the check is the fault, not the work. Without a read of `rules:`, no
/// candidate: a rule may exist.
fn rule_candidates(r: &Report, input: &Input, rules_read: bool, out: &mut Vec<Suggestion>) {
    if !rules_read {
        return;
    }
    for row in &r.tags.rows {
        let n = tickets(&row.events);
        if row.tag == crate::protocol::acts::FLAKY_TAG
            || row.events.len() < REPEATED_FROM
            || n < SUGGEST_TICKETS_FROM
            || r.rules.rows.iter().any(|x| x.def.tag == row.tag)
            || !(input.is_rule_tag)(&row.tag)
        {
            continue;
        }
        out.push(Suggestion {
            kind: Kind::RuleCandidate,
            subject: format!("tag {}", row.tag),
            threshold: vec![
                ("rework_fails", Num::Count(REPEATED_FROM)),
                ("tickets", Num::Count(SUGGEST_TICKETS_FROM)),
            ],
            counts: vec![
                ("rework_fails", Num::Count(row.events.len())),
                ("tickets", Num::Count(n)),
            ],
            reasons: Vec::new(),
            events: row.events.clone(),
            cut: false,
            draft: Some(RuleDraft {
                tag: row.tag.clone(),
                since: input.today.clone(),
                review: input.review_day.clone(),
                evidence: draft_evidence(input.main_repo, &row.events),
                retire_when: format!("no {} fail in {RULE_REVIEW_DAYS} days", row.tag),
                rule: DRAFT_RULE,
            }),
        });
    }
}

/// `rule-review`: an entry of `rules:` whose review is due (always), or, with `enough` verified
/// tickets in the period and [`RULE_REVIEW_VERIFIED_FROM`] verified tickets or more in each
/// window, whose tag has no fail in both windows or whose rate of fails after is not lower than
/// before.
fn rule_reviews(r: &Report, enough: bool, out: &mut Vec<Suggestion>) {
    for row in &r.rules.rows {
        let (b, a) = (&row.before, &row.after);
        let mut reasons = Vec::new();
        // a date, not a sample: it needs no floor
        if row.review_due {
            reasons.push("review due");
        }
        let (fb, vb, fa, va) = (b.fails.len(), b.verified, a.fails.len(), a.verified);
        // both windows hold time and enough verified tickets, in a period above the floor
        let sample = enough
            && row.started
            && !b.is_empty()
            && !a.is_empty()
            && vb >= RULE_REVIEW_VERIFIED_FROM
            && va >= RULE_REVIEW_VERIFIED_FROM;
        if sample && fb + fa == 0 {
            reasons.push("no fail before and no fail after");
        }
        if sample
            && fb + fa > 0
            // fa / va >= fb / vb, without a division
            && fa * vb >= fb * va
        {
            reasons.push("the rate after is not lower than the rate before");
        }
        if reasons.is_empty() {
            continue;
        }
        out.push(Suggestion {
            kind: Kind::RuleReview,
            subject: format!("tag {}", row.def.tag),
            threshold: vec![("verified_per_window", Num::Count(RULE_REVIEW_VERIFIED_FROM))],
            counts: vec![
                ("fails", Num::Count(fb + fa)),
                ("fails_before", Num::Count(fb)),
                ("verified_before", Num::Count(vb)),
                ("fails_after", Num::Count(fa)),
                ("verified_after", Num::Count(va)),
            ],
            reasons,
            events: b.fails.iter().chain(&a.fails).cloned().collect(),
            cut: row.started && (b.cut || a.cut),
            draft: None,
        });
    }
}

/// `check-never-failed` (the rows of "Checks that never failed") and `check-flaky` (flaky fails
/// on [`FLAKY_FROM`] commits or more). A flaky check failed, so it is never both.
fn checks(r: &Report, input: &Input, out: &mut Vec<Suggestion>) {
    let subject = |name: &str, repo: &str| {
        if crate::base::same_repo(repo, input.main_repo) {
            format!("check {name}")
        } else {
            format!("check {name} in {repo}")
        }
    };
    for x in r.checks.never_failed() {
        out.push(Suggestion {
            kind: Kind::CheckNeverFailed,
            subject: subject(&x.name, &x.repo),
            threshold: vec![("commits", Num::Count(NEVER_FAILED_FROM))],
            counts: vec![
                ("commits", Num::Count(x.commits)),
                ("failed", Num::Count(x.failed)),
                ("red", Num::Count(x.red)),
            ],
            reasons: Vec::new(),
            events: vec![x.latest.clone()],
            cut: false,
            draft: None,
        });
    }
    for x in r.checks.rows.iter().filter(|x| x.flaky >= FLAKY_FROM) {
        out.push(Suggestion {
            kind: Kind::CheckFlaky,
            subject: subject(&x.name, &x.repo),
            threshold: vec![("flaky_commits", Num::Count(FLAKY_FROM))],
            counts: vec![
                ("flaky_commits", Num::Count(x.flaky)),
                ("commits", Num::Count(x.commits)),
                ("failed", Num::Count(x.failed)),
            ],
            reasons: Vec::new(),
            events: vec![x.latest.clone()],
            cut: false,
            draft: None,
        });
    }
}

/// `slow-step`: a spread of [`SLOW_SPREAD_FROM`] tickets or more whose 90th percentile is over
/// the limit of the step. The events are the tickets at or above the 90th percentile.
fn slow_steps(r: &Report, out: &mut Vec<Suggestion>) {
    let f = &r.flow;
    for (step, spread, slow, limit_h) in [
        (
            "assignment to done",
            f.assign_to_done,
            &f.assign_to_done_slow,
            SLOW_TO_DONE_HOURS,
        ),
        (
            "done to close",
            f.done_to_close,
            &f.done_to_close_slow,
            SLOW_TO_CLOSE_HOURS,
        ),
    ] {
        let Some(Spread {
            tickets: n,
            median_s,
            p90_s,
        }) = spread
        else {
            continue;
        };
        if n < SLOW_SPREAD_FROM || p90_s <= limit_h * 3600 {
            continue;
        }
        out.push(Suggestion {
            kind: Kind::SlowStep,
            subject: format!("step {step}"),
            threshold: vec![
                ("tickets", Num::Count(SLOW_SPREAD_FROM)),
                ("p90_over_h", hours(limit_h)),
            ],
            counts: vec![
                ("tickets_at_p90", Num::Count(slow.len())),
                ("tickets", Num::Count(n)),
                ("p90_h", Num::Seconds(p90_s)),
                ("median_h", Num::Seconds(median_s)),
            ],
            reasons: Vec::new(),
            events: slow.clone(),
            cut: false,
            draft: None,
        });
    }
}

/// `owner-wait`: the 90th percentile of the wait for an answer of the owner is over
/// `owner_wait_days`, and the questions that waited longer are on [`SUGGEST_TICKETS_FROM`]
/// tickets or more. The events are those questions, the longest wait first.
fn owner_wait(r: &Report, input: &Input, out: &mut Vec<Suggestion>) {
    let o = &r.outcome;
    let Some(days) = input.owner_wait_days else {
        return;
    };
    let limit = i64::from(days) * 86400;
    let Some(w) = o.owner_wait.filter(|w| w.p90_s > limit) else {
        return;
    };
    let mut over: Vec<&(Event, i64)> = o.owner_waited.iter().filter(|(_, s)| *s > limit).collect();
    over.sort_by_key(|(_, s)| std::cmp::Reverse(*s));
    let events: Vec<Event> = over.iter().map(|(e, _)| e.clone()).collect();
    if tickets(&events) < SUGGEST_TICKETS_FROM {
        return;
    }
    out.push(Suggestion {
        kind: Kind::OwnerWait,
        subject: "questions to the owner".to_string(),
        threshold: vec![
            ("p90_over_h", Num::Seconds(limit)),
            ("tickets", Num::Count(SUGGEST_TICKETS_FROM)),
        ],
        counts: vec![
            ("questions_over", Num::Count(events.len())),
            ("questions", Num::Count(w.tickets)),
            ("tickets", Num::Count(tickets(&events))),
            ("p90_h", Num::Seconds(w.p90_s)),
        ],
        reasons: Vec::new(),
        events,
        cut: false,
        draft: None,
    });
}

/// `comes-back`: a group (the kind of the Gate, or the repo) with [`SUGGEST_TICKETS_FROM`]
/// merged tickets or more that came back, were reverted or have a repair, and that are
/// [`BACK_PERCENT`] percent of the merged tickets of the group or more.
fn comes_back(r: &Report, out: &mut Vec<Suggestion>) {
    for g in &r.groups {
        let back = g.back.len();
        if back < SUGGEST_TICKETS_FROM || !at_least_percent(back, g.merged, BACK_PERCENT) {
            continue;
        }
        out.push(Suggestion {
            kind: Kind::ComesBack,
            subject: g.group.text(),
            threshold: vec![
                ("back_tickets", Num::Count(SUGGEST_TICKETS_FROM)),
                ("back_percent", Num::Count(BACK_PERCENT)),
            ],
            counts: vec![
                ("back_tickets", Num::Count(back)),
                ("merged", Num::Count(g.merged)),
            ],
            reasons: Vec::new(),
            events: g.back.iter().flat_map(|b| b.events.clone()).collect(),
            cut: false,
            draft: None,
        });
    }
}

/// `untagged-fails`: [`UNTAGGED_FROM`] review fails without a tag or more, half of all review
/// fails that are rework or more, on [`SUGGEST_TICKETS_FROM`] tickets or more.
fn untagged(r: &Report, out: &mut Vec<Suggestion>) {
    let t = &r.tags;
    let all = t.untagged + t.rows.iter().map(|x| x.events.len()).sum::<usize>();
    let n = tickets(&t.untagged_events);
    if t.untagged < UNTAGGED_FROM || t.untagged * 2 < all || n < SUGGEST_TICKETS_FROM {
        return;
    }
    out.push(Suggestion {
        kind: Kind::UntaggedFails,
        subject: "review fails without a tag".to_string(),
        threshold: vec![
            ("untagged", Num::Count(UNTAGGED_FROM)),
            ("share_percent", Num::Count(50)),
            ("tickets", Num::Count(SUGGEST_TICKETS_FROM)),
        ],
        counts: vec![
            ("untagged", Num::Count(t.untagged)),
            ("review_fails", Num::Count(all)),
            ("tickets", Num::Count(n)),
        ],
        reasons: Vec::new(),
        events: t.untagged_events.clone(),
        cut: false,
        draft: None,
    });
}

/// `mode-holds-up-badly`: a review mode with [`MODE_MERGED_FROM`] merged tickets or more, of
/// which [`BACK_PERCENT`] percent or more came back or were reverted, and at least
/// [`SUGGEST_TICKETS_FROM`] tickets. The section "Review modes" has the row; no event.
fn modes(r: &Report, out: &mut Vec<Suggestion>) {
    for x in &r.review_modes.rows {
        let back = x.came_back_or_reverted;
        if x.merged < MODE_MERGED_FROM
            || back < SUGGEST_TICKETS_FROM
            || !at_least_percent(back, x.merged, BACK_PERCENT)
        {
            continue;
        }
        out.push(Suggestion {
            kind: Kind::ModeHoldsUpBadly,
            subject: format!("mode {}", x.mode.word()),
            threshold: vec![
                ("merged", Num::Count(MODE_MERGED_FROM)),
                ("back_percent", Num::Count(BACK_PERCENT)),
                ("back_tickets", Num::Count(SUGGEST_TICKETS_FROM)),
            ],
            counts: vec![
                ("back_tickets", Num::Count(back)),
                ("merged", Num::Count(x.merged)),
                ("came_back", Num::Count(x.came_back)),
                ("reverted", Num::Count(x.reverted)),
            ],
            reasons: Vec::new(),
            events: Vec::new(),
            cut: false,
            draft: None,
        });
    }
}

#[cfg(test)]
#[path = "suggest_tests.rs"]
mod tests;
