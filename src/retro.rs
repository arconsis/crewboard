//! `retro` (spec/retro): what the signed log of the tickets says about the work of a period.
//!
//! A retrospective counts classes, never agents: why work went back (the classes of the failed
//! verify results), where work stopped (questions, blocks) and how long the steps took. The
//! report ranks no agent.
//!
//! The caller passes only messages that count: the verified messages of each ticket
//! ([`crate::ticket::verified_messages`]), and the messages that fail only the replay window
//! ([`crate::ticket::out_of_window_messages`]). An unsigned or foreign comment never gets here.
//! Who may do an act is checked here, from the verified sender, with the rules of the ticket log
//! ([`crate::ticket::log::fold_ticket`]): only a coordinator assigns, reassigns, verifies and
//! closes; only the assignee of a ticket that has not ended delivers or parks; a late note is a
//! message to the owner.
//!
//! Pure: no reads, no writes, no clock.

use crate::base::{TicketRef, ids};
use crate::owner_cmd::{self, OwnerCommand};
use crate::protocol::acts::{
    CloseKind, FailClass, dropped_merged_pr, fail_classes, parse_evidence,
};
use crate::protocol::names::Kind;
use crate::rules::Role;
use crate::ticket::log::{Expected, fold_ticket};
use crate::ticket::{Act, Sender, VMsg, closes_question, kv, question_open};
use std::collections::BTreeMap;

/// The class word of a `PR head moved` fail that was accepted: the next verify result of the
/// ticket is a pass, or the ticket closes as merged, with no other fail in between. An artifact
/// of the flow, not rework.
pub const ACCEPTED_AFTER_HEAD_MOVED: &str = "accepted-after-head-moved";

/// How many tickets the section "rounds" lists.
pub const TOP_ROUNDS: usize = 5;

/// The counted messages of one issue, in comment order, with the URL of each comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketLog {
    pub ticket: TicketRef,
    pub msgs: Vec<VMsg>,
    /// Comment id to comment URL.
    pub urls: BTreeMap<u64, String>,
    /// How many of `msgs` fail only the replay window.
    pub outside_window: usize,
}

/// One message that the report lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub ticket: TicketRef,
    pub comment_id: u64,
    /// The URL of the comment.
    pub url: String,
    /// Creation time of the comment (GitHub's clock), Unix seconds.
    pub at: i64,
    /// The sender. For the JSON output only: the text report names no agent.
    pub from: String,
    /// The addressee. For the JSON output only.
    pub to: String,
}

/// The verify numbers. The rework numbers leave out the fails that are
/// [`ACCEPTED_AFTER_HEAD_MOVED`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyStats {
    /// Tickets with at least one verify result.
    pub verified: usize,
    /// Tickets whose first verify result is a pass.
    pub first_pass: usize,
    /// Tickets whose first verify result is a pass or a fail that was accepted.
    pub first_pass_or_accepted: usize,
    pub tickets_with_fail: usize,
    pub fails: usize,
    /// Tickets with at least one fail that is rework.
    pub rework_tickets: usize,
    /// Tickets with two or more fails that are rework: the work went back more than once.
    pub repeat_rework_tickets: usize,
    /// Fails that are rework.
    pub rework_fails: usize,
    /// Verify results that are a pass.
    pub passes: usize,
    /// Passes whose local-run line the tool wrote (`verify --run-check`): a machine ran the
    /// command part of the Gate, not a model.
    pub tool_run_passes: usize,
}

/// The tickets of one kind of Gate, and how their first verify went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GateRow {
    pub tickets: usize,
    /// Tickets with at least one verify result.
    pub verified: usize,
    /// Tickets whose first verify result is a pass.
    pub first_pass: usize,
}

/// The tickets by the kind of their signed Gate (the `gate:` line of the latest assignment; the
/// issue body is not read). It answers how much of the work a machine can decide: the headless
/// coordinator verifies and merges only a ticket whose Gate is `ci`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GateStats {
    /// The Gate is exactly `ci`: CI alone decides.
    pub ci_only: GateRow,
    /// The Gate is `checks: a, b`: named checks of AUTHORITY.md that the tool runs.
    pub checks: GateRow,
    /// Any other Gate: a command, a check by hand, a second condition.
    pub other: GateRow,
    /// No signed gate line (an assignment of an old binary).
    pub unsigned: GateRow,
}

/// A tag has this many review fails that are rework, or more: a repeated fault.
pub const REPEATED_FROM: usize = 3;

// The thresholds of the section "Suggestions" (spec/retro#suggestions). Each is a threshold for
// a look, not a statistical test, like `REPEATED_FROM`.

/// A suggestion that rests on fails, questions or tickets that came back needs this many
/// different tickets: one ticket that fails three times is a problem of the ticket, not of the
/// line.
pub const SUGGEST_TICKETS_FROM: usize = 2;
/// A period with fewer tickets with a verify result gives no `rule-review`, `slow-step`,
/// `comes-back` or `mode-holds-up-badly`.
pub const SUGGEST_VERIFIED_FROM: usize = 5;
/// `rule-review` compares the rate of fails before and after a rule only when each window has
/// this many tickets with a verify result.
pub const RULE_REVIEW_VERIFIED_FROM: usize = 5;
/// The days from `since` to `review` in a draft of `rules:`.
pub const RULE_REVIEW_DAYS: i64 = 30;
/// `check-flaky`: a check with flaky fails on this many commits, or more.
pub const FLAKY_FROM: usize = 2;
/// `slow-step`: a spread of this many tickets, or more.
pub const SLOW_SPREAD_FROM: usize = 5;
/// `slow-step`: the 90th percentile of assignment to the first `done` is over this many hours.
pub const SLOW_TO_DONE_HOURS: i64 = 48;
/// `slow-step`: the 90th percentile of the first `done` to the close is over this many hours.
pub const SLOW_TO_CLOSE_HOURS: i64 = 24;
/// `comes-back` and `mode-holds-up-badly`: this percentage of the merged tickets of a group or
/// a mode came back, or more.
pub const BACK_PERCENT: usize = 20;
/// `mode-holds-up-badly`: a review mode with this many merged tickets, or more.
pub const MODE_MERGED_FROM: usize = 5;
/// `untagged-fails`: this many review fails without a tag, or more (and half of all review
/// fails that are rework, or more).
pub const UNTAGGED_FROM: usize = 3;
/// The text prints at most this many suggestions; `--json` lists all.
pub const SUGGESTIONS_IN_TEXT: usize = 10;

/// The review fails of one tag ([`crate::protocol::acts::review_tag`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRow {
    pub tag: String,
    pub events: Vec<Event>,
}

/// The review fails by tag: what kind of fault came back, and how often.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    /// Every tag with a fail, most fails first; tags with the same count in name order.
    pub rows: Vec<TagRow>,
    /// Review fails that are rework and have no tag.
    pub untagged: usize,
    /// Those fails, in ticket order and then comment order: `untagged` of them.
    pub untagged_events: Vec<Event>,
}

/// One entry of `rules:` of AUTHORITY.md, as the caller passes it: plain data. crewboard
/// enforces nothing from it; the section "Rules" shows the review fails of `tag` before and
/// after `since`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDef {
    /// The review-fail tag that the rule answers.
    pub tag: String,
    /// The start of the UTC day the rule took effect, Unix seconds.
    pub since: i64,
    /// The start of the UTC day to look again, Unix seconds.
    pub review: i64,
    /// Owner text: the evidence.
    pub evidence: String,
    /// Owner text: when the rule is removed.
    pub retire_when: String,
    /// Owner text: the rule in one sentence.
    pub rule: String,
}

/// One window of a rule: the review fails of its tag that are rework, and the tickets with a
/// verify result, in the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleWindow {
    /// The first second of the window, Unix seconds.
    pub from: i64,
    /// The end of the window: the first second after it for the window before the rule; the
    /// time of the report for the window after it, which also counts a later comment (a clock
    /// of GitHub that is ahead).
    pub to: i64,
    /// The start of the read cut the window: without the cut it would start earlier.
    pub cut: bool,
    /// The review fails of the tag that are rework, in the window.
    pub fails: Vec<Event>,
    /// The tickets with at least one verify result (a pass or a fail of any kind) in the window.
    pub verified: usize,
}

impl RuleWindow {
    /// The window holds no second: the rule is not in effect yet, or the read starts after it.
    pub fn is_empty(&self) -> bool {
        self.from >= self.to
    }
}

/// A rule of `rules:` with its two windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRow {
    pub def: RuleDef,
    /// The time of the report is on or after the day of `review`.
    pub review_due: bool,
    /// The time of the report is on or after the day of `since`: the rule is in effect.
    pub started: bool,
    pub before: RuleWindow,
    pub after: RuleWindow,
}

/// The section "Rules".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// Why `rules:` was not read: the read of AUTHORITY.md failed, or its front matter is
    /// refused. `None`: it was read (it may have no entry).
    pub unread: Option<String>,
    /// Print the reason of `unread` in the text: the file has a line `rules:`.
    pub unread_shown: bool,
    /// One row per entry, in the order of the file.
    pub rows: Vec<RuleRow>,
}

/// The two windows of a rule that started at `since` (spec/retro#rules). `now` is the time of
/// the report, `read_from` the start of the read (`--since`; `None`: every comment was read).
///
/// - The window after is from `since` to `now`. Its length is `len = now - since` (0 when
///   `since` is after `now`).
/// - The window before has the same length and ends where the window after starts: from
///   `since - len` to `since`, without `since` itself. A fail at exactly `since` is after.
/// - Neither window starts before `read_from`: a window that would start earlier starts at
///   `read_from` and is marked `cut`. The report counts only what was read.
///
/// Returns `(before, after)` as `(from, to, cut)`.
pub fn rule_spans(
    since: i64,
    read_from: Option<i64>,
    now: i64,
) -> ((i64, i64, bool), (i64, i64, bool)) {
    let len = (now - since).max(0);
    let floor = read_from.unwrap_or(i64::MIN);
    let start = since - len;
    let before = (start.max(floor), since, floor > start);
    let after = (since.max(floor), now.max(since), floor > since);
    (before, after)
}

