//! The path check of `assign` (spec/tickets#assignment): a warning when the ticket to assign
//! names a repo path that another open ticket in work names too. It never refuses, signs
//! nothing and changes no exit code. The pure part is [`crate::domain::overlap`].

use crate::ctx::AgentCtx;
use crate::domain::overlap::{self, Other};
use crate::rules::status::Status;
use crate::ticket::TicketRow;

/// The most other tickets whose bodies the check reads (one request). A longer list is cut,
/// and the warning says so.
pub(super) const MAX_OTHERS: usize = 50;

/// A ticket in work: In Progress, Review or Blocked, or Ready with an Agent (queued).
fn in_work(r: &TicketRow) -> bool {
    match r.status_board() {
        Some(Status::InProgress | Status::Review | Status::Blocked) => true,
        Some(Status::Ready) => r.agent.is_some(),
        _ => false,
    }
}

/// The other tickets in work that the check reads: not the ticket `item_id` itself, newest
/// change first, at most [`MAX_OTHERS`]. Returns them and the count before the cut.
fn others_in_work<'a>(rows: &'a [TicketRow], item_id: &str) -> (Vec<&'a TicketRow>, usize) {
    let mut work: Vec<&TicketRow> = rows
        .iter()
        .filter(|r| r.item_id != item_id && in_work(r))
        .collect();
    work.sort_by_key(|r| std::cmp::Reverse(r.updated));
    let all = work.len();
    work.truncate(MAX_OTHERS);
    (work, all)
}

/// Does the body name a path that the check compares? Without one, the check reads nothing.
pub(super) fn names_paths(body: &str) -> bool {
    !overlap::paths_of_body(body).is_empty()
}

/// The warning line of a check that could not read what it needs.
fn not_checked(why: &str) -> String {
    format!(
        "warning: the path check could not read the other tickets in work: {}\n",
        overlap::cut(why, 200)
    )
}

/// The warning lines of the path check for the ticket `key` (board item `item_id`) with the
/// body `body`. `rows`: the board rows of the tickets, or the error of their read. Reads the
/// bodies of the other tickets in work in one request, and only when the body names a path and
/// another ticket is in work. A failed read is a warning line too. Empty: nothing to say.
pub(super) fn warning(
    ac: &AgentCtx,
    (key, item_id): (&str, &str),
    body: &str,
    rows: Result<&[TicketRow], &str>,
) -> String {
    let mine = overlap::paths_of_body(body);
    if mine.is_empty() {
        return String::new();
    }
    let rows = match rows {
        Ok(r) => r,
        Err(e) => return not_checked(e),
    };
    let (work, all) = others_in_work(rows, item_id);
    if work.is_empty() {
        return String::new();
    }
    let ids: Vec<String> = work.iter().map(|r| r.item_id.clone()).collect();
    let bodies = match ac.ctx.board.read_issue_bodies(&ac.ctx.client, &ids) {
        Ok(b) => b,
        Err(e) => return not_checked(&e.to_string()),
    };
    let others: Vec<Other> = work
        .iter()
        .zip(bodies)
        .filter_map(|(r, b)| {
            let b = b.filter(|b| b.open)?;
            Some(Other {
                key: format!("{}#{}", r.repo, r.issue),
                status: r.status_str().unwrap_or("-").to_string(),
                agent: r.agent.clone(),
                paths: overlap::paths_of_body(&b.body),
            })
        })
        .collect();
    let hits = overlap::hits(key, &mine, &others);
    overlap::warning(&hits, (all > work.len()).then_some((work.len(), all)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::row;

    #[test]
    fn the_other_tickets_in_work_are_the_open_work_and_review_and_not_the_ticket_itself() {
        let rows = vec![
            row(1, "In Progress", Some("a@x"), None),
            row(2, "Review", Some("a@x"), None),
            row(3, "Blocked", Some("b@x"), None),
            row(4, "Ready", Some("b@x"), Some(2)),
            // not in work: Ready without an Agent, Backlog, Done, Dropped, no Status
            row(5, "Ready", None, None),
            row(6, "Backlog", None, None),
            row(7, "Done", Some("a@x"), None),
            row(8, "Dropped", Some("a@x"), None),
        ];
        let me = rows[0].item_id.clone();
        let (work, all) = others_in_work(&rows, &me);
        let issues: Vec<u64> = work.iter().map(|r| r.issue).collect();
        assert_eq!(issues, vec![2, 3, 4]);
        assert_eq!(all, 3);
    }

    #[test]
    fn the_list_is_cut_at_the_cap_and_keeps_the_newest_changes() {
        let rows: Vec<TicketRow> = (1..=(MAX_OTHERS as u64 + 3))
            .map(|n| TicketRow {
                updated: Some(n as i64),
                ..row(n, "In Progress", Some("a@x"), None)
            })
            .collect();
        let (work, all) = others_in_work(&rows, "none");
        assert_eq!((work.len(), all), (MAX_OTHERS, MAX_OTHERS + 3));
        // the newest change first; the three oldest are cut
        assert_eq!(work[0].issue, MAX_OTHERS as u64 + 3);
        assert!(work.iter().all(|r| r.issue > 3));
    }
}
