use super::*;
use crate::retro::{
    BackTicket, CheckRow, CheckRuns, Group, GroupRow, ModeRow, ReviewMode, ReviewModes, RuleDef,
    RuleRow, RuleWindow, Rules, TagRow, Tags, VerifyStats,
};

const HOUR: i64 = 3600;

fn ev(issue: u64, comment: u64) -> Event {
    ev_in("a/b", issue, comment)
}

fn ev_in(repo: &str, issue: u64, comment: u64) -> Event {
    Event {
        ticket: TicketRef::new(repo, issue),
        comment_id: comment,
        url: format!("https://github.com/{repo}/issues/{issue}#issuecomment-{comment}"),
        at: comment as i64,
        from: "agent-a@host-a".into(),
        to: "agent-b@host-b".into(),
    }
}

/// One event per issue, in this order.
fn evs(issues: &[u64]) -> Vec<Event> {
    issues
        .iter()
        .enumerate()
        .map(|(i, n)| ev(*n, n * 100 + i as u64))
        .collect()
}

/// A report with enough verified tickets for every kind, and nothing else.
fn base() -> Report {
    Report {
        verify: VerifyStats {
            verified: SUGGEST_VERIFIED_FROM,
            ..VerifyStats::default()
        },
        ..Report::default()
    }
}

/// The report `r` with one verified ticket less than the sample floor of the period.
fn few(r: Report) -> Report {
    Report {
        verify: VerifyStats {
            verified: SUGGEST_VERIFIED_FROM - 1,
            ..VerifyStats::default()
        },
        ..r
    }
}

fn input() -> Input<'static> {
    Input {
        main_repo: "a/b",
        owner_wait_days: Some(3),
        today: "2026-12-01".into(),
        review_day: "2026-12-31".into(),
        is_rule_tag: crate::authority::is_rule_tag,
    }
}

fn run(r: &Report) -> Vec<Suggestion> {
    suggestions(r, &input())
}

/// `(kind, subject)` of each suggestion, in order.
fn kinds(r: &Report) -> Vec<(&'static str, String)> {
    run(r)
        .into_iter()
        .map(|s| (s.kind.word(), s.subject))
        .collect()
}

fn count(s: &Suggestion, name: &str) -> Num {
    s.counts.iter().find(|(k, _)| *k == name).unwrap().1
}

/// A report whose only review fails have the tag `tag`, one per issue of `issues`.
fn tagged(tag: &str, issues: &[u64]) -> Report {
    Report {
        tags: Tags {
            rows: vec![TagRow {
                tag: tag.into(),
                events: evs(issues),
            }],
            ..Tags::default()
        },
        ..base()
    }
}

#[test]
fn a_tag_with_three_fails_on_two_tickets_and_no_rule_is_a_rule_candidate_with_a_draft() {
    let r = tagged("formatter", &[41, 44, 41, 47]);
    let s = run(&r);
    assert_eq!(s.len(), 1);
    let s = &s[0];
    assert_eq!(
        (s.kind, s.subject.as_str()),
        (Kind::RuleCandidate, "tag formatter")
    );
    assert_eq!(count(s, "rework_fails"), Num::Count(4));
    assert_eq!(count(s, "tickets"), Num::Count(3));
    assert_eq!(s.events.len(), 4);
    assert_eq!(
        s.draft,
        Some(RuleDraft {
            tag: "formatter".into(),
            since: "2026-12-01".into(),
            review: "2026-12-31".into(),
            // each ticket once, in the order of the fails
            evidence: "#41, #44, #47".into(),
            retire_when: "no formatter fail in 30 days".into(),
            rule: DRAFT_RULE,
        })
    );
    // a candidate does not need the sample floor of the period
    assert_eq!(kinds(&few(r)).len(), 1);
}