/// A check needs runs on this many commits, with no failed run and no red proof, to be listed
/// as a check that never failed. Below it, a row of passes is what a sound check shows for
/// careful work; from five commits on and not one red result, the owner asks for one proof that
/// it can fail (`--must-fail-at`). It is a constant like [`REPEATED_FROM`]: a threshold for a
/// look, not a statistical test.
pub const NEVER_FAILED_FROM: usize = 5;

/// The signed runs of one named check of `AUTHORITY.md` in one repo, by tested commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRow {
    /// The repo of the PR that the check ran on, by its current name.
    pub repo: String,
    pub name: String,
    /// The tested commits with a run that passed or failed. Each signed line without a commit
    /// counts as a commit of its own.
    pub commits: usize,
    /// The commits with a failed run: a failed verify of `tick` whose note says that this check
    /// exited with a code that shows a failure.
    pub failed: usize,
    /// The commits with a red proof: a line of a coordinator with the clause `; red at
    /// <sha12>`. The check failed on that commit first.
    pub red: usize,
    /// The commits with a flaky fail: the note of `tick` says that a run of the check passed
    /// and a later run on the same commit failed (`check_passes`). Each is also in `failed`.
    pub flaky: usize,
    /// The latest message with a run of this check.
    pub latest: Event,
}

impl CheckRow {
    /// [`NEVER_FAILED_FROM`] commits or more, no failed run and no red proof: the check may
    /// test nothing.
    pub fn never_failed(&self) -> bool {
        self.commits >= NEVER_FAILED_FROM && self.failed == 0 && self.red == 0
    }
}

/// The runs of the checks of the tool, by repo and check name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckRuns {
    /// Every check with a run in a repo of the initiative, the most commits first; then by
    /// repo and name.
    pub rows: Vec<CheckRow>,
    /// The lines of the tool that name only the count of their checks (the short form of a
    /// line that is too long): they count for no check.
    pub unnamed: usize,
}

impl CheckRuns {
    /// The rows that [`CheckRow::never_failed`] lists, in the order of `rows`.
    pub fn never_failed(&self) -> impl Iterator<Item = &CheckRow> {
        self.rows.iter().filter(|r| r.never_failed())
    }
}

/// How a verify result was judged (spec/retro#review-modes). The mode comes from lines that the
/// signed verify result already carries; no line of its own records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewMode {
    /// The tool ran the checks: the line `coordinator-local-gate: tool-run ...`, or the failure
    /// note of a check that `tick` ran ([`crate::protocol::acts::TOOL_CHECK_NOTE`]).
    Tool,
    /// The headless `tick` passed or failed a ticket whose Gate is `ci`: CI decided, nothing
    /// else ([`crate::headless::TICK_CI_NOTE`]).
    Ci,
    /// The unattended coordinator: the result carries a valid stamp `unattended: <n>/<budget>`.
    Model,
    /// Any other verify result of a coordinator: an attended coordinator. crewboard cannot tell
    /// a person from an interactive model session.
    Attended,
}

impl ReviewMode {
    /// The modes in the order of the report: from a machine check to a judgment.
    pub const ALL: [ReviewMode; 4] = [Self::Tool, Self::Ci, Self::Model, Self::Attended];

    /// The word of the mode in the report.
    pub fn word(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Ci => "ci",
            Self::Model => "model",
            Self::Attended => "attended",
        }
    }
}

/// The review mode of a verify result of a coordinator. The caller passes only a verified
/// message whose act is a verify result of a coordinator; the mode reads only its body.
///
/// When two signs apply, the first of this order wins: model, tool, ci, attended. A stamp names
/// who decided: the unattended coordinator, also when it ran the checks of the tool as a part
/// of its judgment. The report asks whether a judgment that is not a machine check holds up, so
/// such a verdict counts as `model`, not as `tool`.
pub fn review_mode(msg: &VMsg) -> ReviewMode {
    let body = &msg.body;
    if crate::protocol::acts::unattended_of(body).is_some() {
        ReviewMode::Model
    } else if crate::protocol::acts::is_tool_run_verify(body)
        || crate::protocol::acts::tool_check_failed(body).is_some()
    {
        ReviewMode::Tool
    } else if is_tick_ci_note(body) {
        ReviewMode::Ci
    } else {
        ReviewMode::Attended
    }
}

/// Is the note of `body` the note of `tick` for a Gate `ci`, and nothing more? The last line of
/// the body (blank lines at the end left out) is `note: <TICK_CI_NOTE>`, and the body has no
/// other line with the key `note`. A note of more lines does not match.
fn is_tick_ci_note(body: &str) -> bool {
    let is_note = |l: &str| l.split_once(':').is_some_and(|(k, _)| k.trim() == "note");
    let want = format!("note: {}", crate::headless::TICK_CI_NOTE);
    body.trim_end().lines().last() == Some(want.as_str())
        && body.lines().filter(|l| is_note(l)).count() == 1
}

/// The numbers of one review mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeRow {
    pub mode: ReviewMode,
    /// Verify results of this mode that are a pass.
    pub passes: usize,
    /// Verify results of this mode that are a fail.
    pub fails: usize,
    /// Merged tickets whose merge relied on a pass of this mode ([`Outcome::merged`]).
    pub merged: usize,
    /// Those of `merged` that came back after the merge ([`Outcome::came_back`]).
    pub came_back: usize,
    /// Those of `merged` that a commit of the default branch reverts ([`Reverted::reverts`]).
    pub reverted: usize,
    /// Those of `merged` that came back, or that a commit reverts, or both: each ticket once.
    pub came_back_or_reverted: usize,
}

/// The verify results by review mode, and the merged tickets by the mode of the pass that the
/// merge relied on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewModes {
    /// One row per mode, in the order of [`ReviewMode::ALL`]. Empty: the period has no verify
    /// result.
    pub rows: Vec<ModeRow>,
    /// Merged tickets whose merge relied on no pass: no pass before the first merge, or a fail
    /// that is rework after the latest pass.
    pub merged_without_pass: usize,
    /// Of those, the tickets that came back and the tickets that a commit reverts.
    pub without_pass_came_back: usize,
    pub without_pass_reverted: usize,
    /// Reverted tickets ([`Reverted::reverts`]) whose reverted merge is not their first merge.
    /// The mode of a ticket is the mode of the pass of its first merge, so such a revert counts
    /// under no mode. With it, the rows add up to the numbers of [`Outcome`].
    pub reverted_later_merge: usize,
}

/// One step of the section "Expected and received": what the step before it made due, and how
/// much of it arrived. `expected - received` is the gap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpectRow {
    pub expected: usize,
    pub received: usize,
    /// The part of the gap whose ticket has not ended: for each such ticket, the message that
    /// still waits for its answer. The rest of the gap is on tickets that ended.
    pub waiting: Vec<Event>,
}

impl ExpectRow {
    /// The expected items that did not arrive.
    pub fn missing(&self) -> usize {
        self.expected - self.received
    }

    /// Count one expected item. `got`: it arrived. `open`: its ticket has not ended. `last`:
    /// the message that waits for it.
    fn add(&mut self, got: bool, open: bool, last: Option<&Event>) {
        self.expected += 1;
        if got {
            self.received += 1;
        } else if open {
            self.waiting.extend(last.cloned());
        }
    }
}

/// What each step of the flow expected, against what arrived (spec/retro#expected-and-received).
/// A silent agent leaves a gap here: it does not make the work look complete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpectedReceived {
    /// Assigned tickets, and those with a `done` of the assignee. A waiting ticket waits since
    /// its latest assignment.
    pub done: ExpectRow,
    /// Each `done`, and those that a verify result of a coordinator answers: a verify result
    /// after it and before the next `done`. A `done` that the next `done` replaced before any
    /// verify result is not expected. A waiting ticket waits since its latest `done`.
    pub verify: ExpectRow,
    /// Tickets whose latest verify result is a pass (a fail that is
    /// [`ACCEPTED_AFTER_HEAD_MOVED`] left out, as in "Review modes") and comes after the latest
    /// `done`, and those with a close after that pass that says the PR is merged, or a drop that
    /// records a merged PR. A pass before the latest `done` is for an earlier head: no merge is
    /// expected. A waiting ticket waits since that pass.
    pub merge: ExpectRow,
}

/// The fails of one class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassRow {
    pub class: &'static str,
    pub events: Vec<Event>,
}

/// One ticket of the section "rounds": its verify fails that are rework.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub ticket: TicketRef,
    pub fails: usize,
    /// The latest of these fails.
    pub latest: Event,
}

/// Where work stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Andon {
    pub questions_owner: Vec<Event>,
    /// Those of `questions_owner` that a coordinator posted at the round limit
    /// (spec/tickets#round-limit): the fixed first line says so.
    pub round_limit_stops: Vec<Event>,
    pub questions_coordinator: Vec<Event>,
    /// Questions to a named agent or to all.
    pub questions_other: Vec<Event>,
    pub blocked: Vec<Event>,
    pub parked: Vec<Event>,
    /// The question to the owner that is still open, of each ticket that has not ended.
    pub open_questions: Vec<Event>,
}

