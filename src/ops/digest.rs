//! The daily digest of the headless coordinator (spec/agents#headless-coordinator, 8a): one
//! project status update per day, with facts that the tick has read already. No model writes
//! it, and the health value follows a fixed rule.
//!
//! This file is the pure part: the facts, the rule, the text, and "is one due today".

use std::collections::BTreeMap;

/// What the tick knows at the end of its run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The tickets on the board by their Status, for each Status with a ticket.
    pub by_status: BTreeMap<String, usize>,
    /// The Review tickets that the tick left for a person, each with the reason of its line.
    pub left: Vec<(String, String)>,
    /// The agents that are expected to run ([`Heard::expected`]): approved, not rejected, not
    /// ended by the registry log, and not in the State `left`.
    pub expected: usize,
    /// Of `expected`: the agents that are late, those that are dead, and those with no sign of
    /// life (names). The rest wrote a heartbeat in time.
    pub late: Vec<String>,
    pub dead: Vec<String>,
    pub silent: Vec<String>,
    /// Not expected: the agents in the State `left` without a stop in the registry log
    /// ([`Heard::LeftOnBoard`], names). The text names them when there is one; no health rule
    /// reads them.
    pub left_board: Vec<String>,
    /// The part about the unattended coordinator (spec/agents#unattended-coordinator). `None`:
    /// the text has no such part, and is the text without the key.
    pub unattended: Option<Unattended>,
    /// The tickets whose question to the owner is open `owner_wait_days` or more, as
    /// `(label, whole days)`, the longest first (`crate::ticket::owner_wait`). A warning line
    /// only: no health rule reads it.
    pub owner_overdue: Vec<(String, i64)>,
    /// The waiting tickets (labels, or item ids) whose messages could not be read, so they are
    /// not in [`Facts::owner_overdue`]; the others still are.
    pub owner_unread: Vec<String>,
    /// The first reason of [`Facts::owner_unread`] (one line).
    pub owner_unread_why: Option<String>,
    /// `owner_wait_days` of AUTHORITY.md, for the line.
    pub owner_wait_days: u32,
}

/// What the tick knows about the unattended coordinator: the stamped messages of one UTC day
/// (the day before the digest), and the Review tickets of this tick that it verified. Ticket
/// keys and counts only: no text of a message and no text of a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unattended {
    /// `unattended_coordinator` of AUTHORITY.md now.
    pub mode: &'static str,
    /// The UTC day of `report` (`YYYY-MM-DD`).
    pub day: String,
    /// `unattended_budget` of AUTHORITY.md now, for a day without a stamped message.
    pub budget: u32,
    /// The stamped messages of `day`, or why they could not be read (one line).
    pub report: Result<crate::unattended::DayReport, String>,
    /// The model wakes of `day` and the limit of a day, when the tick runs in a unit that
    /// starts a model.
    pub wakes: Option<(u32, u32)>,
    /// The Review tickets whose latest `done` has a passing verify result of the unattended
    /// coordinator and that are not merged.
    pub waiting: Vec<String>,
}

/// What the digest heard of one agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// A running State and a heartbeat in time.
    InTime,
    Late,
    Dead,
    /// The agent never started: State `approved` (the step after the approval is `start`),
    /// `requested` (a State that the signed approval contradicts), no State, or a value that is
    /// no State. It wrote no heartbeat, so liveness does not judge it.
    NoSign,
    /// State `left`, but the registry log has no stop of the agent: the board says that it
    /// stopped, and no signed entry does. A coordinator's `stop --force` writes this State. It is
    /// not expected, but the digest names it: an unsigned field write must not hide an agent.
    LeftOnBoard,
}

impl Heard {
    /// The agent counts among the expected agents.
    pub fn expected(self) -> bool {
        self != Heard::LeftOnBoard
    }
}