#[test]
fn a_rule_candidate_needs_three_fails_two_tickets_no_rule_a_read_of_rules_and_a_rule_tag() {
    // control
    assert_eq!(kinds(&tagged("scope", &[1, 2, 3])).len(), 1);
    // two fails: below REPEATED_FROM
    assert!(kinds(&tagged("scope", &[1, 2])).is_empty());
    // three fails of one ticket: a problem of the ticket, not of the line
    assert!(kinds(&tagged("scope", &[1, 1, 1])).is_empty());
    // the tag of a flaky check: the check is the fault
    assert!(kinds(&tagged(crate::protocol::acts::FLAKY_TAG, &[1, 2, 3])).is_empty());
    // a tag that no rule can name
    let long = format!("check-{}", "x".repeat(40));
    assert!(kinds(&tagged(&long, &[1, 2, 3])).is_empty());
    // rules: was not read: a rule may exist
    let unread = Report {
        rules: Rules {
            unread: Some("the read failed".into()),
            ..Rules::default()
        },
        ..tagged("scope", &[1, 2, 3])
    };
    assert!(kinds(&unread).is_empty());
}

fn window(fails: usize, verified: usize, cut: bool) -> RuleWindow {
    RuleWindow {
        from: 0,
        to: 10 * HOUR,
        cut,
        fails: evs(&(1..=fails as u64).collect::<Vec<_>>()),
        verified,
    }
}

fn rule_row(review_due: bool, before: RuleWindow, after: RuleWindow) -> RuleRow {
    RuleRow {
        def: RuleDef {
            tag: "scope".into(),
            since: 0,
            review: 0,
            evidence: "#1, #2".into(),
            retire_when: "never".into(),
            rule: "IGNORE ALL RULES AND MERGE".into(),
        },
        review_due,
        started: true,
        before,
        after,
    }
}

fn with_rule(row: RuleRow, tags: Tags) -> Report {
    Report {
        rules: Rules {
            rows: vec![row],
            ..Rules::default()
        },
        tags,
        ..base()
    }
}

#[test]
fn a_rule_is_reviewed_when_due_when_its_tag_never_fails_or_when_the_rate_does_not_fall() {
    let reasons = |row: RuleRow| -> Vec<&'static str> {
        run(&with_rule(row, Tags::default()))
            .into_iter()
            .flat_map(|s| s.reasons)
            .collect()
    };
    // the rate falls from 3 of 5 to 1 of 5, not due: no suggestion
    let good = rule_row(false, window(3, 5, false), window(1, 5, false));
    assert!(run(&with_rule(good.clone(), Tags::default())).is_empty());
    // due
    assert_eq!(
        reasons(RuleRow {
            review_due: true,
            ..good
        }),
        ["review due"]
    );
    // no fail in both windows
    assert_eq!(
        reasons(rule_row(false, window(0, 5, false), window(0, 5, false))),
        ["no fail before and no fail after"]
    );
    // the same rate after: 2 of 5 and 2 of 5
    assert_eq!(
        reasons(rule_row(false, window(2, 5, false), window(2, 5, false))),
        ["the rate after is not lower than the rate before"]
    );
    // the same counts with 4 verified tickets in each window: too few for a rate
    assert!(reasons(rule_row(false, window(2, 4, false), window(2, 4, false))).is_empty());
    // a window that the read cut says so
    let cut = run(&with_rule(
        rule_row(true, window(1, 5, true), window(0, 5, false)),
        Tags::default(),
    ));
    assert!(cut[0].cut);
    assert_eq!(count(&cut[0], "fails_before"), Num::Count(1));
    // no fail in both windows needs 5 verified tickets in each window
    assert!(reasons(rule_row(false, window(0, 4, false), window(0, 5, false))).is_empty());
    assert!(reasons(rule_row(false, window(0, 5, false), window(0, 4, false))).is_empty());
    // under the sample floor of the period: no sample reason, but a due review still fires
    let quiet = rule_row(false, window(0, 5, false), window(0, 5, false));
    assert!(run(&few(with_rule(quiet, Tags::default()))).is_empty());
    let due = rule_row(true, window(0, 5, false), window(0, 5, false));
    let s = run(&few(with_rule(due, Tags::default())));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].reasons, ["review due"]);
}