/// The mentions of one refusal id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalRow {
    pub rule: &'static str,
    pub events: Vec<Event>,
}

/// The spread of a duration over tickets, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spread {
    pub tickets: usize,
    pub median_s: i64,
    pub p90_s: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flow {
    /// Every reassign notice.
    pub reassigns: Vec<Event>,
    pub reassigned_tickets: usize,
    /// The drop notice of each ticket that ended in Dropped.
    pub dropped: Vec<Event>,
    /// Those of `dropped` whose notice records a merged PR (the lines `pr:` and
    /// `merge-commit:`): the work was delivered, but the merge gave no Done.
    pub dropped_merged: Vec<Event>,
    /// The close of each ticket that has ended, by kind ([`close_word`]).
    pub closes: BTreeMap<&'static str, usize>,
    pub late_notes: Vec<Event>,
    /// From the first assignment to the first `done`.
    pub assign_to_done: Option<Spread>,
    /// From the first `done` to the close that made the ticket Done.
    pub done_to_close: Option<Spread>,
    /// The tickets at or above the 90th percentile of `assign_to_done`: the first `done` of
    /// each, the longest time first.
    pub assign_to_done_slow: Vec<Event>,
    /// The tickets at or above the 90th percentile of `done_to_close`: the close of each, the
    /// longest time first.
    pub done_to_close_slow: Vec<Event>,
}

/// A merge that the signed log of a ticket records: the lines `pr:` and `merge-commit:` of the
/// note of a merge, of a close after an owner merge, or of a drop with a merged PR. A note of a
/// merge without a `pr:` line (`close --verified`) takes the PR of the latest `done` before it.
/// A close with no PR and no merge commit gives no `MergedRef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedRef {
    /// The close note.
    pub close: Event,
    /// The repo of the PR, as the message names it (it may be a former name); the repo of the
    /// ticket when no PR is known.
    pub repo: String,
    /// The number of the PR.
    pub pr: Option<u64>,
    /// The full sha of the merge commit, in lower case. `None` when the note has no sha
    /// (`merge-commit: unknown`).
    pub merge_commit: Option<String>,
    /// From when on a commit can revert this merge: the creation time of the latest `done`
    /// before the close note, or of the close note when the log has no `done` before it.
    pub since: i64,
}

/// The names of the repos of the initiative. Plain data of the config, so this module needs
/// no config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoNames {
    /// The repos of the initiative, by their current names.
    pub repos: Vec<String>,
    /// A former name of a repo, and its current name.
    pub former: Vec<(String, String)>,
}

impl RepoNames {
    /// The current name of the repo that `name` names, in the spelling of `repos`. `None`:
    /// `name` is no repo of the initiative.
    pub fn current(&self, name: &str) -> Option<&str> {
        let name = self
            .former
            .iter()
            .find(|(old, _)| crate::base::same_repo(old, name))
            .map_or(name, |(_, now)| now.as_str());
        self.repos
            .iter()
            .find(|r| crate::base::same_repo(r, name))
            .map(String::as_str)
    }
}

/// The commits of the default branch of `repo` that the report needs: those from `since` on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The current name of the repo.
    pub repo: String,
    /// The earliest [`MergedRef::since`] of the merges in this repo.
    pub since: i64,
}

/// One commit of the default branch of a repo, as the caller read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseCommit {
    pub sha: String,
    /// The commit time, Unix seconds.
    pub at: i64,
    pub message: String,
}

/// Why the commits of a repo are not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFault {
    /// The list is longer than the caller reads.
    Cut,
    /// The read failed. The text is a short cause (`HTTP 404`, `bad answer`).
    Failed(String),
}

/// What the caller read for one [`Window`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCommits {
    /// The repo of the window.
    pub repo: String,
    pub commits: Result<Vec<BaseCommit>, ReadFault>,
}

/// A repo whose commits are not known: its merged tickets are in no number of [`Reverted`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub repo: String,
    pub fault: ReadFault,
    /// The start of the window.
    pub since: i64,
}

/// A merged ticket whose merge a later commit reverts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revert {
    /// The close note whose merge is reverted.
    pub close: Event,
    /// The commit that reverts it: the earliest one.
    pub sha: String,
    pub at: i64,
}

/// The merged tickets that a commit of the default branch reverts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reverted {
    /// Merged tickets with a [`MergedRef`] in a repo whose commits were read: the tickets
    /// that a revert was looked up for.
    pub known: usize,
    /// Merged tickets whose every [`MergedRef`] is in a repo that is none of the initiative:
    /// not looked up.
    pub outside: usize,
    /// The repos with a merge whose commits were not read. Empty: every needed repo was read.
    pub unread: Vec<Unread>,
    /// At most one per ticket, in ticket order.
    pub reverts: Vec<Revert>,
}

impl Reverted {
    /// The commits of every repo with a merge were read.
    pub fn read(&self) -> bool {
        self.unread.is_empty()
    }
}

/// Whether merged work was right, and how much the owner had to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Merged tickets: tickets with at least one close that says the PR is merged, or with a
    /// drop whose note records a merged PR.
    pub merged: usize,
    /// For each merged ticket that was opened again after such a close: the first message that
    /// opened it.
    pub came_back: Vec<Event>,
    pub reverted: Reverted,
    /// Tickets with at least one owner comment after their first assignment.
    pub owner_touched: usize,
    /// The owner comments per ticket of `owner_touched`. The values of this [`Spread`] are
    /// counts, not seconds.
    pub owner_comments: Option<Spread>,
    /// The seconds from a question to the owner to the first message that closes it. One value
    /// per answered question: `Spread::tickets` is the number of questions.
    pub owner_wait: Option<Spread>,
    /// Each answered question to the owner, with the seconds of its wait: the values of
    /// `owner_wait`, in ticket order and then comment order.
    pub owner_waited: Vec<(Event, i64)>,
    /// The tickets with a signed origin line (spec/tickets#origin-links).
    pub origins: Origins,
}

/// One ticket with a signed origin: the event is its latest assignment, which signs the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginLink {
    pub event: Event,
    /// The ticket that the signed line names.
    pub origin: TicketRef,
    /// Whether that ticket is a merged ticket of this report ([`Outcome::merged`]). `None`:
    /// it is no ticket of the report (its log is not in the read, for example before
    /// `--since`, or it has no signed assignment).
    pub merged: Option<bool>,
}

/// The tickets of the report by their signed origin line. The latest assignment decides, as for
/// the Gate. A ticket without an `origin:` line is in neither list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origins {
    /// `origin: repairs <ticket>`: the ticket repairs the change of another ticket.
    pub repairs: Vec<OriginLink>,
    /// `origin: found-during <ticket>`: the work was found during another ticket.
    pub found_during: Vec<OriginLink>,
}

impl Origins {
    /// The repairs of a ticket that is a merged ticket of the report.
    pub fn repairs_merged(&self) -> usize {
        self.repairs
            .iter()
            .filter(|l| l.merged == Some(true))
            .count()
    }

    /// The repairs of a ticket that is no ticket of the report: not known whether it merged.
    pub fn repairs_unknown(&self) -> usize {
        self.repairs.iter().filter(|l| l.merged.is_none()).count()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Tickets: issues with a signed assignment of a coordinator.
    pub tickets: usize,
    /// Tickets with at least one `done` of the assignee.
    pub delivered: usize,
    /// Each step against the step before it: the section "Expected and received".
    pub expected: ExpectedReceived,
    /// The counted messages of the tickets.
    pub messages: usize,
    /// How many of them fail only the replay window (a wrong clock, not a copy).
    pub outside_window: usize,
    /// Creation time of the first and of the last counted message.
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub verify: VerifyStats,
    pub gates: GateStats,
    /// Only classes with a fail, in the order of [`FailClass::ALL`].
    pub classes: Vec<ClassRow>,
    /// The review fails by the tag of their note.
    pub tags: Tags,
    pub rounds: Vec<Round>,
    pub andon: Andon,
    /// Only rule ids with a mention, most mentions first.
    pub refusals: Vec<RefusalRow>,
    pub flow: Flow,
    /// Merged work without an assignment: the drop notice with a merged PR of each issue that
    /// ended in Dropped and that no coordinator assigned. Such an issue is no ticket, so it
    /// is in no other number.
    pub merged_unassigned: Vec<Event>,
    pub outcome: Outcome,
    /// The runs of the checks of the tool: the section "Checks that never failed".
    pub checks: CheckRuns,
    /// The verify results and the merged tickets by review mode: the section "Review modes".
    pub review_modes: ReviewModes,
    /// The rules of AUTHORITY.md with their tag before and after: the section "Rules". The
    /// caller fills it with [`Folded::rules`].
    pub rules: Rules,
    /// The merged tickets by the kind of their Gate and by their repo, with the tickets that
    /// came back, were reverted or have a ticket that repairs them. The base of the suggestion
    /// `comes-back`.
    pub groups: Vec<GroupRow>,
    /// The section "Suggestions". The caller fills it with [`suggest::suggestions`], after
    /// `rules`.
    pub suggestions: Vec<suggest::Suggestion>,
}

/// How the merged tickets are grouped for [`GroupRow`]: crewboard has no ticket type, so the
/// kind of the signed Gate and the repo of the ticket are the groups.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// The kind of the Gate of the latest assignment: `ci`, `checks`, `other` or `unsigned`, as
    /// in [`GateStats`].
    Gate(&'static str),
    /// The repo of the ticket, by its current name.
    Repo(String),
}

impl Group {
    /// The group in the words of the report: `Gate ci`, `repo a/b`.
    pub fn text(&self) -> String {
        match self {
            Self::Gate(kind) => format!("Gate {kind}"),
            Self::Repo(repo) => format!("repo {repo}"),
        }
    }
}

/// One merged ticket of a group that came back, was reverted or has a ticket that repairs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackTicket {
    pub ticket: TicketRef,
    /// The message that opened it again ([`Outcome::came_back`]), the close note whose merge a
    /// commit reverts, and the assignment of each ticket that repairs it, in this order.
    pub events: Vec<Event>,
}