/// What the digest heard of an agent that the registry log approved and did not end. `state` is
/// its `State` field, `live` its liveness, `logged_stop` whether the registry log stops it (the
/// owner's `/crew stop`, the agent's own notice). `me`: the agent is the coordinator that runs
/// this tick, so it runs now; it never has [`Heard::NoSign`]. `None`: the agent is not expected
/// and not named, because its State `left` mirrors a stop in the log. Pure.
pub fn heard(
    state: Option<&str>,
    live: &crate::late::liveness::Liveness,
    logged_stop: bool,
    me: bool,
) -> Option<Heard> {
    use crate::late::liveness::Liveness;
    match live {
        Liveness::Alive { .. } => Some(Heard::InTime),
        Liveness::Late { .. } => Some(Heard::Late),
        Liveness::Dead { .. } => Some(Heard::Dead),
        Liveness::NotRunning => match state {
            Some("left") if logged_stop => None,
            Some("left") => Some(Heard::LeftOnBoard),
            _ if me => Some(Heard::InTime),
            _ => Some(Heard::NoSign),
        },
    }
}

/// `<n>` and up to [`MAX_LEFT_LINES`] ticket keys or agent names: `2 (o/r#5, o/r#7)`; `0`
/// without one.
fn count_and_keys(keys: &[String]) -> String {
    if keys.is_empty() {
        return "0".to_string();
    }
    let shown: Vec<&str> = keys
        .iter()
        .take(MAX_LEFT_LINES)
        .map(String::as_str)
        .collect();
    let more = keys.len() - shown.len();
    format!(
        "{} ({}{})",
        keys.len(),
        shown.join(", "),
        if more > 0 {
            format!(", and {more} more")
        } else {
            String::new()
        }
    )
}

/// The lines of the part about the unattended coordinator. Pure.
fn unattended_text(u: &Unattended) -> String {
    let mut s = format!(
        "\nUnattended coordinator (mode {}), messages of {} (UTC):\n",
        u.mode, u.day
    );
    match &u.report {
        Ok(r) => {
            s.push_str(&format!(
                "- verdicts: pass {}; fail {}; budget used {}/{}\n",
                count_and_keys(&r.passed),
                count_and_keys(&r.failed),
                r.used,
                r.budget.unwrap_or(u.budget)
            ));
            s.push_str(&format!(
                "- answers {}; assignments {}; questions to the owner {}\n",
                r.answers, r.assigns, r.asks
            ));
            s.push_str(&format!(
                "- merged after a pass of the unattended coordinator: {}\n",
                count_and_keys(&r.merged)
            ));
        }
        Err(why) => {
            let why: String = why.chars().take(140).collect();
            s.push_str(&format!("- the messages could not be read: {why}\n"));
        }
    }
    if let Some((n, limit)) = u.wakes {
        s.push_str(&format!(
            "- model wakes: {n} of {limit} (the limit of a day)\n"
        ));
    }
    s.push_str(&format!(
        "Verified by the unattended coordinator, in Review and not merged: {}\n",
        count_and_keys(&u.waiting)
    ));
    s
}

/// The health of the update. `OFF_TRACK`: an agent is dead, so work stands still. `AT_RISK`:
/// an agent is late, an expected agent gave no sign of life, or a ticket waits for a person.
/// Else `ON_TRACK`. An agent with no sign of life is like a running agent that never wrote a
/// heartbeat, which liveness calls late. An overdue owner answer changes nothing: it is the
/// owner's queue, not a fault of an agent. Pure.
pub fn health(f: &Facts) -> &'static str {
    if !f.dead.is_empty() {
        "OFF_TRACK"
    } else if !f.late.is_empty() || !f.silent.is_empty() || !f.left.is_empty() {
        "AT_RISK"
    } else {
        "ON_TRACK"
    }
}

/// How many lines of the tickets that wait for a person the text lists; the rest is a count.
pub const MAX_LEFT_LINES: usize = 15;