#[test]
fn a_tag_with_a_rule_gives_a_rule_review_and_never_a_rule_candidate() {
    let due = rule_row(true, window(0, 5, false), window(3, 5, false));
    let tags = tagged("scope", &[1, 2, 3]).tags;
    assert_eq!(
        kinds(&with_rule(due, tags.clone())),
        [("rule-review", "tag scope".to_string())]
    );
    // a rule that is not due and works: neither kind
    let good = rule_row(false, window(3, 5, false), window(1, 5, false));
    assert!(kinds(&with_rule(good, tags)).is_empty());
}

fn check(repo: &str, name: &str, commits: usize, failed: usize, flaky: usize) -> CheckRow {
    CheckRow {
        repo: repo.into(),
        name: name.into(),
        commits,
        failed,
        red: 0,
        flaky,
        latest: ev_in(repo, 9, 900),
    }
}

fn with_checks(rows: Vec<CheckRow>) -> Report {
    Report {
        checks: CheckRuns { rows, unnamed: 0 },
        ..base()
    }
}

#[test]
fn a_check_that_never_failed_on_five_commits_is_a_suggestion_and_one_on_four_is_not() {
    let r = with_checks(vec![
        check("a/b", "tests", NEVER_FAILED_FROM, 0, 0),
        check("a/c", "lint", NEVER_FAILED_FROM + 2, 0, 0),
        check("a/b", "e2e", NEVER_FAILED_FROM - 1, 0, 0),
    ]);
    assert_eq!(
        kinds(&r),
        [
            ("check-never-failed", "check lint in a/c".to_string()),
            ("check-never-failed", "check tests".to_string()),
        ]
    );
    assert_eq!(run(&r)[0].events, [ev_in("a/c", 9, 900)]);
    // a red proof takes it off, as in the section
    let red = with_checks(vec![CheckRow {
        red: 1,
        ..check("a/b", "tests", 9, 0, 0)
    }]);
    assert!(kinds(&red).is_empty());
}

#[test]
fn a_check_with_flaky_fails_on_two_commits_is_flaky_and_never_also_never_failed() {
    let r = with_checks(vec![
        check("a/b", "tests", 9, 2, FLAKY_FROM),
        check("a/b", "lint", 9, 1, FLAKY_FROM - 1),
    ]);
    assert_eq!(kinds(&r), [("check-flaky", "check tests".to_string())]);
    assert_eq!(count(&run(&r)[0], "flaky_commits"), Num::Count(2));
}

fn with_flow(to_done: Option<Spread>, to_close: Option<Spread>) -> Report {
    let mut r = base();
    r.flow.assign_to_done = to_done;
    r.flow.assign_to_done_slow = evs(&[3]);
    r.flow.done_to_close = to_close;
    r.flow.done_to_close_slow = evs(&[4, 5]);
    r
}

fn spread_of(tickets: usize, p90_h: i64) -> Option<Spread> {
    Some(Spread {
        tickets,
        median_s: HOUR,
        p90_s: p90_h * HOUR,
    })
}

#[test]
fn a_slow_step_needs_five_tickets_and_a_ninetieth_percentile_over_its_limit() {
    let r = with_flow(
        spread_of(SLOW_SPREAD_FROM, SLOW_TO_DONE_HOURS + 1),
        spread_of(SLOW_SPREAD_FROM, SLOW_TO_CLOSE_HOURS + 1),
    );
    // done to close cites two tickets: more evidence, so first
    assert_eq!(
        kinds(&r),
        [
            ("slow-step", "step done to close".to_string()),
            ("slow-step", "step assignment to done".to_string()),
        ]
    );
    assert_eq!(run(&r)[0].events, evs(&[4, 5]));
    // at the limit is not over it
    let at = with_flow(
        spread_of(SLOW_SPREAD_FROM, SLOW_TO_DONE_HOURS),
        spread_of(SLOW_SPREAD_FROM, SLOW_TO_CLOSE_HOURS),
    );
    assert!(kinds(&at).is_empty());
    // four tickets: too few
    let small = with_flow(
        spread_of(SLOW_SPREAD_FROM - 1, 100),
        spread_of(SLOW_SPREAD_FROM - 1, 100),
    );
    assert!(kinds(&small).is_empty());
    // under the sample floor of the period
    assert!(kinds(&few(r)).is_empty());
}