/// The merged tickets of one group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRow {
    pub group: Group,
    /// The merged tickets of the group ([`Outcome::merged`]).
    pub merged: usize,
    /// Those that came back, were reverted or have a repair, in ticket order.
    pub back: Vec<BackTicket>,
}

/// The word of a close kind in the report.
pub fn close_word(k: CloseKind) -> &'static str {
    match k {
        CloseKind::Verified => "verified",
        CloseKind::Merged => "merged",
        CloseKind::OwnerMerged => "owner-merged",
        CloseKind::Judgment => "judgment",
        CloseKind::Dropped => "dropped",
    }
}

/// A close that says the PR is merged.
fn is_merge_close(k: CloseKind) -> bool {
    matches!(
        k,
        CloseKind::Verified | CloseKind::Merged | CloseKind::OwnerMerged
    )
}

/// The median (the mean of the two middle values for an even count) and the 90th percentile
/// (nearest rank: the value at position `ceil(0.9 n)`) of `values`. `None` for no value.
pub fn spread(values: &[i64]) -> Option<Spread> {
    let mut v = values.to_vec();
    v.sort_unstable();
    let n = v.len();
    if n == 0 {
        return None;
    }
    let median_s = if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2
    };
    Some(Spread {
        tickets: n,
        median_s,
        p90_s: v[(9 * n).div_ceil(10) - 1],
    })
}

/// The refusal ids of the catalog that `body` names as a whole word, in catalog order, each
/// once. A longer word that contains an id (`xdone-needs-pr`, `done-needs-pr-2`) is no mention.
pub fn refusals_mentioned(body: &str) -> Vec<&'static str> {
    let part_of_word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    ids::ALL
        .iter()
        .map(|id| id.as_str())
        .filter(|id| {
            body.match_indices(id).any(|(at, _)| {
                let before = body[..at].chars().next_back();
                let after = body[at + id.len()..].chars().next();
                !before.is_some_and(part_of_word) && !after.is_some_and(part_of_word)
            })
        })
        .collect()
}

/// One verify result of a ticket.
struct Verified {
    pass: bool,
    /// The classes of a fail ([`fail_classes`]); empty for a pass.
    classes: Vec<FailClass>,
    /// A `PR head moved` fail that was accepted: not rework.
    accepted: bool,
    /// The tag of a review fail.
    tag: Option<String>,
    /// A pass whose local-run line the tool wrote.
    tool_run: bool,
    mode: ReviewMode,
    event: Event,
}