/// The text of the update (without the `from=` line). Pure. A reason is the text of a tick
/// line, written by the tool; it is cut, so one long line cannot fill the update.
pub fn text(f: &Facts, day: &str) -> String {
    let mut s = format!("Daily digest of {day} (written by `crewboard tick`, no model).\n\n");
    let order = [
        "Backlog",
        "Ready",
        "In Progress",
        "Blocked",
        "Review",
        "Done",
    ];
    let counts: Vec<String> = order
        .iter()
        .filter_map(|st| f.by_status.get(*st).map(|n| format!("{st} {n}")))
        .chain(
            f.by_status
                .iter()
                .filter(|(st, _)| !order.contains(&st.as_str()))
                .map(|(st, n)| format!("{st} {n}")),
        )
        .collect();
    s.push_str(&format!(
        "Tickets: {}\n",
        if counts.is_empty() {
            "none".to_string()
        } else {
            counts.join(", ")
        }
    ));
    let in_time = f
        .expected
        .saturating_sub(f.late.len() + f.dead.len() + f.silent.len());
    // an unusual class: in the line only when it has an agent
    let left_board = if f.left_board.is_empty() {
        String::new()
    } else {
        format!(
            "; left on the board only (no stop in the log) {}",
            count_and_keys(&f.left_board)
        )
    };
    s.push_str(&format!(
        "Agents: {} expected; heartbeat in time {in_time}; late {}; dead {}; no sign of life {}{left_board}\n",
        f.expected,
        count_and_keys(&f.late),
        count_and_keys(&f.dead),
        count_and_keys(&f.silent)
    ));
    s.push_str(&format!(
        "In Review and waiting for a person: {}\n",
        f.left.len()
    ));
    for (key, why) in f.left.iter().take(MAX_LEFT_LINES) {
        let why: String = why.chars().take(140).collect();
        s.push_str(&format!("- {key}: {why}\n"));
    }
    if f.left.len() > MAX_LEFT_LINES {
        s.push_str(&format!(
            "- and {} more (`crewboard status` lists all)\n",
            f.left.len() - MAX_LEFT_LINES
        ));
    }
    if let Some(l) = crate::ticket::owner_wait::overdue_line(&f.owner_overdue, f.owner_wait_days) {
        s.push_str(&l);
    }
    if let Some(l) =
        crate::ticket::owner_wait::unread_line(&f.owner_unread, f.owner_unread_why.as_deref())
    {
        s.push_str(&l);
    }
    if let Some(u) = &f.unattended {
        s.push_str(&unattended_text(u));
    }
    s
}

/// Is a digest due? One per UTC day: `last` is the day of the last one (`YYYY-MM-DD`). Pure.
pub fn due(last: Option<&str>, today: &str) -> bool {
    last != Some(today)
}

/// The UTC day of a timestamp text (`2026-11-27T08:15:00Z` -> `2026-11-27`).
pub fn day_of(ts: &str) -> &str {
    ts.split('T').next().unwrap_or(ts)
}

