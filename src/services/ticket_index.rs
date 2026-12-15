//! The one place that finds the tickets of a board (spec/board#item-ids-are-the-source-of-truth).
//!
//! A ticket is an issue with the label `crew:work`; its board item id is named by the signed info
//! comment of the coordinator. This module lists those issues ([`each_ticket_issue`]), learns the
//! item ids into the local index, and reads the items by id with the retry for ids that GitHub
//! cannot resolve any more ([`read_items_retrying`]). It never lists the board items to find
//! tickets: that listing lags by minutes.

use super::Reader;
use crate::backend::record::{IssueState, IssueSummary, Record};
use crate::base::BackendError;
use crate::base::ItemId;
use crate::config::BoardConfig;
use crate::error::{CbError, CbResult};
use crate::feed;
use crate::items::ItemSnapshot;
use crate::registry::{Registry, Trust};
use crate::state::TicketIndex;
use crate::ticket::{TicketRow, WORK_LABEL, find_item_id, verified_messages};
use std::collections::{BTreeMap, BTreeSet};

/// How many times a read is repeated after GitHub named ids that it cannot resolve. The texts
/// of the two errors that name it ("... could not be read after N attempts") are a contract:
/// callers and tests match on them.
const ATTEMPTS: usize = 6;

/// One ticket as its issue shows it: the key `owner/repo#n`, the item id from the signed info
/// comment.
pub(crate) struct TicketLog {
    pub(crate) key: String,
    pub(crate) item_id: crate::base::ItemId,
}

/// Which issues [`each_ticket_issue`] lists.
#[derive(Clone, Copy)]
enum Listing {
    /// The open issues, every page.
    Open,
    /// The newest closed issues (one page of 30, newest change first).
    Closed,
    /// Open and closed issues, every page.
    All,
}

/// The size of the closed sample of [`Listing::Closed`].
const CLOSED_SAMPLE: usize = 30;

/// Call `f` for every issue of the listing, in every repo of the initiative, that is not a pull
/// request, is not skipped by `skip(key, issue)` (decided before any comment is read) and has a
/// signed info comment that names its board item. An issue without one is left out.
fn each_ticket_issue(
    r: &Reader,
    trust: &Trust,
    listing: Listing,
    skip: impl Fn(&str, &IssueSummary) -> bool,
    mut f: impl FnMut(TicketLog),
) -> CbResult<()> {
    for repo in &r.cfg.repos {
        // The closed listing is a sample of one page; every other listing must be whole.
        let list = match listing {
            Listing::Open => r
                .client
                .issues_labelled(repo, WORK_LABEL, IssueState::Open)?,
            Listing::All => r
                .client
                .issues_labelled(repo, WORK_LABEL, IssueState::All)?,
            Listing::Closed => r
                .client
                .newest_closed_issues(repo, WORK_LABEL, CLOSED_SAMPLE)?,
        };
        for issue in list {
            let n = issue.number;
            let key = format!("{repo}#{n}");
            if skip(&key, &issue) {
                continue;
            }
            let (comments, _) =
                feed::issue_comments(r.client, repo, n, None, &r.cfg.maintainers().named_set())?;
            let msgs = verified_messages(&comments, r.cfg, trust);
            if let Some(item_id) = find_item_id(&msgs) {
                f(TicketLog { key, item_id });
            }
        }
    }
    Ok(())
}

/// One-time full scan (an empty cache): the open `crew:work` issues of every repo, and for
/// each the signed info comment of the coordinator. The issue list can lag by seconds; later
/// tickets arrive through the comment feed.
pub(crate) fn discover_tickets(r: &Reader, trust: &Trust, index: &mut TicketIndex) -> CbResult<()> {
    each_ticket_issue(
        r,
        trust,
        Listing::Open,
        |_, _| false,
        |t| {
            index.tickets.insert(t.key, t.item_id.to_string());
        },
    )?;
    index.tickets_scanned = true;
    Ok(())
}

/// The newest closed tickets (one page of 30 per repo, newest change first) that the index does
/// not know. [`discover_tickets`] lists open issues only, but the owner's merge closes the
/// ticket issue at once, and the tick must still find the board item of that ticket. A ticket
/// that is indexed already costs no read.
pub(crate) fn discover_closed_tickets(
    r: &Reader,
    trust: &Trust,
    index: &mut TicketIndex,
) -> CbResult<()> {
    let known: BTreeSet<String> = index.tickets.keys().cloned().collect();
    each_ticket_issue(
        r,
        trust,
        Listing::Closed,
        |key, _| known.contains(key),
        |t| {
            index.tickets.insert(t.key, t.item_id.to_string());
        },
    )
}