/// What the log of one ticket says. Every list is in comment order.
#[derive(Default)]
struct TicketFacts {
    /// Creation time of the first assignment.
    assigned: Option<i64>,
    /// The signed Gate of the latest assignment; `None`: no signed gate line.
    gate: Option<crate::headless::Gate>,
    /// The signed origin of the latest assignment; `None`: no readable `origin:` line.
    origin: Option<crate::rules::origin::Origin>,
    /// The latest assignment of a coordinator.
    assignment: Option<Event>,
    /// Each `done` of the assignee.
    dones: Vec<Event>,
    verifies: Vec<Verified>,
    closes: Vec<(CloseKind, Event)>,
    /// The comment ids of the drop notices that record a merged PR.
    drops_with_pr: Vec<u64>,
    reassigns: Vec<Event>,
    late: Vec<Event>,
    questions_owner: Vec<Event>,
    /// The questions of the round limit: of a coordinator, with the fixed first line.
    round_limit_stops: Vec<Event>,
    questions_coordinator: Vec<Event>,
    questions_other: Vec<Event>,
    blocked: Vec<Event>,
    parked: Vec<Event>,
    refusals: Vec<(&'static str, Event)>,
    /// A close says that the PR is merged, or a drop note records a merged PR.
    merged: bool,
    /// What the notes of those closes record.
    merge_refs: Vec<MergedRef>,
    /// The first message that opened the ticket again after such a close.
    came_back: Option<Event>,
    /// The first such close: how many verify results came before it (the merge relied on
    /// them), and its comment id.
    first_merge: Option<(usize, u64)>,
    /// The headerless comments of the owner from the first assignment on.
    owner_comments: usize,
    /// For each answered question to the owner: the question, and the seconds to the message
    /// that closed it.
    owner_waits: Vec<(Event, i64)>,
    /// The signed lines of the checks of the tool, in comment order.
    check_runs: Vec<CheckRun>,
}

/// One signed line about a run of the checks of the tool.
struct CheckRun {
    /// The repo of the PR of the message, as the message names it; the repo of the ticket when
    /// the message names no PR.
    repo: String,
    /// The checks of the line. Empty: the line names only their count.
    names: Vec<String>,
    /// The tested commit: its first 12 hex digits, in lower case. `None`: the line names none.
    sha: Option<String>,
    /// A failed run (the note of `tick`); else every check of the line passed.
    failed: bool,
    /// The failed run came after a run that passed on the same commit.
    flaky: bool,
    /// A red proof that counts: the clause `; red at <sha12>` in a line of a coordinator.
    red: bool,
    event: Event,
}

/// The repo of the PR that a message names; the repo of the ticket when it names none.
fn pr_repo(log: &TicketLog, m: &VMsg) -> String {
    kv(&m.body, "pr")
        .and_then(|u| pr_of(&u))
        .map_or_else(|| log.ticket.repo.to_string(), |(repo, _)| repo)
}

/// The first 12 hex digits of a commit, in lower case: the form of the line of the tool.
fn sha12(sha: &str) -> String {
    sha.chars()
        .take(12)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The runs of the checks that a signed message carries: the local-run line of the tool
/// (`line`) and the note of `tick` for a check that did not pass (`fail_note`, only in a
/// verify fail). The caller passes the line `local-gate:` of a `done` of the assignee
/// (`done --run-check`), and the line `coordinator-local-gate:` of a verify result of a
/// coordinator, a pass or a fail. The line `local-gate:` that a verify result copies from the
/// `done` is the run of the `done`, so the caller never passes it. `red_counts`: the line is one
/// of a coordinator, whose red proof counts.
///
/// A note of a check that the time limit or a signal stopped, or whose code is the one of a
/// program that a shell could not run or find, shows nothing about the commit: it is no run.
fn check_runs_of(
    log: &TicketLog,
    m: &VMsg,
    line: Option<String>,
    fail_note: bool,
    red_counts: bool,
) -> Vec<CheckRun> {
    let mut out = Vec::new();
    if let Some(run) = line.and_then(|t| crate::protocol::acts::parse_tool_run(&t)) {
        out.push(CheckRun {
            repo: pr_repo(log, m),
            names: run.names,
            sha: run.sha.as_deref().map(sha12),
            failed: false,
            flaky: false,
            red: red_counts && run.red,
            event: event_of(log, m),
        });
    }
    if let Some(f) = fail_note
        .then(|| crate::protocol::acts::tool_check_failed(&m.body))
        .flatten()
        .filter(|f| f.failed())
    {
        out.push(CheckRun {
            repo: pr_repo(log, m),
            names: vec![f.name],
            sha: f.sha.as_deref().map(sha12),
            failed: true,
            flaky: f.flaky,
            red: false,
            event: event_of(log, m),
        });
    }
    out
}

/// One step of a ticket that the artifact rule reads, in comment order. A `done` is no step:
/// the dev agent runs it again for the new head, and that is no rework.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The index of the verify result in `TicketFacts::verifies`.
    Fail(usize),
    Pass,
    /// A close; `true` when it says the PR is merged, or is a drop whose note records a merged
    /// PR.
    Close(bool),
}

fn event_of(log: &TicketLog, m: &VMsg) -> Event {
    Event {
        ticket: log.ticket.clone(),
        comment_id: m.comment_id,
        url: log.urls.get(&m.comment_id).cloned().unwrap_or_default(),
        at: m.created,
        from: match &m.sender {
            Sender::Agent { name, .. } => name.clone(),
            Sender::Owner => "owner".to_string(),
        },
        to: m.to.clone(),
    }
}

/// Fold the messages of one issue. Without `assigned`, no coordinator assigned it: it is no
/// ticket of the report.
fn facts_of(log: &TicketLog) -> TicketFacts {
    let mut f = TicketFacts::default();
    let mut assignee: Option<&str> = None;
    // The ticket has ended (Done or Dropped), as `fold_ticket` tracks it: an owner move or a
    // later coordinator act opens it again.
    let mut closed = false;
    let mut steps: Vec<Step> = Vec::new();
    // The questions to the owner that no message has closed yet.
    let mut asked: Vec<Event> = Vec::new();
    // The latest `done` of the assignee so far: its creation time and its PR.
    let mut last_done: Option<Delivery> = None;
    for m in &log.msgs {
        if closes_question(m) {
            f.owner_waits.extend(asked.drain(..).map(|q| {
                let wait = (m.created - q.at).max(0);
                (q, wait)
            }));
        }
        // a message that opens the ticket again: after a merge, the work came back
        let opens = |f: &mut TicketFacts, closed: &mut bool| {
            if *closed && f.merged && f.came_back.is_none() {
                f.came_back = Some(event_of(log, m));
            }
            *closed = false;
        };
        let Sender::Agent { name, role } = &m.sender else {
            // the talk before the first assignment is not work on the ticket
            f.owner_comments += usize::from(f.assigned.is_some());
            if let Ok(Some(OwnerCommand::Move { .. })) = owner_cmd::parse(&m.body) {
                opens(&mut f, &mut closed);
            }
            continue;
        };
        let coordinator = *role == Role::Coordinator;
        let act = m.act();
        if coordinator {
            match act {
                Act::Closed(_) => closed = true,
                Act::BoardAnnounce
                | Act::Assignment { .. }
                | Act::Reassigned
                | Act::Verify { pass: false } => opens(&mut f, &mut closed),
                _ => {}
            }
        }
        // the assignee of a ticket that has not ended
        let by_assignee = !closed && assignee == Some(name.as_str());
        let ev = || event_of(log, m);
        match (m.kind, act) {
            (_, Act::Assignment { gate, origin, .. }) if coordinator => {
                f.assigned.get_or_insert(m.created);
                f.assignment = Some(ev());
                // the latest assignment decides, as for the headless coordinator
                f.gate = gate.as_deref().map(crate::headless::Gate::parse);
                f.origin = origin
                    .as_deref()
                    .and_then(crate::rules::origin::parse_signed);
                assignee = Some(m.to.as_str());
            }
            (_, Act::Reassigned) if coordinator => {
                assignee = None;
                f.reassigns.push(ev());
            }
            (_, Act::Verify { pass }) if coordinator => {
                steps.push(if pass {
                    Step::Pass
                } else {
                    Step::Fail(f.verifies.len())
                });
                f.verifies.push(Verified {
                    pass,
                    classes: if pass {
                        Vec::new()
                    } else {
                        fail_classes(&m.body)
                    },
                    accepted: false,
                    tag: if pass {
                        None
                    } else {
                        crate::protocol::acts::review_tag(&m.body)
                    },
                    tool_run: pass && crate::protocol::acts::is_tool_run_verify(&m.body),
                    mode: review_mode(m),
                    event: ev(),
                });
                // a fail can carry the passed checks of the tool too (CI red, head moved)
                let line = kv(&m.body, "coordinator-local-gate");
                f.check_runs
                    .extend(check_runs_of(log, m, line, !pass, true));
            }
            (_, Act::Closed(k)) if coordinator => {
                f.closes.push((k, ev()));
                let drop_with_pr = k == CloseKind::Dropped && dropped_merged_pr(&m.body).is_some();
                steps.push(Step::Close(is_merge_close(k) || drop_with_pr));
                if drop_with_pr {
                    f.drops_with_pr.push(m.comment_id);
                }
                if is_merge_close(k) || drop_with_pr {
                    f.merged = true;
                    f.first_merge
                        .get_or_insert((f.verifies.len(), m.comment_id));
                    f.merge_refs.extend(merged_ref(
                        log,
                        ev(),
                        &m.body,
                        last_done.as_ref(),
                        is_merge_close(k),
                    ));
                }
            }
            // a late note is a report to the owner, of the coordinator or of a dev agent
            // (`ops::late::late_info_exists`)
            (_, Act::Late { .. }) if m.to == "owner" => f.late.push(ev()),
            (Some(Kind::Done), _) if by_assignee && parse_evidence(&m.body).is_some() => {
                f.dones.push(ev());
                // the red proof of a dev is the maker's own claim: only a coordinator line's counts
                let line = kv(&m.body, "local-gate");
                f.check_runs
                    .extend(check_runs_of(log, m, line, false, false));
                last_done = Some(Delivery {
                    at: m.created,
                    pr: parse_evidence(&m.body).and_then(|e| pr_of(&e.pr)),
                });
            }
            (Some(Kind::Question), _) => match m.to.as_str() {
                "owner" => {
                    f.questions_owner.push(ev());
                    asked.push(ev());
                    if coordinator && crate::protocol::acts::round_limit_rounds(&m.body).is_some() {
                        f.round_limit_stops.push(ev());
                    }
                }
                "coordinator" => f.questions_coordinator.push(ev()),
                _ => f.questions_other.push(ev()),
            },
            // `take --interrupt` parks the ticket that the agent itself works on
            (Some(Kind::Blocked), Act::Parked { .. }) if by_assignee => f.parked.push(ev()),
            // a park text of anyone else is a plain `blocked` message
            (Some(Kind::Blocked), _) => f.blocked.push(ev()),
            _ => {}
        }
        if *role == Role::Dev
            && matches!(m.kind, Some(Kind::Question | Kind::Blocked | Kind::Report))
        {
            f.refusals
                .extend(refusals_mentioned(&m.body).into_iter().map(|id| (id, ev())));
        }
    }
    mark_accepted(&mut f.verifies, &steps);
    f
}

/// At least this many hex digits of a commit message name a merge commit.
pub const MIN_SHA_PREFIX: usize = 12;

fn is_sha(s: &str) -> bool {
    s.len() >= MIN_SHA_PREFIX && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// The repo and the number of a PR URL (`.../<owner>/<repo>/pull/<n>`). The host is not checked:
/// the note is signed, and only the repo and the number are compared.
fn pr_of(url: &str) -> Option<(String, u64)> {
    let mut parts = url.trim().trim_end_matches('/').rsplit('/');
    let number = parts.next()?.parse().ok()?;
    if parts.next()? != "pull" {
        return None;
    }
    let (repo, owner) = (parts.next()?, parts.next()?);
    (!repo.is_empty() && !owner.is_empty()).then(|| (format!("{owner}/{repo}"), number))
}

/// A `done` of the assignee: its creation time, and the repo and the number of its PR.
struct Delivery {
    at: i64,
    pr: Option<(String, u64)>,
}

/// What the close note `body` records about the merge. `delivery` is the latest `done` before
/// the note: the window starts there. With `pr_of_delivery`, a note without a `pr:` line takes
/// the PR of that `done`.
fn merged_ref(
    log: &TicketLog,
    close: Event,
    body: &str,
    delivery: Option<&Delivery>,
    pr_of_delivery: bool,
) -> Option<MergedRef> {
    let pr = kv(body, "pr")
        .and_then(|url| pr_of(&url))
        .or_else(|| delivery.filter(|_| pr_of_delivery)?.pr.clone());
    let merge_commit = kv(body, "merge-commit")
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| is_sha(s));
    if pr.is_none() && merge_commit.is_none() {
        return None;
    }
    Some(MergedRef {
        since: delivery.map_or(close.at, |d| d.at.min(close.at)),
        close,
        repo: pr
            .as_ref()
            .map_or_else(|| log.ticket.repo.to_string(), |(repo, _)| repo.clone()),
        pr: pr.map(|(_, n)| n),
        merge_commit,
    })
}

/// What a commit message says that the commit reverts.
#[derive(Debug, Default, PartialEq, Eq)]
struct Reverts {
    /// The hex digits after each `This reverts commit `, anywhere in the message, in lower
    /// case.
    shas: Vec<String>,
    /// The PR of each line that starts with `Reverts <owner>/<repo>#<n>`, `Reverts #<n>` or
    /// `Reverts <PR URL>`. Without a repo, the PR is in the repo of the commit.
    prs: Vec<(Option<String>, u64)>,
}

fn reverts_named(message: &str) -> Reverts {
    const BY_SHA: &str = "This reverts commit ";
    let shas = message
        .match_indices(BY_SHA)
        .map(|(at, _)| {
            message[at + BY_SHA.len()..]
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .filter(|s| is_sha(s))
        .collect();
    let prs = message
        .lines()
        .filter_map(|l| {
            let word = l
                .trim()
                .strip_prefix("Reverts ")?
                .split_whitespace()
                .next()?
                .trim_end_matches(['.', ',', ')', ':', ';']);
            if word.contains("/pull/") {
                return pr_of(word).map(|(repo, n)| (Some(repo), n));
            }
            let (repo, n) = word.split_once('#')?;
            let n = n.parse().ok()?;
            match repo {
                "" => Some((None, n)),
                r if r.contains('/') => Some((Some(r.to_string()), n)),
                _ => None,
            }
        })
        .collect();
    Reverts { shas, prs }
}

/// Does a commit of `repo`, whose message names `named`, revert the merge `r` of the same
/// repo? The sha of the message is the merge commit or a prefix of it ([`MIN_SHA_PREFIX`]
/// digits or more).
fn reverts(named: &Reverts, r: &MergedRef, repo: &str, names: &RepoNames) -> bool {
    let by_sha = r
        .merge_commit
        .as_ref()
        .is_some_and(|full| named.shas.iter().any(|s| full.starts_with(s.as_str())));
    let by_pr = r.pr.is_some_and(|n| {
        named.prs.iter().any(|(of, m)| {
            *m == n
                && of.as_ref().is_none_or(|x| {
                    names
                        .current(x)
                        .is_some_and(|c| crate::base::same_repo(c, repo))
                })
        })
    });
    by_sha || by_pr
}

/// The repos whose commits the report needs, in the order of `names.repos`: each repo of the
/// initiative with a merge, from the earliest start of such a merge.
fn windows(refs: &[&MergedRef], names: &RepoNames) -> Vec<Window> {
    names
        .repos
        .iter()
        .filter_map(|repo| {
            let since = refs
                .iter()
                .filter(|r| names.current(&r.repo) == Some(repo.as_str()))
                .map(|r| r.since)
                .min()?;
            Some(Window {
                repo: repo.clone(),
                since,
            })
        })
        .collect()
}

/// The outcome numbers. `lists` holds what the caller read for each of [`windows`]; a window
/// without a list counts as a failed read.
fn outcome(facts: &[TicketFacts], names: &RepoNames, lists: &[RepoCommits]) -> Outcome {
    let list_of = |repo: &str| lists.iter().find(|l| crate::base::same_repo(&l.repo, repo));
    // the commits that revert something, by repo
    let named: Vec<(&str, Vec<(&BaseCommit, Reverts)>)> = lists
        .iter()
        .filter_map(|l| {
            let commits = l.commits.as_ref().ok()?;
            let reverting = commits
                .iter()
                .map(|c| (c, reverts_named(&c.message)))
                .filter(|(_, n)| *n != Reverts::default())
                .collect();
            Some((l.repo.as_str(), reverting))
        })
        .collect();
    let mut out = Outcome::default();
    let refs: Vec<&MergedRef> = facts.iter().flat_map(|f| &f.merge_refs).collect();
    out.reverted.unread = windows(&refs, names)
        .into_iter()
        .filter_map(|w| {
            let fault = match list_of(&w.repo).map(|l| &l.commits) {
                Some(Ok(_)) => return None,
                Some(Err(fault)) => fault.clone(),
                None => ReadFault::Failed("no read".to_string()),
            };
            Some(Unread {
                repo: w.repo,
                fault,
                since: w.since,
            })
        })
        .collect();
    let (mut comments, mut waits) = (Vec::new(), Vec::new());
    for f in facts {
        if f.owner_comments > 0 {
            out.owner_touched += 1;
            comments.push(f.owner_comments as i64);
        }
        waits.extend(f.owner_waits.iter().map(|(_, w)| *w));
        out.owner_waited.extend(f.owner_waits.iter().cloned());
        if !f.merged {
            continue;
        }
        out.merged += 1;
        out.came_back.extend(f.came_back.clone());
        if f.merge_refs.is_empty() {
            continue;
        }
        // the merges in a repo of the initiative, each with the current name of its repo
        let inside: Vec<(&MergedRef, &str)> = f
            .merge_refs
            .iter()
            .filter_map(|r| Some((r, names.current(&r.repo)?)))
            .collect();
        if inside.is_empty() {
            out.reverted.outside += 1;
            continue;
        }
        // (the merge, the commits of its repo that revert something)
        let read: Vec<_> = inside
            .iter()
            .filter_map(|(r, repo)| {
                let (_, commits) = named
                    .iter()
                    .find(|(l, _)| crate::base::same_repo(l, repo))?;
                Some((*r, *repo, commits))
            })
            .collect();
        if read.is_empty() {
            // every merge of the ticket is in a repo that was not read
            continue;
        }
        out.reverted.known += 1;
        let earliest = read
            .iter()
            .flat_map(|(r, repo, commits)| {
                commits
                    .iter()
                    .filter(move |(_, n)| reverts(n, r, repo, names))
                    .map(move |(c, _)| (*c, *r))
            })
            .min_by_key(|(c, _)| c.at);
        if let Some((c, r)) = earliest {
            out.reverted.reverts.push(Revert {
                close: r.close.clone(),
                sha: c.sha.clone(),
                at: c.at,
            });
        }
    }
    out.owner_comments = spread(&comments);
    out.owner_wait = spread(&waits);
    out
}

/// The tickets with a signed origin. Whether a repaired ticket is merged comes from the logs of
/// this report: no read of its own. `tickets` and `facts` are in the same order. A repo is
/// compared by its current name, so a former name of the main repo is the main repo.
fn origins(tickets: &[&TicketLog], facts: &[TicketFacts], names: &RepoNames) -> Origins {
    use crate::rules::origin::OriginKind;
    let current = |t: &TicketRef| {
        names
            .current(&t.repo)
            .map_or_else(|| t.clone(), |r| TicketRef::new(r, t.issue))
    };
    let merged = |t: &TicketRef| {
        let want = current(t);
        tickets
            .iter()
            .zip(facts)
            .find(|(l, _)| current(&l.ticket) == want)
            .map(|(_, f)| f.merged)
    };
    let mut out = Origins::default();
    for f in facts {
        let (Some(o), Some(event)) = (&f.origin, &f.assignment) else {
            continue;
        };
        let link = OriginLink {
            event: event.clone(),
            origin: o.ticket.clone(),
            merged: merged(&o.ticket),
        };
        match o.kind {
            OriginKind::Repairs => out.repairs.push(link),
            OriginKind::FoundDuring => out.found_during.push(link),
        }
    }
    out
}

/// The end of a ticket: its latest close, when the log still ends there (an owner move or a
/// new assignment opens a ticket again).
fn ended_close<'a>(log: &TicketLog, f: &'a TicketFacts) -> Option<&'a (CloseKind, Event)> {
    let ended = matches!(fold_ticket(&log.msgs).status, Expected::Is(s) if s.ended());
    f.closes.last().filter(|_| ended)
}

/// The drop notice that ended the issue, when it records a merged PR.
fn ended_drop_with_pr<'a>(log: &TicketLog, f: &'a TicketFacts) -> Option<&'a Event> {
    let (kind, ev) = ended_close(log, f)?;
    (*kind == CloseKind::Dropped && f.drops_with_pr.contains(&ev.comment_id)).then_some(ev)
}