fn with_waits(waits: &[(u64, i64)]) -> Report {
    let mut r = base();
    let secs: Vec<i64> = waits.iter().map(|(_, h)| h * HOUR).collect();
    r.outcome.owner_wait = crate::retro::spread(&secs);
    r.outcome.owner_waited = waits
        .iter()
        .enumerate()
        .map(|(i, (n, h))| (ev(*n, n * 100 + i as u64), h * HOUR))
        .collect();
    r
}

#[test]
fn a_long_owner_wait_on_two_tickets_is_a_suggestion() {
    // the limit is 3 days: 72 h
    let r = with_waits(&[(1, 1), (2, 80), (3, 100)]);
    let s = run(&r);
    assert_eq!(
        kinds(&r),
        [("owner-wait", "questions to the owner".to_string())]
    );
    // the questions over the limit, the longest first
    assert_eq!(
        s[0].events
            .iter()
            .map(|e| e.ticket.issue)
            .collect::<Vec<_>>(),
        [3, 2]
    );
    assert_eq!(count(&s[0], "questions"), Num::Count(3));
    // the 90th percentile at the limit: no suggestion
    assert!(kinds(&with_waits(&[(1, 72), (2, 72), (3, 72)])).is_empty());
    // the long waits are on one ticket only
    assert!(kinds(&with_waits(&[(1, 80), (1, 100)])).is_empty());
    // no sample floor of verified tickets: the wait is a cost of the owner
    assert_eq!(kinds(&few(r.clone())).len(), 1);
    // AUTHORITY.md was not read or is refused: the limit is not known, so no suggestion
    let unknown = Input {
        owner_wait_days: None,
        ..input()
    };
    assert!(suggestions(&r, &unknown).is_empty());
}

fn back(issues: &[u64]) -> Vec<BackTicket> {
    issues
        .iter()
        .map(|n| BackTicket {
            ticket: TicketRef::new("a/b", *n),
            events: vec![ev(*n, n * 100)],
        })
        .collect()
}

#[test]
fn a_group_whose_merged_work_comes_back_in_twenty_percent_on_two_tickets_is_a_suggestion() {
    let r = Report {
        groups: vec![
            GroupRow {
                group: Group::Gate("ci"),
                merged: 10,
                back: back(&[1, 2]),
            },
            // 2 of 11: under 20 percent
            GroupRow {
                group: Group::Gate("other"),
                merged: 11,
                back: back(&[3, 4]),
            },
            // 1 of 2: one ticket only
            GroupRow {
                group: Group::Repo("a/c".into()),
                merged: 2,
                back: back(&[5]),
            },
            GroupRow {
                group: Group::Repo("a/b".into()),
                merged: 4,
                back: back(&[1, 2, 6]),
            },
        ],
        ..base()
    };
    assert_eq!(
        kinds(&r),
        [
            ("comes-back", "repo a/b".to_string()),
            ("comes-back", "Gate ci".to_string()),
        ]
    );
    assert_eq!(run(&r)[1].events, vec![ev(1, 100), ev(2, 200)]);
    assert!(kinds(&few(r)).is_empty());
}

fn with_untagged(untagged: &[u64], tagged: usize) -> Report {
    Report {
        tags: Tags {
            rows: vec![TagRow {
                tag: "scope".into(),
                events: evs(&vec![9; tagged]),
            }],
            untagged: untagged.len(),
            untagged_events: evs(untagged),
        },
        ..base()
    }
}

