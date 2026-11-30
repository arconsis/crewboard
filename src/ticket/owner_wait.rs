//! Owner answers that are overdue (spec/board#authority, `owner_wait_days`): a warning line of
//! `status` and of the daily digest. Pure: the callers have read the messages already.
//!
//! A ticket waits for the owner while its board Status is Blocked or Review and it has an open
//! question to the owner ([`question_open`]). The wait starts at the signed `ts` of that
//! question; a `ts` that cannot be read (it always can, after the replay check) falls back to
//! the creation time of the comment. The wait is overdue at `owner_wait_days` whole days or
//! more. Nothing here writes, changes a Status or judges the health of the digest: it is the
//! owner's queue, not a fault of an agent.

use super::{VMsg, question_open};
use crate::rules::status::Status;

/// A day in seconds.
const DAY: i64 = 86_400;

/// How many tickets the line names; the rest is a count.
pub const MAX_OVERDUE_SHOWN: usize = 10;

/// When the open question to the owner of a ticket was signed (Unix seconds). `status` is the
/// board Status of the ticket and `assignee` its Agent. `None`: the ticket does not wait for
/// the owner.
pub fn owner_wait_since(
    msgs: &[VMsg],
    status: Option<Status>,
    assignee: Option<&str>,
) -> Option<i64> {
    if !matches!(status, Some(Status::Blocked | Status::Review)) {
        return None;
    }
    let q = question_open(msgs, assignee)?;
    Some(crate::clock::parse_ts(&q.ts).unwrap_or(q.created))
}

/// The whole days of a wait that started at `since`; never negative.
pub fn wait_days(since: i64, now: i64) -> i64 {
    (now - since).max(0) / DAY
}

/// The overdue waits: `(label, days)` of each wait of `waits` (`(label, since)`) that lasted
/// `limit` whole days or more, the longest first, then by label.
pub fn overdue(waits: &[(String, i64)], now: i64, limit: u32) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = waits
        .iter()
        .map(|(label, since)| (label.clone(), wait_days(*since, now)))
        .filter(|(_, days)| *days >= i64::from(limit))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

fn days_word(n: i64) -> String {
    if n == 1 {
        "1 day".to_string()
    } else {
        format!("{n} days")
    }
}

/// The one warning line (with its newline), or `None` when nothing is overdue:
/// `Owner answers overdue (3 days or more): 2 tickets: #12 (5 days), #40 (3 days)`. At most
/// [`MAX_OVERDUE_SHOWN`] tickets are named, then `and <n> more`.
pub fn overdue_line(list: &[(String, i64)], limit: u32) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let mut shown: Vec<String> = list
        .iter()
        .take(MAX_OVERDUE_SHOWN)
        .map(|(label, days)| format!("{label} ({})", days_word(*days)))
        .collect();
    if list.len() > MAX_OVERDUE_SHOWN {
        shown.push(format!("and {} more", list.len() - MAX_OVERDUE_SHOWN));
    }
    Some(format!(
        "Owner answers overdue ({} or more): {} ticket{}: {}\n",
        days_word(i64::from(limit)),
        list.len(),
        if list.len() == 1 { "" } else { "s" },
        shown.join(", ")
    ))
}

/// The label of a ticket key (`owner/repo#n`) in a text line: `#n` on a board with one repo,
/// else the key. Anything that is no ticket key (an item id) stays as it is.
pub fn label(key: &str, one_repo: bool) -> String {
    match key.rsplit_once('#') {
        Some((_, n)) if one_repo && n.parse::<u64>().is_ok() => format!("#{n}"),
        _ => key.to_string(),
    }
}

/// `(key, days)` with each key as its [`label`].
pub fn labelled(list: &[(String, i64)], one_repo: bool) -> Vec<(String, i64)> {
    list.iter().map(|(k, d)| (label(k, one_repo), *d)).collect()
}