/// The artifact rule: a fail whose only class is `PR head moved` is accepted when the next
/// verify result or close after it is a pass, a close that says the PR is merged, or a drop
/// whose note records a merged PR. A fail with
/// a second class (a review text, another machine class) stays rework, and so does a fail that
/// another fail follows, or whose ticket is dropped or still open.
fn mark_accepted(verifies: &mut [Verified], steps: &[Step]) {
    for (at, step) in steps.iter().enumerate() {
        let Step::Fail(i) = *step else {
            continue;
        };
        // a fail that is a round of repair is never an artifact of the flow
        if crate::protocol::acts::counts_as_round(&verifies[i].classes) {
            continue;
        }
        verifies[i].accepted = match steps.get(at + 1) {
            Some(Step::Pass) => true,
            Some(Step::Close(merged)) => *merged,
            Some(Step::Fail(_)) | None => false,
        };
    }
}

/// The rows of the section "verify fails by class": the classes in the order of
/// [`FailClass::ALL`], with [`ACCEPTED_AFTER_HEAD_MOVED`] after `head-moved`. A fail with
/// failures of two classes is in both rows.
fn class_rows(facts: &[TicketFacts]) -> Vec<ClassRow> {
    let fails = || facts.iter().flat_map(|f| &f.verifies).filter(|v| !v.pass);
    let mut rows = Vec::new();
    for class in FailClass::ALL {
        rows.push(ClassRow {
            class: class.word(),
            events: fails()
                .filter(|v| !v.accepted && v.classes.contains(&class))
                .map(|v| v.event.clone())
                .collect(),
        });
        if class == FailClass::HeadMoved {
            rows.push(ClassRow {
                class: ACCEPTED_AFTER_HEAD_MOVED,
                events: fails()
                    .filter(|v| v.accepted)
                    .map(|v| v.event.clone())
                    .collect(),
            });
        }
    }
    rows.retain(|r| !r.events.is_empty());
    rows
}

/// A review fail that is rework: the fails that the sections "Repeated faults" and "Rules"
/// count.
fn is_review_rework(v: &Verified) -> bool {
    !v.pass && !v.accepted && v.classes.contains(&FailClass::Review)
}

/// The review fails that are rework, by tag.
fn tag_rows(facts: &[TicketFacts]) -> Tags {
    let mut by: BTreeMap<String, Vec<Event>> = BTreeMap::new();
    let mut untagged_events = Vec::new();
    for v in facts.iter().flat_map(|f| &f.verifies) {
        if !is_review_rework(v) {
            continue;
        }
        match &v.tag {
            Some(t) => by.entry(t.clone()).or_default().push(v.event.clone()),
            None => untagged_events.push(v.event.clone()),
        }
    }
    let mut rows: Vec<TagRow> = by
        .into_iter()
        .map(|(tag, events)| TagRow { tag, events })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.events.len()));
    Tags {
        rows,
        untagged: untagged_events.len(),
        untagged_events,
    }
}

fn verify_stats(facts: &[TicketFacts]) -> VerifyStats {
    let mut s = VerifyStats::default();
    for f in facts {
        let Some(first) = f.verifies.first() else {
            continue;
        };
        s.verified += 1;
        s.first_pass += usize::from(first.pass);
        s.first_pass_or_accepted += usize::from(first.pass || first.accepted);
        let fails = f.verifies.iter().filter(|v| !v.pass).count();
        let rework = f.verifies.iter().filter(|v| !v.pass && !v.accepted).count();
        s.fails += fails;
        s.rework_fails += rework;
        s.tickets_with_fail += usize::from(fails > 0);
        s.rework_tickets += usize::from(rework > 0);
        s.repeat_rework_tickets += usize::from(rework > 1);
        s.passes += f.verifies.iter().filter(|v| v.pass).count();
        s.tool_run_passes += f.verifies.iter().filter(|v| v.tool_run).count();
    }
    s
}

fn gate_stats(facts: &[TicketFacts]) -> GateStats {
    let mut s = GateStats::default();
    for f in facts {
        let row = match &f.gate {
            Some(g) if g.is_ci_only() => &mut s.ci_only,
            Some(crate::headless::Gate::Checks(_)) => &mut s.checks,
            Some(_) => &mut s.other,
            None => &mut s.unsigned,
        };
        row.tickets += 1;
        if let Some(first) = f.verifies.first() {
            row.verified += 1;
            row.first_pass += usize::from(first.pass);
        }
    }
    s
}