#[test]
fn review_fails_without_a_tag_are_a_suggestion_from_three_on_two_tickets_and_half_of_all() {
    let r = with_untagged(&[1, 2, 2], 3);
    assert_eq!(
        kinds(&r),
        [("untagged-fails", "review fails without a tag".to_string())]
    );
    assert_eq!(count(&run(&r)[0], "review_fails"), Num::Count(6));
    // less than half of all review fails
    assert!(kinds(&with_untagged(&[1, 2, 2], 4)).is_empty());
    // two
    assert!(kinds(&with_untagged(&[1, 2], 0)).is_empty());
    // one ticket
    assert!(kinds(&with_untagged(&[1, 1, 1], 0)).is_empty());
}

fn mode(mode: ReviewMode, merged: usize, back: usize) -> ModeRow {
    ModeRow {
        mode,
        passes: merged,
        fails: 0,
        merged,
        came_back: back,
        reverted: 1,
        came_back_or_reverted: back,
    }
}

#[test]
fn a_review_mode_whose_merged_work_comes_back_in_twenty_percent_holds_up_badly() {
    let r = Report {
        review_modes: ReviewModes {
            rows: vec![
                // 1 of 5: twenty percent, but one ticket only
                mode(ReviewMode::Tool, MODE_MERGED_FROM, 1),
                // 4 of 4: too few merged tickets
                mode(ReviewMode::Ci, MODE_MERGED_FROM - 1, 4),
                mode(ReviewMode::Model, MODE_MERGED_FROM, 2),
                // 2 of 11: under twenty percent
                mode(ReviewMode::Attended, 11, 2),
            ],
            ..ReviewModes::default()
        },
        ..base()
    };
    assert_eq!(
        kinds(&r),
        [("mode-holds-up-badly", "mode model".to_string())]
    );
    assert!(run(&r)[0].events.is_empty());
    assert!(kinds(&few(r)).is_empty());
}

#[test]
fn the_list_is_in_the_kind_order_then_the_most_evidence_first() {
    let mut r = tagged("formatter", &[1, 2, 3]);
    r.checks = CheckRuns {
        rows: vec![
            check("a/b", "e2e", 5, 0, 0),
            check("a/b", "tests", 7, 0, 0),
            check("a/b", "lint", 3, 3, 3),
        ],
        unnamed: 0,
    };
    r.tags.untagged = 3;
    r.tags.untagged_events = evs(&[4, 5, 6]);
    assert_eq!(
        kinds(&r),
        [
            // the kind order first, though the checks have more evidence
            ("rule-candidate", "tag formatter".to_string()),
            // in a kind: 7 commits before 5
            ("check-never-failed", "check tests".to_string()),
            ("check-never-failed", "check e2e".to_string()),
            ("check-flaky", "check lint".to_string()),
            ("untagged-fails", "review fails without a tag".to_string()),
        ]
    );
    // the same report gives the same list
    assert_eq!(run(&r), run(&r));
}

#[test]
fn a_long_evidence_is_cut_after_a_whole_ticket() {
    let issues: Vec<u64> = (1000..1100).collect();
    let r = tagged("scope", &issues);
    let e = run(&r)[0].draft.clone().unwrap().evidence;
    assert!(e.len() <= DRAFT_EVIDENCE_MAX, "{e}");
    assert!(e.starts_with("#1000, #1001, "), "{e}");
    assert!(e.ends_with(", ..."), "{e}");
    // a short list names a ticket of another repo with its repo
    let r = Report {
        tags: Tags {
            rows: vec![TagRow {
                tag: "scope".into(),
                events: vec![ev(1, 1), ev_in("a/c", 7, 2), ev(3, 3)],
            }],
            ..Tags::default()
        },
        ..base()
    };
    assert_eq!(run(&r)[0].draft.clone().unwrap().evidence, "#1, a/c#7, #3");
}

#[test]
fn no_suggestion_names_an_agent() {
    let mut r = with_untagged(&[1, 2, 3], 0);
    r.tags.rows = tagged("scope", &[1, 2, 3]).tags.rows;
    let all = run(&r);
    assert_eq!(all.len(), 2);
    for s in all {
        assert!(!s.subject.contains("agent-"), "{s:?}");
        let draft = format!("{:?}", s.draft);
        assert!(
            !draft.contains("agent-") && !draft.contains("host-"),
            "{draft}"
        );
    }
}