/// The tickets that a tick left, from its output: each line `left for the interactive
/// coordinator: <key>, <reason>`. `prefix` is that first part. Pure.
pub fn left_of(tick_text: &str, prefix: &str) -> Vec<(String, String)> {
    tick_text
        .lines()
        .filter_map(|l| l.strip_prefix(prefix)?.strip_prefix(": "))
        .filter_map(|rest| {
            let (key, why) = rest.split_once(", ")?;
            Some((key.to_string(), why.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            by_status: [("Review", 3), ("In Progress", 2), ("Done", 40), ("Odd", 1)]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            left: vec![("o/r#7".into(), "the Gate is not CI only".into())],
            expected: 2,
            late: vec![],
            dead: vec![],
            silent: vec![],
            left_board: vec![],
            unattended: None,
            owner_overdue: vec![],
            owner_unread: vec![],
            owner_unread_why: None,
            owner_wait_days: 3,
        }
    }

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn the_part_of_the_unattended_coordinator_is_facts_only_and_absent_without_it() {
        let plain = text(&facts(), "2026-11-28");
        assert!(!plain.contains("Unattended"), "{plain}");
        let mut report = crate::unattended::DayReport {
            passed: keys(&["o/r#5", "o/r#9"]),
            failed: keys(&["o/r#7"]),
            answers: 1,
            assigns: 2,
            asks: 0,
            merged: keys(&["o/r#5"]),
            used: 3,
            budget: Some(4),
            ..Default::default()
        };
        let mut f = facts();
        f.unattended = Some(Unattended {
            mode: "verify-and-merge",
            day: "2026-11-27".into(),
            budget: 10,
            report: Ok(report.clone()),
            wakes: Some((2, 6)),
            waiting: keys(&["o/r#12"]),
        });
        let t = text(&f, "2026-11-28");
        // the text without the key, then the part
        assert_eq!(
            t,
            format!(
                "{plain}\nUnattended coordinator (mode verify-and-merge), messages of 2026-11-27 (UTC):\n- verdicts: pass 2 (o/r#5, o/r#9); fail 1 (o/r#7); budget used 3/4\n- answers 1; assignments 2; questions to the owner 0\n- merged after a pass of the unattended coordinator: 1 (o/r#5)\n- model wakes: 2 of 6 (the limit of a day)\nVerified by the unattended coordinator, in Review and not merged: 1 (o/r#12)\n"
            )
        );
        // the part changes no health
        assert_eq!(health(&f), health(&facts()));
        // a day without a message, a tick without a count of wakes, a read that failed
        report = crate::unattended::DayReport::default();
        f.unattended = Some(Unattended {
            mode: "verify",
            day: "2026-11-27".into(),
            budget: 10,
            report: Ok(report),
            wakes: None,
            waiting: vec![],
        });
        let t = text(&f, "2026-11-28");
        assert!(
            t.ends_with("(mode verify), messages of 2026-11-27 (UTC):\n- verdicts: pass 0; fail 0; budget used 0/10\n- answers 0; assignments 0; questions to the owner 0\n- merged after a pass of the unattended coordinator: 0\nVerified by the unattended coordinator, in Review and not merged: 0\n"),
            "{t}"
        );
        f.unattended.as_mut().unwrap().report = Err("HTTP 502".into());
        let t = text(&f, "2026-11-28");
        assert!(
            t.contains("- the messages could not be read: HTTP 502\n"),
            "{t}"
        );
        // a long list of keys is cut
        let many: Vec<String> = (0..20).map(|i| format!("o/r#{i}")).collect();
        assert!(count_and_keys(&many).ends_with("o/r#14, and 5 more)"));
    }

    #[test]
    fn the_health_follows_the_facts() {
        let mut f = Facts::default();
        assert_eq!(health(&f), "ON_TRACK");
        f.left.push(("o/r#1".into(), "x".into()));
        assert_eq!(health(&f), "AT_RISK");
        f.left.clear();
        f.late.push("dev@host-a".into());
        assert_eq!(health(&f), "AT_RISK");
        f.dead.push("dev@host-b".into());
        assert_eq!(health(&f), "OFF_TRACK");
        // an expected agent that never gave a sign of life is a risk, as a late one is
        let f = Facts {
            expected: 1,
            silent: vec!["dev@host-c".into()],
            ..Facts::default()
        };
        assert_eq!(health(&f), "AT_RISK");
    }

    #[test]
    fn an_approved_agent_that_never_started_is_expected_and_a_logged_stop_is_not() {
        use crate::late::liveness::Liveness;
        let not = Liveness::NotRunning;
        // never started: the State after the approval, `requested` (the signed approval
        // contradicts it), no State, a value that is no State; with or without a logged stop
        for st in [
            Some("approved"),
            Some("requested"),
            None,
            Some(""),
            Some("odd"),
        ] {
            for logged in [false, true] {
                assert_eq!(
                    heard(st, &not, logged, false),
                    Some(Heard::NoSign),
                    "{st:?}"
                );
            }
        }
        // `left` with a stop in the log: not expected and not named
        assert_eq!(heard(Some("left"), &not, true, false), None);
        // `left` on the board only: named, not expected
        let board = heard(Some("left"), &not, false, false);
        assert_eq!(board, Some(Heard::LeftOnBoard));
        assert!(!Heard::LeftOnBoard.expected() && Heard::NoSign.expected());
        // the coordinator that runs this tick runs now: never without a sign of life
        for st in [Some("approved"), None] {
            assert_eq!(heard(st, &not, false, true), Some(Heard::InTime), "{st:?}");
        }
        // a running State: the liveness decides, also for the coordinator of the tick
        assert_eq!(
            heard(Some("active"), &Liveness::Alive { age: 1 }, false, false),
            Some(Heard::InTime)
        );
        assert_eq!(
            heard(Some("paused"), &Liveness::Late { age: None }, false, true),
            Some(Heard::Late)
        );
        assert_eq!(
            heard(Some("draining"), &Liveness::Dead { age: 9 }, true, false),
            Some(Heard::Dead)
        );
    }

    #[test]
    fn the_agents_line_counts_the_expected_agents_against_those_heard_in_time() {
        let f = Facts {
            expected: 4,
            late: vec!["dev@host-a".into()],
            silent: vec!["dev@host-b".into()],
            ..Facts::default()
        };
        let t = text(&f, "d");
        assert!(
            t.contains("\nAgents: 4 expected; heartbeat in time 2; late 1 (dev@host-a); dead 0; no sign of life 1 (dev@host-b)\n"),
            "{t}"
        );
        // an agent in the State `left` without a stop in the log is named apart, and only then
        let named = Facts {
            left_board: vec!["dev@host-c".into()],
            ..f.clone()
        };
        let t = text(&named, "d");
        assert!(
            t.contains("no sign of life 1 (dev@host-b); left on the board only (no stop in the log) 1 (dev@host-c)\n"),
            "{t}"
        );
        // it changes no health
        assert_eq!(health(&named), health(&f));
        // no agent at all: every count is 0, nothing is hidden
        let t = text(&Facts::default(), "d");
        assert!(
            t.contains(
                "\nAgents: 0 expected; heartbeat in time 0; late 0; dead 0; no sign of life 0\n"
            ),
            "{t}"
        );
    }

    #[test]
    fn the_text_has_the_counts_the_agents_and_the_tickets_that_wait() {
        let t = text(&facts(), "2026-11-27");
        assert!(t.starts_with("Daily digest of 2026-11-27 "), "{t}");
        assert!(
            t.contains("Tickets: In Progress 2, Review 3, Done 40, Odd 1\n"),
            "{t}"
        );
        assert!(
            t.contains(
                "Agents: 2 expected; heartbeat in time 2; late 0; dead 0; no sign of life 0\n"
            ),
            "{t}"
        );
        assert!(
            t.contains("In Review and waiting for a person: 1\n- o/r#7: the Gate is not CI only\n"),
            "{t}"
        );
        // a long list is cut, and a long reason too
        let mut f = facts();
        f.left = (0..20)
            .map(|i| (format!("o/r#{i}"), "y".repeat(400)))
            .collect();
        let t = text(&f, "d");
        assert!(t.contains("- and 5 more"), "{t}");
        assert!(t.lines().all(|l| l.len() < 200), "{t}");
        assert_eq!(
            text(&Facts::default(), "d").lines().nth(2),
            Some("Tickets: none")
        );
    }

    #[test]
    fn an_overdue_owner_answer_is_one_line_and_changes_no_health() {
        let plain = text(&facts(), "d");
        assert!(!plain.contains("Owner answers overdue"), "{plain}");
        let f = Facts {
            owner_overdue: vec![("#12".into(), 5), ("#40".into(), 3)],
            ..facts()
        };
        let t = text(&f, "d");
        assert!(
            t.contains("- o/r#7: the Gate is not CI only\nOwner answers overdue (3 days or more): 2 tickets: #12 (5 days), #40 (3 days)\n"),
            "{t}"
        );
        assert_eq!(t.matches("Owner answers overdue").count(), 1);
        assert_eq!(health(&f), health(&facts()));
        let quiet = Facts {
            owner_overdue: vec![("#1".into(), 9)],
            ..Facts::default()
        };
        assert_eq!(health(&quiet), "ON_TRACK");
        // a read that failed is said, never shown as "nothing overdue"; the good results stay
        let unread = Facts {
            owner_overdue: vec![("#12".into(), 5)],
            owner_unread: vec!["#13".into()],
            owner_unread_why: Some("HTTP 502".into()),
            ..facts()
        };
        assert!(
            text(&unread, "d").contains("Owner answers overdue (3 days or more): 1 ticket: #12 (5 days)\nOwner answers overdue: 1 ticket could not be read: #13 (HTTP 502)\n"),
            "{}",
            text(&unread, "d")
        );
        assert_eq!(health(&unread), health(&facts()));
    }

    #[test]
    fn one_digest_per_day_and_the_left_lines_are_read_from_the_tick_text() {
        assert!(due(None, "2026-11-27"));
        assert!(due(Some("2026-11-26"), "2026-11-27"));
        assert!(!due(Some("2026-11-27"), "2026-11-27"));
        assert_eq!(day_of("2026-11-27T08:15:00Z"), "2026-11-27");
        let out = "tick: x\nleft for the interactive coordinator: o/r#7, the Gate is not CI only (signed Gate: 'a, b')\nverify PASS o/r#8\nleft for the interactive coordinator: PVTI_1, no ticket\n";
        assert_eq!(
            left_of(out, "left for the interactive coordinator"),
            [
                (
                    "o/r#7".to_string(),
                    "the Gate is not CI only (signed Gate: 'a, b')".to_string()
                ),
                ("PVTI_1".to_string(), "no ticket".to_string())
            ]
        );
    }
}