/// The runs of the checks of the tool, by repo, check name and tested commit. A repo of the
/// initiative counts under its current name; each repo is judged on its own, because a check of
/// the same name runs on other code there. A run in a repo outside the initiative counts
/// nowhere, as in [`Outcome`]. All runs of one check on one commit are one commit: the `done`
/// and the verify of the same head, and a second delivery of that head. A line without a commit
/// is a commit of its own.
fn check_runs(facts: &[TicketFacts], names: &RepoNames) -> CheckRuns {
    /// What the runs of one check on one commit showed.
    #[derive(Default)]
    struct OnCommit {
        failed: bool,
        red: bool,
        flaky: bool,
    }
    let mut out = CheckRuns::default();
    // (repo, name) -> (the runs by commit, the latest event)
    type Commits = BTreeMap<(Option<String>, usize), OnCommit>;
    let mut by: BTreeMap<(String, String), (Commits, Event)> = BTreeMap::new();
    for (i, run) in facts.iter().flat_map(|f| &f.check_runs).enumerate() {
        let Some(repo) = names.current(&run.repo) else {
            continue;
        };
        if run.names.is_empty() {
            out.unnamed += 1;
            continue;
        }
        // a line without a commit: its own key
        let commit = match &run.sha {
            Some(sha) => (Some(sha.clone()), 0),
            None => (None, i),
        };
        for name in &run.names {
            let (commits, latest) = by
                .entry((repo.to_string(), name.clone()))
                .or_insert_with(|| (Commits::new(), run.event.clone()));
            let c = commits.entry(commit.clone()).or_default();
            c.failed |= run.failed;
            c.red |= run.red;
            c.flaky |= run.flaky;
            if (run.event.at, run.event.comment_id) >= (latest.at, latest.comment_id) {
                *latest = run.event.clone();
            }
        }
    }
    out.rows = by
        .into_iter()
        .map(|((repo, name), (commits, latest))| CheckRow {
            repo,
            name,
            commits: commits.len(),
            failed: commits.values().filter(|c| c.failed).count(),
            red: commits.values().filter(|c| c.red).count(),
            flaky: commits.values().filter(|c| c.flaky).count(),
            latest,
        })
        .collect();
    // stable: rows with the same count stay in the order of repo and name
    out.rows.sort_by_key(|r| std::cmp::Reverse(r.commits));
    out
}

/// The tickets with the most fails that are rework, at most [`TOP_ROUNDS`]. Tickets with the
/// same count stay in ticket order.
fn rounds(logs: &[&TicketLog], facts: &[TicketFacts]) -> Vec<Round> {
    let mut out: Vec<Round> = logs
        .iter()
        .zip(facts)
        .filter_map(|(log, f)| {
            let rework: Vec<&Verified> = f
                .verifies
                .iter()
                .filter(|v| !v.pass && !v.accepted)
                .collect();
            Some(Round {
                ticket: log.ticket.clone(),
                fails: rework.len(),
                latest: rework.last()?.event.clone(),
            })
        })
        .collect();
    out.sort_by_key(|x| std::cmp::Reverse(x.fails));
    out.truncate(TOP_ROUNDS);
    out
}

fn refusal_rows(facts: &[TicketFacts]) -> Vec<RefusalRow> {
    let mut by: BTreeMap<&'static str, Vec<Event>> = BTreeMap::new();
    for (rule, ev) in facts.iter().flat_map(|f| &f.refusals) {
        by.entry(rule).or_default().push(ev.clone());
    }
    let mut rows: Vec<RefusalRow> = by
        .into_iter()
        .map(|(rule, events)| RefusalRow { rule, events })
        .collect();
    rows.sort_by_key(|x| std::cmp::Reverse(x.events.len()));
    rows
}

/// The flow numbers. `logs` and `facts` are the tickets, in the same order.
fn flow(logs: &[&TicketLog], facts: &[TicketFacts]) -> Flow {
    let mut out = Flow::default();
    let (mut to_done, mut to_close) = (Vec::new(), Vec::new());
    for (log, f) in logs.iter().zip(facts) {
        out.reassigned_tickets += usize::from(!f.reassigns.is_empty());
        out.reassigns.extend(f.reassigns.iter().cloned());
        out.late_notes.extend(f.late.iter().cloned());
        if let Some((kind, ev)) = ended_close(log, f) {
            *out.closes.entry(close_word(*kind)).or_default() += 1;
            if *kind == CloseKind::Dropped {
                out.dropped.push(ev.clone());
            }
        }
        out.dropped_merged
            .extend(ended_drop_with_pr(log, f).cloned());
        let (Some(assigned), Some(done)) = (f.assigned, f.dones.first().map(|d| d.at)) else {
            continue;
        };
        to_done.push((done - assigned, f.dones[0].clone()));
        if let Some((_, close)) = f
            .closes
            .iter()
            .find(|(k, ev)| *k != CloseKind::Dropped && ev.at >= done)
        {
            to_close.push((close.at - done, close.clone()));
        }
    }
    (out.assign_to_done, out.assign_to_done_slow) = spread_and_slow(to_done);
    (out.done_to_close, out.done_to_close_slow) = spread_and_slow(to_close);
    out
}

/// The spread of the durations, and the events whose duration is at or above its 90th
/// percentile, the longest first (ties in the order of `values`).
fn spread_and_slow(values: Vec<(i64, Event)>) -> (Option<Spread>, Vec<Event>) {
    let s = spread(&values.iter().map(|(d, _)| *d).collect::<Vec<_>>());
    let mut slow: Vec<(i64, Event)> = s.map_or_else(Vec::new, |s| {
        values.into_iter().filter(|(d, _)| *d >= s.p90_s).collect()
    });
    slow.sort_by_key(|(d, _)| std::cmp::Reverse(*d));
    (s, slow.into_iter().map(|(_, e)| e).collect())
}

fn andon(logs: &[&TicketLog], facts: &[TicketFacts]) -> Andon {
    let mut a = Andon::default();
    for (log, f) in logs.iter().zip(facts) {
        a.questions_owner.extend(f.questions_owner.iter().cloned());
        a.round_limit_stops
            .extend(f.round_limit_stops.iter().cloned());
        a.questions_coordinator
            .extend(f.questions_coordinator.iter().cloned());
        a.questions_other.extend(f.questions_other.iter().cloned());
        a.blocked.extend(f.blocked.iter().cloned());
        a.parked.extend(f.parked.iter().cloned());
        let folded = fold_ticket(&log.msgs);
        let ended = matches!(folded.status, Expected::Is(s) if s.ended());
        if let (false, Some(q)) = (ended, question_open(&log.msgs, folded.agent.as_deref())) {
            a.open_questions.push(event_of(log, q));
        }
    }
    a
}

/// The logs of a period, folded one time: the tickets with what their logs say.
pub struct Folded<'a> {
    /// The issues with a signed assignment of a coordinator.
    tickets: Vec<&'a TicketLog>,
    /// What the log of each ticket says, in the order of `tickets`.
    facts: Vec<TicketFacts>,
    merged_unassigned: Vec<Event>,
}

/// Fold `logs`: one entry per issue, each with its counted messages in comment order. An issue
/// without a signed assignment of a coordinator is no ticket and counts nowhere, with one
/// exception: its drop notice with a merged PR is in `merged_unassigned`, and only there.
pub fn fold(logs: &[TicketLog]) -> Folded<'_> {
    let (mut tickets, mut facts): (Vec<&TicketLog>, Vec<TicketFacts>) = (Vec::new(), Vec::new());
    let mut merged_unassigned = Vec::new();
    for log in logs {
        let f = facts_of(log);
        if f.assigned.is_some() {
            tickets.push(log);
            facts.push(f);
        } else {
            merged_unassigned.extend(ended_drop_with_pr(log, &f).cloned());
        }
    }
    Folded {
        tickets,
        facts,
        merged_unassigned,
    }
}

impl Folded<'_> {
    /// The merges that the logs of the tickets record: what a revert is looked up for.
    pub fn merged_refs(&self) -> Vec<&MergedRef> {
        self.facts.iter().flat_map(|f| &f.merge_refs).collect()
    }

    /// The commits that [`Folded::report`] needs: one window for each repo of the initiative
    /// with a merge. A former name counts as its current repo.
    pub fn windows(&self, names: &RepoNames) -> Vec<Window> {
        windows(&self.merged_refs(), names)
    }

    /// The report. `lists` holds what the caller read for each of [`Folded::windows`].
    pub fn report(&self, names: &RepoNames, lists: &[RepoCommits]) -> Report {
        let (tickets, facts) = (&self.tickets, &self.facts);
        let times = || {
            tickets
                .iter()
                .flat_map(|l| &l.msgs)
                .filter(|m| m.sender != Sender::Owner)
                .map(|m| m.created)
        };
        let mut outcome = outcome(facts, names, lists);
        outcome.origins = origins(tickets, facts, names);
        Report {
            groups: groups(tickets, facts, &outcome, names),
            suggestions: Vec::new(),
            tickets: tickets.len(),
            delivered: facts.iter().filter(|f| !f.dones.is_empty()).count(),
            expected: expected_received(tickets, facts),
            messages: times().count(),
            outside_window: tickets.iter().map(|l| l.outside_window).sum(),
            first: times().min(),
            last: times().max(),
            verify: verify_stats(facts),
            gates: gate_stats(facts),
            classes: class_rows(facts),
            tags: tag_rows(facts),
            rounds: rounds(tickets, facts),
            andon: andon(tickets, facts),
            refusals: refusal_rows(facts),
            flow: flow(tickets, facts),
            merged_unassigned: self.merged_unassigned.clone(),
            checks: check_runs(facts, names),
            // it reads the outcome: "came back" and "reverted" are computed one time
            review_modes: review_modes(tickets, facts, &outcome),
            outcome,
            rules: Rules::default(),
        }
    }

    /// The rows of the section "Rules": for each rule, the review fails of its tag that are
    /// rework, and the tickets with a verify result, in the two windows of [`rule_spans`].
    /// `read_from` is the start of the read (`--since`), `now` the time of the report.
    pub fn rules(&self, defs: &[RuleDef], read_from: Option<i64>, now: i64) -> Vec<RuleRow> {
        let window = |(from, to, cut): (i64, i64, bool), open_end: bool, tag: &str| {
            let inside = |at: i64| at >= from && (open_end || at < to);
            let mut fails = Vec::new();
            let mut verified = 0;
            for f in &self.facts {
                verified += usize::from(f.verifies.iter().any(|v| inside(v.event.at)));
                fails.extend(
                    f.verifies
                        .iter()
                        .filter(|v| is_review_rework(v) && v.tag.as_deref() == Some(tag))
                        .filter(|v| inside(v.event.at))
                        .map(|v| v.event.clone()),
                );
            }
            // an empty window counts nothing, also a comment of a clock that is ahead
            if from >= to {
                (fails, verified) = (Vec::new(), 0);
            }
            RuleWindow {
                from,
                to,
                cut,
                fails,
                verified,
            }
        };
        defs.iter()
            .map(|d| {
                let (before, after) = rule_spans(d.since, read_from, now);
                RuleRow {
                    review_due: now >= d.review,
                    started: now >= d.since,
                    before: window(before, false, &d.tag),
                    after: window(after, true, &d.tag),
                    def: d.clone(),
                }
            })
            .collect()
    }
}