/// What [`discover_new_tickets`] saw in the issue lists.
pub(crate) struct IssueScan {
    /// The keys of the open `crew:work` issues (the whole list).
    pub(crate) open: BTreeSet<String>,
    /// The keys of the newest closed ones (the sample).
    pub(crate) closed: BTreeSet<String>,
    /// How many open issues have no signed info comment with a board item.
    pub(crate) open_no_ticket: usize,
}

/// One listing of [`discover_new_tickets`]: the keys of its issues, and how many of them have
/// no ticket. The tickets that the index does not know go to `found`. `memo` holds the
/// issues without a signed info comment with their `updated_at`: the comments of such an issue
/// are read again only when its `updated_at` differs (or when the list gave none). It is
/// written new from this listing.
fn scan_unknown(
    r: &Reader,
    trust: &Trust,
    listing: Listing,
    known: &BTreeSet<String>,
    memo: &mut BTreeMap<String, String>,
    found: &mut Vec<TicketLog>,
) -> CbResult<(BTreeSet<String>, usize)> {
    let seen = std::cell::RefCell::new(BTreeMap::new());
    let from = found.len();
    each_ticket_issue(
        r,
        trust,
        listing,
        |key, issue| {
            seen.borrow_mut()
                .insert(key.to_string(), issue.updated_at.clone());
            known.contains(key)
                || issue
                    .updated_at
                    .as_ref()
                    .is_some_and(|at| memo.get(key) == Some(at))
        },
        |t| found.push(t),
    )?;
    let seen = seen.into_inner();
    let no_ticket: Vec<(&String, &Option<String>)> = seen
        .iter()
        .filter(|(key, _)| !known.contains(*key) && !found[from..].iter().any(|t| &t.key == *key))
        .collect();
    let count = no_ticket.len();
    *memo = no_ticket
        .into_iter()
        .filter_map(|(key, at)| Some((key.clone(), at.clone()?)))
        .collect();
    Ok((seen.into_keys().collect(), count))
}

/// The tickets that the index does not know: the open `crew:work` issues of every repo (the
/// whole list) and the newest closed ones (the sample of [`discover_closed_tickets`]). Only an
/// issue that the index does not know costs a read of its comments; a known ticket costs none.
/// `open_no_ticket` and `closed_no_ticket` hold the issues that have no signed info comment,
/// with their `updated_at`: such an issue is read again only after a change. A read that fails
/// is the error of the call: nothing of a part of a list is used.
///
/// This is how a tick that does not read the item listing finds a ticket that this config dir
/// never saw: by its issue, as `status` does.
pub(crate) fn discover_new_tickets(
    r: &Reader,
    trust: &Trust,
    index: &mut TicketIndex,
    open_no_ticket: &mut BTreeMap<String, String>,
    closed_no_ticket: &mut BTreeMap<String, String>,
) -> CbResult<IssueScan> {
    let known: BTreeSet<String> = index.tickets.keys().cloned().collect();
    let mut found = Vec::new();
    let (open, count) = scan_unknown(r, trust, Listing::Open, &known, open_no_ticket, &mut found)?;
    let (closed, _) = scan_unknown(
        r,
        trust,
        Listing::Closed,
        &known,
        closed_no_ticket,
        &mut found,
    )?;
    for t in found {
        index.tickets.insert(t.key, t.item_id.to_string());
    }
    Ok(IssueScan {
        open,
        closed,
        open_no_ticket: count,
    })
}

/// Every issue with the `crew:work` label in every repo, closed ones too, with its signed info
/// comment. An issue without an info comment is left out.
pub(crate) fn all_ticket_logs(r: &Reader, trust: &Trust) -> CbResult<Vec<TicketLog>> {
    let mut logs = Vec::new();
    each_ticket_issue(r, trust, Listing::All, |_, _| false, |t| logs.push(t))?;
    Ok(logs)
}