/// The line for the waiting tickets whose messages could not be read (with its newline), or
/// `None` when every one was read: `Owner answers overdue: 2 tickets could not be read: #5,
/// PVTI_x (HTTP 500)`. `labels` are ticket labels or item ids; `why` is the first reason. A
/// failed read is never shown as "nothing overdue".
pub fn unread_line(labels: &[String], why: Option<&str>) -> Option<String> {
    if labels.is_empty() {
        return None;
    }
    let mut shown: Vec<String> = labels.iter().take(MAX_OVERDUE_SHOWN).cloned().collect();
    if labels.len() > MAX_OVERDUE_SHOWN {
        shown.push(format!("and {} more", labels.len() - MAX_OVERDUE_SHOWN));
    }
    let why: String = why.unwrap_or("").chars().take(140).collect();
    Some(format!(
        "Owner answers overdue: {} ticket{} could not be read: {}{}\n",
        labels.len(),
        if labels.len() == 1 { "" } else { "s" },
        shown.join(", "),
        if why.is_empty() {
            String::new()
        } else {
            format!(" ({why})")
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::names::Kind;
    use crate::rules::Role;
    use crate::testkit::{agent, msg};
    use crate::ticket::Sender;

    const NOW: i64 = 1_800_000_000;

    fn waits(list: &[(&str, i64)]) -> Vec<(String, i64)> {
        list.iter().map(|(l, s)| (l.to_string(), *s)).collect()
    }

    #[test]
    fn a_wait_is_overdue_at_exactly_the_limit_and_not_a_second_before() {
        let limit = 3;
        let exact = NOW - 3 * DAY;
        let short = NOW - 3 * DAY + 1;
        let two = NOW - 2 * DAY;
        let list = overdue(
            &waits(&[("#1", exact), ("#2", short), ("#3", two)]),
            NOW,
            limit,
        );
        assert_eq!(list, vec![("#1".to_string(), 3)]);
        // N-1 whole days: nothing
        assert!(overdue(&waits(&[("#3", two)]), NOW, limit).is_empty());
        // limit 1: one whole day is enough, a day less one second is not
        assert_eq!(
            overdue(&waits(&[("#4", NOW - DAY), ("#5", NOW - DAY + 1)]), NOW, 1),
            vec![("#4".to_string(), 1)]
        );
        // a time after now (clock skew) is no wait
        assert!(overdue(&waits(&[("#6", NOW + 50)]), NOW, 1).is_empty());
        assert_eq!(wait_days(NOW + 50, NOW), 0);
    }

    #[test]
    fn the_longest_wait_comes_first_and_the_line_is_capped() {
        let list = overdue(
            &waits(&[("#40", NOW - 3 * DAY), ("#12", NOW - 5 * DAY - 7)]),
            NOW,
            3,
        );
        assert_eq!(
            overdue_line(&list, 3).as_deref(),
            Some("Owner answers overdue (3 days or more): 2 tickets: #12 (5 days), #40 (3 days)\n")
        );
        let one = overdue(&waits(&[("o/r#7", NOW - DAY)]), NOW, 1);
        assert_eq!(
            overdue_line(&one, 1).as_deref(),
            Some("Owner answers overdue (1 day or more): 1 ticket: o/r#7 (1 day)\n")
        );
        assert_eq!(overdue_line(&[], 3), None);
        let many: Vec<(String, i64)> = (0..13).map(|i| (format!("#{i}"), 4)).collect();
        let line = overdue_line(&many, 3).unwrap();
        assert!(
            line.starts_with("Owner answers overdue (3 days or more): 13 tickets: #0 (4 days), ")
        );
        assert!(line.ends_with("#9 (4 days), and 3 more\n"), "{line}");
        assert_eq!(label("o/r#5", true), "#5");
        assert_eq!(label("o/r#5", false), "o/r#5");
        assert_eq!(label("PVTI_x", true), "PVTI_x");
        assert_eq!(
            labelled(&[("o/r#5".into(), 4)], true),
            vec![("#5".to_string(), 4)]
        );
    }

    #[test]
    fn the_tickets_that_could_not_be_read_are_named_in_their_own_line() {
        assert_eq!(unread_line(&[], Some("x")), None);
        assert_eq!(
            unread_line(&["#5".into(), "PVTI_x".into()], Some("HTTP 500")).as_deref(),
            Some("Owner answers overdue: 2 tickets could not be read: #5, PVTI_x (HTTP 500)\n")
        );
        assert_eq!(
            unread_line(&["o/r#5".into()], None).as_deref(),
            Some("Owner answers overdue: 1 ticket could not be read: o/r#5\n")
        );
        let many: Vec<String> = (0..12).map(|i| format!("#{i}")).collect();
        assert!(
            unread_line(&many, Some(&"y".repeat(400)))
                .unwrap()
                .contains("#9, and 2 more (yyy")
        );
    }

    #[test]
    fn only_an_open_question_to_the_owner_on_a_blocked_or_review_ticket_waits() {
        let dev = agent("dev@h", Role::Dev);
        let mut q = msg(1, dev.clone(), "owner", Some(Kind::Question), "which?");
        q.created = NOW - 100;
        q.ts = crate::clock::format_ts(NOW - 90);
        let msgs = vec![q.clone()];
        // the signed ts counts, not the comment time
        for st in [Status::Blocked, Status::Review] {
            assert_eq!(
                owner_wait_since(&msgs, Some(st), Some("dev@h")),
                Some(NOW - 90)
            );
        }
        for st in [
            Status::Ready,
            Status::InProgress,
            Status::Done,
            Status::Backlog,
        ] {
            assert_eq!(owner_wait_since(&msgs, Some(st), Some("dev@h")), None);
        }
        assert_eq!(owner_wait_since(&msgs, None, Some("dev@h")), None);
        // an owner comment answers it
        let mut answered = msgs.clone();
        answered.push(msg(2, Sender::Owner, "coordinator", None, "this one"));
        assert_eq!(
            owner_wait_since(&answered, Some(Status::Blocked), Some("dev@h")),
            None
        );
        // a ts that cannot be read: the comment time
        let mut odd = q;
        odd.ts = String::new();
        assert_eq!(
            owner_wait_since(&[odd], Some(Status::Blocked), Some("dev@h")),
            Some(NOW - 100)
        );
        // the legacy `Needs Human` reads as Blocked
        assert_eq!(
            owner_wait_since(&msgs, Status::parse_board("Needs Human"), Some("dev@h")),
            Some(NOW - 90)
        );
    }

    #[test]
    fn a_withdrawn_question_or_one_of_another_dev_is_no_wait() {
        let dev = agent("dev@h", Role::Dev);
        let q = msg(1, dev, "owner", Some(Kind::Question), "which?");
        // the coordinator withdraws it: no wait; a plain coordinator answer does not
        let coord = agent("coord@h", Role::Coordinator);
        let withdraw = msg(
            2,
            coord.clone(),
            "dev@h",
            Some(Kind::Answer),
            &crate::protocol::acts::withdraw_body("decided without the owner"),
        );
        assert_eq!(
            owner_wait_since(&[q.clone(), withdraw], Some(Status::Blocked), Some("dev@h")),
            None
        );
        let plain = msg(2, coord.clone(), "dev@h", Some(Kind::Answer), "wait for it");
        assert_eq!(
            owner_wait_since(&[q.clone(), plain], Some(Status::Blocked), Some("dev@h")),
            Some(0)
        );
        // a question of a dev that is not the assignee opens nothing
        let other = msg(
            3,
            agent("other@h", Role::Dev),
            "owner",
            Some(Kind::Question),
            "?",
        );
        assert_eq!(
            owner_wait_since(
                std::slice::from_ref(&other),
                Some(Status::Review),
                Some("dev@h")
            ),
            None
        );
        // control: the same question counts for its own assignee, and a coordinator's always
        assert!(owner_wait_since(&[other], Some(Status::Review), Some("other@h")).is_some());
        let cq = msg(4, coord, "owner", Some(Kind::Question), "?");
        assert!(owner_wait_since(&[cq], Some(Status::Review), Some("dev@h")).is_some());
    }
}