/// The word of the kind of a Gate in [`Group::Gate`], in the buckets of [`GateStats`].
fn gate_kind(gate: Option<&crate::headless::Gate>) -> &'static str {
    match gate {
        Some(g) if g.is_ci_only() => "ci",
        Some(crate::headless::Gate::Checks(_)) => "checks",
        Some(_) => "other",
        None => "unsigned",
    }
}

/// The merged tickets by the kind of their Gate (in the order `ci`, `checks`, `other`,
/// `unsigned`) and by their repo (in name order), each group with at least one merged ticket.
/// A ticket is back when it came back after its merge, when a commit reverts one of its merges,
/// or when a ticket of the report repairs it (`origin: repairs`, [`Origins::repairs`]). `tickets`
/// and `facts` are in the same order. A repo counts by its current name.
fn groups(
    tickets: &[&TicketLog],
    facts: &[TicketFacts],
    outcome: &Outcome,
    names: &RepoNames,
) -> Vec<GroupRow> {
    let current = |t: &TicketRef| {
        names
            .current(&t.repo)
            .map_or_else(|| t.clone(), |r| TicketRef::new(r, t.issue))
    };
    // the merged tickets: (current ticket, gate kind, events that make it back)
    let mut merged: Vec<(TicketRef, &'static str, Vec<Event>)> = tickets
        .iter()
        .zip(facts)
        .filter(|(_, f)| f.merged)
        .map(|(l, f)| (current(&l.ticket), gate_kind(f.gate.as_ref()), Vec::new()))
        .collect();
    let mut add = |t: &TicketRef, e: &Event| {
        let t = current(t);
        if let Some(m) = merged.iter_mut().find(|m| m.0 == t) {
            m.2.push(e.clone());
        }
    };
    for e in &outcome.came_back {
        add(&e.ticket, e);
    }
    for r in &outcome.reverted.reverts {
        add(&r.close.ticket, &r.close);
    }
    for l in outcome
        .origins
        .repairs
        .iter()
        .filter(|l| l.merged == Some(true))
    {
        add(&l.origin, &l.event);
    }
    let mut by: BTreeMap<Group, GroupRow> = BTreeMap::new();
    for (t, kind, events) in &merged {
        for g in [Group::Gate(kind), Group::Repo(t.repo.to_string())] {
            let row = by.entry(g.clone()).or_insert_with(|| GroupRow {
                group: g,
                merged: 0,
                back: Vec::new(),
            });
            row.merged += 1;
            if !events.is_empty() {
                row.back.push(BackTicket {
                    ticket: t.clone(),
                    events: events.clone(),
                });
            }
        }
    }
    let order = |g: &Group| match g {
        Group::Gate(k) => (
            0,
            ["ci", "checks", "other", "unsigned"]
                .iter()
                .position(|x| x == k),
        ),
        Group::Repo(_) => (1, None),
    };
    let mut rows: Vec<GroupRow> = by.into_values().collect();
    // stable: the repos stay in name order
    rows.sort_by_key(|r| order(&r.group));
    for r in &mut rows {
        r.back.sort_by(|a, b| a.ticket.cmp(&b.ticket));
    }
    rows
}

/// The mode of the pass that the merge of a ticket relied on: the latest verify result before
/// the first merge close, when it is a pass. A fail that is [`ACCEPTED_AFTER_HEAD_MOVED`] is an
/// artifact of the flow: the pass before it counts. `None`: the ticket has no merge, or its
/// merge relied on no pass.
fn merging_mode(f: &TicketFacts) -> Option<ReviewMode> {
    f.verifies[..f.first_merge?.0]
        .iter()
        .rev()
        .find(|v| !v.accepted)
        .filter(|v| v.pass)
        .map(|v| v.mode)
}

/// The section "Review modes". `tickets` and `facts` are in the same order; `outcome` is the
/// outcome of the same facts. Empty when no ticket has a verify result.
fn review_modes(tickets: &[&TicketLog], facts: &[TicketFacts], outcome: &Outcome) -> ReviewModes {
    let mut out = ReviewModes::default();
    if facts.iter().all(|f| f.verifies.is_empty()) {
        return out;
    }
    // a merged ticket: the mode of its first merge, and the comment id of that close
    let by_ticket: BTreeMap<&TicketRef, (Option<ReviewMode>, Option<u64>)> = tickets
        .iter()
        .zip(facts)
        .filter(|(_, f)| f.merged)
        .map(|(log, f)| (&log.ticket, (merging_mode(f), f.first_merge.map(|x| x.1))))
        .collect();
    // "came back" is about the first merge in Outcome too
    let came_back: Vec<Option<ReviewMode>> = outcome
        .came_back
        .iter()
        .filter_map(|e| Some(by_ticket.get(&e.ticket)?.0))
        .collect();
    // a revert of a later merge has no mode
    let (reverted, later): (Vec<_>, Vec<_>) = outcome
        .reverted
        .reverts
        .iter()
        .filter_map(|r| by_ticket.get(&r.close.ticket).map(|x| (r, x)))
        .partition(|(r, (_, first))| *first == Some(r.close.comment_id));
    // each ticket once: came back, reverted, or both
    let back: Vec<Option<ReviewMode>> = outcome
        .came_back
        .iter()
        .map(|e| &e.ticket)
        .chain(reverted.iter().map(|(r, _)| &r.close.ticket))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|t| Some(by_ticket.get(t)?.0))
        .collect();
    let reverted: Vec<Option<ReviewMode>> = reverted.iter().map(|(_, x)| x.0).collect();
    let count = |list: &[Option<ReviewMode>], m: Option<ReviewMode>| {
        list.iter().filter(|x| **x == m).count()
    };
    let merged: Vec<Option<ReviewMode>> = by_ticket.values().map(|x| x.0).collect();
    let verifies = || facts.iter().flat_map(|f| &f.verifies);
    out.rows = ReviewMode::ALL
        .iter()
        .map(|&mode| ModeRow {
            mode,
            passes: verifies().filter(|v| v.pass && v.mode == mode).count(),
            fails: verifies().filter(|v| !v.pass && v.mode == mode).count(),
            merged: count(&merged, Some(mode)),
            came_back: count(&came_back, Some(mode)),
            reverted: count(&reverted, Some(mode)),
            came_back_or_reverted: count(&back, Some(mode)),
        })
        .collect();
    out.merged_without_pass = count(&merged, None);
    out.without_pass_came_back = count(&came_back, None);
    out.without_pass_reverted = count(&reverted, None);
    out.reverted_later_merge = later.len();
    out
}

/// The section "Expected and received". `tickets` and `facts` are in the same order. The order
/// of two messages of one ticket is their comment order.
fn expected_received(tickets: &[&TicketLog], facts: &[TicketFacts]) -> ExpectedReceived {
    let mut out = ExpectedReceived::default();
    for (log, f) in tickets.iter().zip(facts) {
        let open = !matches!(fold_ticket(&log.msgs).status, Expected::Is(s) if s.ended());
        out.done
            .add(!f.dones.is_empty(), open, f.assignment.as_ref());
        for (i, d) in f.dones.iter().enumerate() {
            let next = f.dones.get(i + 1).map_or(u64::MAX, |n| n.comment_id);
            let answered = f
                .verifies
                .iter()
                .any(|v| (d.comment_id + 1..next).contains(&v.event.comment_id));
            // replaced by the next `done` before any verify result: not expected
            if answered || next == u64::MAX {
                out.verify.add(answered, open, Some(d));
            }
        }
        if let Some(pass) = f
            .verifies
            .iter()
            .rev()
            .find(|v| !v.accepted)
            .filter(|v| v.pass)
            // a pass of an earlier head: the latest `done` waits for its own verify result
            .filter(|v| {
                f.dones
                    .last()
                    .is_none_or(|d| v.event.comment_id > d.comment_id)
            })
        {
            let merged = f.closes.iter().any(|(k, ev)| {
                ev.comment_id > pass.event.comment_id
                    && (is_merge_close(*k) || f.drops_with_pr.contains(&ev.comment_id))
            });
            out.merge.add(merged, open, Some(&pass.event));
        }
    }
    out
}

pub mod suggest;

#[cfg(test)]
#[path = "retro_tests.rs"]
mod tests;