/// Every item id of the board that crewboard can find, sorted and without duplicates. The item
/// listing of GitHub lags by minutes, so it only adds to the ids that are found without it: the
/// tickets of the local index and of the signed info comments of all `crew:work` issues, and the
/// agent items of the registry joins. `prune` needs every user of a value.
pub(crate) fn all_item_ids(
    r: &Reader,
    reg: &Registry,
    trust: &Trust,
    index: &TicketIndex,
) -> CbResult<Vec<ItemId>> {
    // `all_ticket_logs` reads every `crew:work` issue, open or closed, so it covers what a scan of
    // the open issues finds; the local index adds tickets that it knew before
    let logs = all_ticket_logs(r, trust)?;
    let mut ids: Vec<ItemId> = index
        .tickets
        .values()
        .map(|s| ItemId::from(s.as_str()))
        .collect();
    ids.extend(logs.iter().map(|l| l.item_id.clone()));
    ids.extend(r.board.list_item_ids(r.client)?);
    ids.extend(
        reg.agents
            .values()
            .filter_map(|e| e.join.as_ref().map(|j| j.item_id.clone())),
    );
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// The ids that a "Could not resolve to a node" GraphQL error names.
pub(crate) fn unresolvable_ids(message: &str) -> Vec<String> {
    const MARK: &str = "global id of '";
    let mut out = Vec::new();
    let mut rest = message;
    while let Some(i) = rest.find(MARK) {
        rest = &rest[i + MARK.len()..];
        if let Some(j) = rest.find('\'') {
            out.push(rest[..j].to_string());
            rest = &rest[j..];
        }
    }
    out
}

/// The outcome of [`read_items_retrying`].
enum Read {
    /// No id was left to read.
    Empty,
    /// The items of the ids, in the same order (`None`: GitHub returned no item for the id).
    Items(Vec<Option<ItemSnapshot>>),
    /// Every attempt ended in a node error; `ids` are the ids that were left after the last one.
    Exhausted { ids: Vec<ItemId> },
}

/// Read items by id. An id that GitHub cannot resolve (the item was deleted from the board) makes
/// `nodes(ids:)` answer with an error and no data: such ids are reported to `forget`, dropped,
/// and the read is repeated, so one deleted ticket never blinds the caller. Any other error is
/// returned as it is.
fn read_items_retrying(
    r: &Reader,
    ids: &[ItemId],
    mut forget: impl FnMut(&[String]),
) -> CbResult<Read> {
    let mut ids: Vec<ItemId> = ids.to_vec();
    for _ in 0..ATTEMPTS {
        if ids.is_empty() {
            return Ok(Read::Empty);
        }
        match r.board.read_items(r.client, &ids) {
            Ok(items) => return Ok(Read::Items(items)),
            Err(CbError::Network(BackendError::GraphQl(m))) => {
                let gone = unresolvable_ids(&m);
                if gone.is_empty() {
                    return Err(CbError::Network(BackendError::GraphQl(m)));
                }
                forget(&gone);
                ids.retain(|i| !gone.iter().any(|g| i == g.as_str()));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Read::Exhausted { ids })
}

/// Keys of a former repo name (after a transfer or rename) are no tickets of this board: they
/// go. The others get the spelling of the config (`repos`), so a ticket has one key also after
/// the config changed the case of a repo name (spec/messages#repo-names). When two spellings
/// of one ticket meet, the item id of the key in the config spelling wins; without such a key,
/// the id of the key that comes last in the order of the index (byte order of the key) wins.
pub(crate) fn fold_spellings(tickets: &mut BTreeMap<String, String>, repos: &[String]) {
    let mut exact: BTreeSet<String> = BTreeSet::new();
    for (key, id) in std::mem::take(tickets) {
        let Some((repo, n)) = key.rsplit_once('#') else {
            continue;
        };
        let Some(spelled) = repos.iter().find(|r| crate::base::same_repo(r, repo)) else {
            continue;
        };
        let to = format!("{spelled}#{n}");
        if spelled == repo {
            exact.insert(to.clone());
        } else if exact.contains(&to) {
            continue;
        }
        tickets.insert(to, id);
    }
}

/// Whether an item belongs to the project of the board (an item without a number does).
fn of_project(it: &ItemSnapshot, cfg: &BoardConfig) -> bool {
    it.project_number.is_none_or(|n| n == cfg.project_number)
}

/// Read the known tickets by id (spec/board#item-ids-are-the-source-of-truth: never from
/// `items()`). An id of another project is left out. An id that GitHub cannot resolve is
/// forgotten (removed from `tickets`) by [`read_items_retrying`].
pub(crate) fn read_ticket_rows(
    r: &Reader,
    tickets: &mut BTreeMap<String, String>,
) -> CbResult<Vec<TicketRow>> {
    Ok(read_ticket_rows_and_closed(r, tickets)?.rows)
}

/// The tickets of [`read_ticket_rows_and_closed`].
#[derive(Default)]
pub(crate) struct TicketRead {
    pub(crate) rows: Vec<TicketRow>,
    /// The items whose issue is closed.
    pub(crate) closed: BTreeSet<ItemId>,
    /// The items that are archived on the board.
    pub(crate) archived: BTreeSet<ItemId>,
}

/// [`read_ticket_rows`], and the item ids of the rows whose issue is closed.
pub(crate) fn read_ticket_rows_and_closed(
    r: &Reader,
    tickets: &mut BTreeMap<String, String>,
) -> CbResult<TicketRead> {
    fold_spellings(tickets, &r.cfg.repos);
    let ids: Vec<ItemId> = tickets.values().map(|s| ItemId::from(s.as_str())).collect();
    let read = read_items_retrying(r, &ids, |gone| tickets.retain(|_, id| !gone.contains(id)))?;
    let items = match read {
        Read::Empty => return Ok(TicketRead::default()),
        Read::Exhausted { ids } if !ids.is_empty() => {
            return Err(BackendError::Shape(format!(
                "ticket items could not be read after {ATTEMPTS} attempts"
            ))
            .into());
        }
        Read::Exhausted { .. } => return Ok(TicketRead::default()),
        Read::Items(items) => items,
    };
    // the keys that were read: `tickets` after the forgetting, in the order of the ids
    let mut closed = BTreeSet::new();
    let mut archived = BTreeSet::new();
    let rows = tickets
        .keys()
        .zip(items)
        .filter_map(|(key, it)| {
            let it = it.filter(|i| of_project(i, r.cfg))?;
            if it.issue_closed() {
                closed.insert(it.id.clone());
            }
            if it.archived {
                archived.insert(it.id.clone());
            }
            TicketRow::from_item(&it, key)
        })
        .collect();
    Ok(TicketRead {
        rows,
        closed,
        archived,
    })
}

/// Read items by id; an id that GitHub cannot resolve (the item was deleted) is left out and
/// the read repeats. Items of another project are left out.
pub(crate) fn read_items_tolerant(r: &Reader, ids: &[ItemId]) -> CbResult<Vec<ItemSnapshot>> {
    match read_items_retrying(r, ids, |_| {})? {
        Read::Empty => Ok(Vec::new()),
        Read::Items(items) => Ok(items
            .into_iter()
            .flatten()
            .filter(|i| of_project(i, r.cfg))
            .collect()),
        Read::Exhausted { .. } => Err(BackendError::Shape(format!(
            "items could not be read after {ATTEMPTS} attempts"
        ))
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_ticket_fold_to_the_config_spelling_deterministically() {
        let repos = vec!["Acme/Widgets".to_string(), "acme/gadgets".to_string()];
        let map = |v: &[(&str, &str)]| -> BTreeMap<String, String> {
            v.iter()
                .map(|(k, i)| ((*k).to_string(), (*i).to_string()))
                .collect()
        };
        // the key in the config spelling wins, in either byte order
        let mut t = map(&[
            ("acme/widgets#7", "PVTI_low"),
            ("Acme/Widgets#7", "PVTI_cfg"),
            ("ACME/WIDGETS#7", "PVTI_up"),
        ]);
        fold_spellings(&mut t, &repos);
        assert_eq!(t, map(&[("Acme/Widgets#7", "PVTI_cfg")]));
        // without it, the key that comes last in byte order wins
        let mut t = map(&[
            ("acme/widgets#7", "PVTI_low"),
            ("ACME/WIDGETS#7", "PVTI_up"),
        ]);
        fold_spellings(&mut t, &repos);
        assert_eq!(t, map(&[("Acme/Widgets#7", "PVTI_low")]));
        // another repo goes, another ticket stays apart
        let mut t = map(&[
            ("ACME/Gadgets#7", "PVTI_g"),
            ("acme/other#7", "PVTI_o"),
            ("Acme/Widgets#8", "PVTI_8"),
        ]);
        fold_spellings(&mut t, &repos);
        assert_eq!(
            t,
            map(&[("Acme/Widgets#8", "PVTI_8"), ("acme/gadgets#7", "PVTI_g")])
        );
    }

    #[test]
    fn the_ids_of_a_node_error_are_read_from_its_message() {
        let m = "Could not resolve to a node with the global id of 'PVTI_a'.; Could not resolve to a node with the global id of 'PVTI_b-c_1'.";
        assert_eq!(
            unresolvable_ids(m),
            vec!["PVTI_a".to_string(), "PVTI_b-c_1".to_string()]
        );
        // other errors name no id (control: the filter can say none)
        assert!(unresolvable_ids("Something else failed").is_empty());
        assert!(unresolvable_ids("").is_empty());
    }
}
