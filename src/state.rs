//! The local state file: `<config-dir>/state/<initiative>.<agent>.json`.
//!
//! One JSON file, one [`StateCache`]. The struct is split into one struct per feature. Each one is a
//! `#[serde(flatten)]` field of [`StateCache`], so the JSON keeps its flat field names and a file
//! that an older build wrote still loads.
//!
//! Most of the file is only a cache: deleting it costs reads, nothing more. Two parts are
//! **state**, not cache, and a lost file loses them:
//!
//! - `selftest_used` ([`SelftestState`]) is a replay guard. A selftest nonce that suppressed one
//!   forged comment must not suppress a second one. Without the file, the second forgery is
//!   treated as new.
//! - `deferred` ([`LivenessState`]) holds events that a `poll --quiet` found. Nothing else
//!   holds them, so a lost file loses those events.
//!
//! A third part is memory that GitHub cannot give back: `posted_notes` ([`NoteState`]), the ids of
//! the signed notes that this agent posted on tickets. A lost file loses it: a deletion of an
//! earlier note is then not seen (spec/security-details#deleted-notes).
//!
//! A fourth part is the memory of the registry chain: `registry_chain_seen` ([`PollState`]), the
//! registry issues that this host read, each with its lower bound and its freeze
//! (spec/board#registry-chain). A read whose chain differs in one of them is refused
//! (`registry-chain-cut`). A lost file loses the memory: the next read stores the chain it
//! finds.
//!
//! Only a cache (rebuilt by the next `watch` or read from GitHub): `etags`, `registry`, `polls`,
//! `last_ok`, `last_cursor` (statistics and ETags), the ticket index and snapshots, the
//! late-work memory (`late_*`), `liveness` (the last finding per agent, only to avoid
//! repeated events), `tick_requested`, `merged_told` and `owner_route_judged` (a lost entry
//! costs one read). `local_cursor` is the event cursor of a headless config dir; a lost one
//! starts the cursor again.
//!
//! Saving is locked and merges the two state parts. A `monitor` loop and a model command of the
//! same agent can run at once. [`StateCache::save`] takes an advisory lock (`<file>.lock`), reads
//! the file again, merges `selftest_used` (union) and `deferred` (the events this copy added are
//! added, the ones it consumed are removed, the ones a concurrent writer added stay), and writes
//! the result atomically. `posted_notes` is merged too (`NoteState::merge_disk`): a note that
//! a concurrent writer recorded stays, a note that it forgot stays forgotten. So are
//! `notes_recheck` and `notes_too_large` (a union; a mark that this copy cleared stays cleared).
//! `registry_chain_seen` is the one of this copy when the file did not change since the load;
//! else the longer chain when one is the start of the other, and else the chain of the file
//! (`merge_chain_seen`).
//! Every other key is cache: the copy that saves last wins, and a lost value costs one read.

pub mod feed_copy;

use crate::base::ignore::best_effort_output;
pub use crate::events::TicketSnap;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The whole state file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StateCache {
    #[serde(flatten)]
    pub poll: PollState,
    #[serde(flatten)]
    pub index: TicketIndex,
    #[serde(flatten)]
    pub selftest: SelftestState,
    #[serde(flatten)]
    pub liveness: LivenessState,
    #[serde(flatten)]
    pub late: LateState,
    #[serde(flatten)]
    pub tick: TickState,
    #[serde(flatten)]
    pub owner: OwnerState,
    #[serde(flatten)]
    pub notes: NoteState,
    #[serde(flatten)]
    pub signatures: SignatureMemory,
}

/// The first comment of each valid signed message that `watch` saw on this host (the copy rule,
/// spec/messages#replay-window). The copy sets of `watch`, the selftest rule and the unattended
/// counts start from it, so a copy stays a copy when its original was deleted or is outside the
/// read. An entry is kept for [`SIGNATURE_KEEP_SECS`] after the creation of its comment: a copy
/// fails the replay window after 20 minutes, and the rest allows for a host clock
/// that runs ahead of GitHub and for a late feed. An older binary ignores the key (and drops it
/// when it writes the file); a file without the key is an empty memory.
/// How long the memory keeps an entry after the creation of its comment: twice the 20 minutes
/// of `protocol::replay::COPY_LOOKBACK_SECS` (a test pins this). The prune compares the time of
/// GitHub with the clock of the host.
pub const SIGNATURE_KEEP_SECS: i64 = 2400;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignatureMemory {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen_signatures: Vec<SeenSignature>,
}

/// One remembered first use: the sender and the signature of a message, the id of the comment
/// that carried it first, and the `created_at` of that comment (Unix seconds).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeenSignature {
    pub from: String,
    pub sig: String,
    pub comment_id: u64,
    pub created: i64,
}

impl SignatureMemory {
    /// The remembered first uses: `(sender, signature, comment id)`, to start the copy rule of a
    /// read from (`protocol::replay::Seen::with_firsts`).
    pub fn firsts(&self) -> impl Iterator<Item = (&str, &str, u64)> {
        self.seen_signatures
            .iter()
            .map(|s| (s.from.as_str(), s.sig.as_str(), s.comment_id))
    }

    /// Remember the first uses of a read (`firsts`: `(sender, signature, comment id)`, from the
    /// copy rule of the read). `created_of` gives the `created_at` of a comment of the read; a
    /// first use whose comment the read lacks keeps what the memory has. Then drop what is older
    /// than [`SIGNATURE_KEEP_SECS`] at `now`.
    pub fn record<'a>(
        &mut self,
        firsts: impl IntoIterator<Item = (&'a str, &'a str, u64)>,
        created_of: impl Fn(u64) -> Option<i64>,
        now: i64,
    ) {
        for (from, sig, id) in firsts {
            if let Some(created) = created_of(id) {
                self.add(SeenSignature {
                    from: from.to_string(),
                    sig: sig.to_string(),
                    comment_id: id,
                    created,
                });
            }
        }
        self.prune(now);
    }

    /// The entries of a cache that another command saved in the meantime (`disk`): their union,
    /// the lower comment id for one signature, then the prune at `now`.
    pub fn merge_disk(&mut self, disk: &SignatureMemory, now: i64) {
        for s in &disk.seen_signatures {
            self.add(s.clone());
        }
        self.prune(now);
    }

    fn add(&mut self, new: SeenSignature) {
        match self
            .seen_signatures
            .iter_mut()
            .find(|s| s.from == new.from && s.sig == new.sig)
        {
            Some(s) if new.comment_id < s.comment_id => *s = new,
            Some(_) => {}
            None => self.seen_signatures.push(new),
        }
    }

    fn prune(&mut self, now: i64) {
        self.seen_signatures
            .retain(|s| s.created + SIGNATURE_KEEP_SECS >= now);
        self.seen_signatures.sort_by_key(|s| s.comment_id);
    }
}

/// ETags, poll statistics and cursors of `poll` and `watch`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PollState {
    #[serde(default)]
    pub etags: BTreeMap<String, String>,
    #[serde(default)]
    pub polls: u64,
    #[serde(default)]
    pub last_ok: Option<String>,
    /// The cursor text of the last successful cycle (for error lines).
    #[serde(default)]
    pub last_cursor: Option<String>,
    /// The registry issue comments with the ETag of the answer (a 304 needs the body).
    #[serde(default)]
    pub registry: Option<CachedComments>,
    /// The same for every later registry issue of the chain (spec/board#registry-chain), by
    /// issue number. `registry` stays the first issue (`registry_issue` of the board config).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub registry_more: BTreeMap<u64, CachedComments>,
    /// The registry issues that the last read of this host reached, the first one first
    /// (spec/board#registry-chain). State, not cache: a later read that does not reach every one
    /// of them again is refused (`registry-chain-cut`), so a deleted or edited
    /// `/crew registry-next` cannot hide the later log from this host. Each issue has the lower
    /// bound and the freeze that the read saw: a read with another one is refused too. Empty:
    /// no memory yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registry_chain_seen: Vec<SeenLink>,
    /// [`Self::registry_chain_seen`] as the file held it at the load.
    #[serde(skip)]
    pub registry_chain_loaded: LoadedChain,
    /// The own event cursor of a headless config dir (spec/agents#headless-coordinator): `poll` and
    /// `watch` read and move this one and never write the `Cursor` field of the shared agent item.
    #[serde(default)]
    pub local_cursor: Option<String>,
    /// `<repo>#<issue>` -> what the unread check of a headless config dir showed in a refusal
    /// (spec/events#unread-messages-on-a-ticket). A message that the mark covers counts as read
    /// there: a headless config dir never moves the board cursor that the check reads. A mark
    /// counts only in the model run that wrote it ([`PollState::unread_run`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unread_shown: BTreeMap<String, UnreadShown>,
    /// The start time of the last model run of the unattended coordinator in this config dir
    /// (Unix seconds; 0: none). The wake sets it before it starts a model, so each model run
    /// sees an unread message once: a mark of an earlier run does not count.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unread_run: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

pub use crate::base::SeenLink;

/// The chain memory as [`StateCache::load`] read it from the file. It is never written and
/// never compares: a save uses it to see whether the file changed since the load.
#[derive(Debug, Clone, Default)]
pub struct LoadedChain(Vec<SeenLink>);

impl PartialEq for LoadedChain {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for LoadedChain {}

/// Is the chain memory `a` the start of `b`: the same issues, and no value that both hold
/// differs? The last link of `a` is its current issue, so `b` may hold a freeze for it.
fn chain_starts(a: &[SeenLink], b: &[SeenLink]) -> bool {
    let same = |x: Option<u64>, y: Option<u64>| x.is_none() || y.is_none() || x == y;
    a.len() <= b.len()
        && a.iter().zip(b).enumerate().all(|(i, (x, y))| {
            x.issue == y.issue
                && same(x.from, y.from)
                && (i + 1 == a.len() || same(x.frozen_at, y.frozen_at))
        })
}

/// The chain memory that a save writes. `mine` is the memory of the copy that saves, `loaded`
/// is what that copy read from the file, and `disk` is the file now.
///
/// - The file did not change since the load: `mine` (its read was checked against `loaded`).
/// - The file has no memory now, and it had one at the load: the operator removed the key (the
///   way out of `registry-chain-cut`). It stays removed; the next read stores a chain.
/// - Another process wrote a memory meanwhile. When one chain is the start of the other, the
///   longer one stays, with the higher `read_to` for the same current issue. Else the chain of
///   the file stays: a stale copy never overwrites a different chain. The chain of the file
///   also stays when `mine` freezes the current issue of the file below its `read_to`.
fn merge_chain_seen(
    mine: Vec<SeenLink>,
    loaded: &[SeenLink],
    disk: Vec<SeenLink>,
) -> Vec<SeenLink> {
    if disk == loaded {
        return mine;
    }
    if disk.is_empty() || mine.is_empty() {
        return disk;
    }
    if chain_starts(&disk, &mine) {
        // the file holds a comment of its current issue that `mine` freezes away: the read of
        // `mine` did not see that memory, so the guard of the file stays
        if let (Some(d), Some(m)) = (disk.last(), mine.get(disk.len() - 1))
            && let (Some(r), Some(z)) = (d.read_to, m.frozen_at)
            && z < r
        {
            return disk;
        }
        let mut out = mine;
        if out.len() == disk.len()
            && let (Some(l), Some(d)) = (out.last_mut(), disk.last())
        {
            l.read_to = l.read_to.max(d.read_to);
        }
        return out;
    }
    disk
}

/// What the unread check of a headless config dir showed for one ticket.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnreadShown {
    /// The highest comment id that a refusal showed.
    pub id: u64,
    /// The latest update time (Unix seconds) of a comment that a refusal showed. A comment
    /// that changed after it (an owner comment that was edited) is shown again.
    pub updated: i64,
    /// The model run that wrote the mark ([`PollState::unread_run`] then).
    pub run: i64,
}

impl UnreadShown {
    /// Does the mark cover the comment version (`id`, `updated`) in the run `run`?
    pub fn covers(&self, run: i64, id: u64, updated: i64) -> bool {
        self.run == run && id <= self.id && updated <= self.updated
    }

    /// The mark after one more refusal of the run `run` showed up to (`id`, `updated`). A mark
    /// of another run starts again.
    pub fn with(self, run: i64, id: u64, updated: i64) -> UnreadShown {
        if self.run != run {
            return UnreadShown { id, updated, run };
        }
        UnreadShown {
            id: self.id.max(id),
            updated: self.updated.max(updated),
            run,
        }
    }
}

impl PollState {
    /// A model run of the unattended coordinator starts at `now`: no mark of an earlier run
    /// counts, and the map holds the marks of one run only. The run stamp never goes back.
    pub fn start_unread_run(&mut self, now: i64) {
        self.unread_run = now.max(self.unread_run + 1);
        self.unread_shown.clear();
    }
}

/// The ticket index and the last snapshot of each ticket.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TicketIndex {
    /// Ticket index (spec/board#item-ids-are-the-source-of-truth): `owner/repo#n` -> item id,
    /// learned from the signed info comments of the coordinator. A cache only: it can be rebuilt by
    /// `watch`.
    #[serde(default)]
    pub tickets: BTreeMap<String, String>,
    /// The one-time full scan of the open `crew:work` issues has run.
    #[serde(default)]
    pub tickets_scanned: bool,
    /// Status and agent of each known ticket at the last cycle (item id -> snapshot), to
    /// report changes. Ticket commands update it after their own writes.
    #[serde(default)]
    pub ticket_snaps: BTreeMap<String, TicketSnap>,
}

impl TicketIndex {
    /// Forget the tickets whose repo is not one of `repos`, and ask for a new full scan if any
    /// was forgotten. After a repo transfer or rename the index still holds keys under the old
    /// name; they would show as tickets that do not exist (a cache only, so nothing is lost).
    pub fn drop_foreign(&mut self, repos: &[String]) {
        let before = self.tickets.len();
        self.tickets.retain(|key, _| {
            key.rsplit_once('#')
                .is_some_and(|(repo, _)| repos.iter().any(|r| crate::base::same_repo(r, repo)))
        });
        if self.tickets.len() != before {
            self.tickets_scanned = false;
        }
    }
}

/// The selftest replay guard. This is state, not cache.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelftestState {
    /// Selftest nonces that suppressed one forged comment already (spec/messages#selftest): a
    /// second forgery with the same nonce alerts. Pruned after one hour.
    #[serde(default)]
    pub selftest_used: BTreeMap<String, (u64, i64)>,
}

/// The coordinator's liveness findings and the events that wait for the next real poll.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LivenessState {
    /// The coordinator's last finding per agent (`stale` or `dead`, and keys such as
    /// `wake-failing:<agent>` with the `since` time of its streak), so that a change is
    /// reported once as an event. The board decides what is done; this only decides what is
    /// printed again.
    #[serde(default)]
    pub liveness: BTreeMap<String, String>,
    /// Events that the duties found during a `poll --quiet` (a peek prints nothing): the next
    /// real `poll` or `watch` prints them first. This is state, not cache.
    #[serde(default)]
    pub deferred: Vec<crate::events::Event>,
    /// The `deferred` events of the file at load time, so that a save can tell what this copy
    /// added and what it consumed. Not part of the file.
    #[serde(skip)]
    pub(crate) deferred_loaded: Vec<crate::events::Event>,
    /// Tickets (item ids) whose board Status the signed log did not support at the last check:
    /// the next cycle looks again before it tells the owner (`ops::log_check`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub status_pending: BTreeSet<String>,
    /// Tickets (item ids) that another writer moved out of Done or Dropped and that the Status
    /// check has not read yet, with the time (Unix seconds) of the move that a cycle saw. A cycle
    /// reads at most `ops::log_check::SETBACKS_PER_CYCLE` of them, the oldest first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setback_queue: BTreeMap<String, i64>,
}

/// The memory of the late-work duty. The keys `stale_seen`, `stale_checked`,
/// `stale_tick_checked` and `stale_green` are read as aliases.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LateState {
    /// Late waits that were given as events (spec/events#stale-work): `<item id>|<case>` ->
    /// head SHA or `-`. A wait comes once per value.
    #[serde(default, alias = "stale_seen")]
    pub late_seen: BTreeMap<String, String>,
    /// When `poll` or `watch` read GitHub for the late waits last (Unix seconds).
    #[serde(default, alias = "stale_checked")]
    pub late_checked: Option<i64>,
    /// When `poll` or `watch` read GitHub for `ci-finished` last (Unix seconds). Apart from
    /// `late_checked`: its throttle is shorter (60 seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub late_ci_checked: Option<i64>,
    /// When the headless `tick` read GitHub for the late waits last (Unix seconds). Apart from
    /// `late_checked`, so neither starves the other.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "stale_tick_checked"
    )]
    pub late_tick_checked: Option<i64>,
    /// Head SHA -> Unix time since when its CI is green. CI that is green on a SHA stays green.
    #[serde(default, alias = "stale_green")]
    pub late_green: BTreeMap<String, i64>,
}

fn no_items(n: &usize) -> bool {
    *n == 0
}

/// What the headless `tick` did already (spec/agents#headless-coordinator).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TickState {
    /// `<repo>#<issue>` -> id of the `done` comment for which a merge attempt already sent a
    /// request to the dev. The tick does not send it again.
    #[serde(default)]
    pub tick_requested: BTreeMap<String, u64>,
    /// `<repo>#<issue>` -> id of the latest `done` comment for which the tick started the checks
    /// of a `checks:` Gate. The tick starts them once per `done`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks_started: BTreeMap<String, u64>,
    /// `<repo>#<issue>` -> how many times the tick started the checks of the ticket.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks_runs: BTreeMap<String, u32>,
    /// `tick`: item id of an In Progress ticket -> the URL of the merged PR about which
    /// the dev was told already. A told PR is not read again. A cache only: the signed `info` on
    /// the ticket is the truth, and a lost cache costs one read, not a second `info`.
    #[serde(default)]
    pub merged_told: BTreeMap<String, String>,
    /// The UTC day (`YYYY-MM-DD`) on which the tick last looked at the daily digest. One look
    /// per day: the tick then reads `daily_digest` of AUTHORITY.md and posts when it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest_day: Option<String>,
    /// A floor of the verdict count of the unattended coordinator
    /// (spec/agents#unattended-coordinator): a UTC day (`YYYY-MM-DD`) and a count of that day.
    /// A command of the unattended coordinator notes the count here before it posts a verdict,
    /// so a comment that is deleted or edited later does not lower the count of this host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_floor: Option<(String, u32)>,
    /// The same floor for the stamped messages of the day (verdicts and other messages).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_messages_floor: Option<(String, u32)>,
    /// The same floor for the stamped questions to the owner of the day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_asks_floor: Option<(String, u32)>,
    /// `<repo>#<issue>` -> a floor of the unattended verdicts on that ticket, noted before the
    /// post of a verdict. A deleted or edited verdict does not lower the count of the ticket on
    /// this host.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unattended_tickets: BTreeMap<String, TicketFloor>,
    /// The board items of the judgment list whose ticket a scan of the issues did not find.
    /// The tick scans again only when an item that is not in this list appears.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unattended_unknown: Vec<String>,
    /// The archived board items of ended tickets that the tick has read by id
    /// (spec/events#size-limits). The item listing leaves an archived item out, so the tick
    /// reads the tickets of the index that the listing does not name, to find an open ticket
    /// whose item is archived. An item in this list is not read again: nothing can change an
    /// archived item, and a restored item is in the listing again and leaves the list.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub archived_ended: std::collections::BTreeSet<String>,
    /// The UTC day (`YYYY-MM-DD`) of the last tick that read the whole item listing of the
    /// board (spec/events#size-limits). On a board with more than 100 listed items, the first
    /// tick of a UTC day reads it; each other tick reads only the items of the tickets that
    /// did not end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_read_day: Option<String>,
    /// The number of items in that listing. A board of one listing page is read whole at
    /// every tick.
    #[serde(default, skip_serializing_if = "no_items")]
    pub full_read_items: usize,
    /// The node id of the project of that listing. The lists below belong to this board: a
    /// tick for another board reads the whole listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_read_board: Option<String>,
    /// The board items of the tickets that ended (Status Done or Dropped, and the issue
    /// closed), as a tick read them. A tick that does not read the whole listing does not read
    /// them. The tick that reads the whole listing writes the list new. An item leaves the list
    /// when its issue is open again.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub ended_items: std::collections::BTreeSet<String>,
    /// The listed board items with a Status in use whose ticket the index does not know (an
    /// item that a person put on the board), from the last read of the whole listing. The other
    /// ticks read them by id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub other_items: std::collections::BTreeSet<String>,
    /// `<repo>#<issue>` -> `updated_at` of the newest closed `crew:work` issues that have no
    /// signed info comment with a board item. The tick reads the comments of such an issue
    /// again only when its `updated_at` changes (a new comment changes it). The tick that
    /// reads the whole listing empties the list.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub closed_no_ticket: BTreeMap<String, String>,
    /// The same for the open `crew:work` issues without such a comment.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub open_no_ticket: BTreeMap<String, String>,
    /// Repo ([`crate::base::repo_key`]: lower case) -> what the tick last read from the comment
    /// feed of the UTC day for the verdict count. An unchanged feed then costs a conditional request, and a comment that is deleted
    /// or edited after a read does not lower the count of this host.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unattended_feed: BTreeMap<String, UnattendedFeed>,
    /// Item id of a Backlog ticket without an agent -> the `updatedAt` of the board item when
    /// the tick read its comments and the signed log said "no reassign returned it". The tick
    /// does not read the comments again while the item is unchanged.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unattended_not_returned: BTreeMap<String, String>,
    /// The UTC day (`YYYY-MM-DD`) for which the tick told the owner that the verdicts of the
    /// unattended coordinator are used. A memo only: the `event=` line of the note in the
    /// registry issue is the truth, and a lost memo costs one look at the registry messages
    /// that the tick has read anyway, not a second note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_spent_told: Option<String>,
    /// `<repo>#<issue>` -> what the tick saw on a Review ticket with a Gate in prose, while the
    /// unattended coordinator is on: the verify results of coordinators, the pass that waits for
    /// a merge, the passes that were noted when the ticket left Review, and the results that
    /// were gone at a later run (spec/agents#the-merge-mode). The headless merge of a prose Gate
    /// decides from it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub review_results: BTreeMap<String, SeenResults>,
}

/// What the tick saw on one ticket ([`TickState::review_results`]). Every part only grows, so
/// a save of an older copy of the state takes nothing away ([`SeenResults::merged`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeenResults {
    /// The comment ids of the verify results, at most [`MAX_SEEN_RESULTS`] (the newest).
    pub ids: Vec<u64>,
    /// When the tick last saw the ticket in Review (Unix seconds). An entry that is older than
    /// [`NOTE_KEEP_SECS`] is forgotten, unless it holds something ([`SeenResults::holds`]): the
    /// ticket left Review long ago.
    pub at: i64,
    /// The stamped pass of the latest `done` that the tick saw last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<SeenPass>,
    /// The result ids that were noted when the ticket was not in Review at a tick, or when its
    /// board item changed after the tick first saw the pass. A pass among them never gives a
    /// headless merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<u64>,
    /// The results that a tick saw and that were gone at a later run: the comment id, and the
    /// time when the tick noticed it (Unix seconds).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<(u64, i64)>,
}

/// A stamped pass as the tick saw it ([`SeenResults::pass`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeenPass {
    /// The comment id of the verify result.
    pub id: u64,
    /// `updatedAt` of the board item at the first sight. A move of the ticket changes it.
    pub item_updated: String,
    /// The time of the first sight (Unix seconds).
    pub first: i64,
    /// The time of a later tick that saw the same pass on an unchanged board item. Only then
    /// the pass can give a headless merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<i64>,
}

/// How many result ids the tick keeps per ticket.
pub const MAX_SEEN_RESULTS: usize = 20;

/// `a` and `b` without a value twice, in rising order, the newest `keep`.
fn union_ids(a: &[u64], b: &[u64], keep: usize) -> Vec<u64> {
    let mut ids: Vec<u64> = a.iter().chain(b).copied().collect();
    ids.sort_unstable();
    ids.dedup();
    let cut = ids.len().saturating_sub(keep);
    ids.split_off(cut)
}

impl SeenResults {
    /// Does the entry hold a pass that left Review, or a gone result? Such an entry does not
    /// expire by its age: forgetting it would make the old pass a new one. The tick drops it
    /// when the issue is closed or the ticket left the board.
    pub fn holds(&self) -> bool {
        !self.left.is_empty() || !self.gone.is_empty()
    }

    /// Is the entry kept at `now`: it holds something, or the tick saw the ticket in Review
    /// less than [`NOTE_KEEP_SECS`] ago?
    pub fn kept(&self, now: i64) -> bool {
        self.holds() || now - self.at < NOTE_KEEP_SECS
    }

    /// These ids with `more`: no id twice, in rising order, the newest [`MAX_SEEN_RESULTS`].
    pub fn with(&self, more: &[u64], at: i64) -> SeenResults {
        SeenResults {
            ids: union_ids(&self.ids, more, MAX_SEEN_RESULTS),
            at: self.at.max(at),
            ..self.clone()
        }
    }

    /// The ids of `more` join the ids that left Review.
    pub fn with_left(&mut self, more: &[u64]) {
        self.left = union_ids(&self.left, more, 4 * MAX_SEEN_RESULTS);
    }

    /// Note that the result `id` was gone at `at`, unless it is noted already.
    pub fn with_gone(&mut self, id: u64, at: i64) {
        if !self.gone.iter().any(|(g, _)| *g == id) {
            self.gone.push((id, at));
            self.gone.sort_unstable();
        }
    }

    /// This entry with what a concurrent writer saved (`disk`): the union of the ids, of the
    /// ids that left Review and of the gone results (the earlier time of one id); the later
    /// look; and the pass with the higher comment id. For one pass: the earlier first sight and
    /// a confirmation that either copy has.
    pub fn merged(&self, disk: &SeenResults) -> SeenResults {
        let mut out = self.with(&disk.ids, disk.at);
        out.with_left(&disk.left);
        for (id, at) in &disk.gone {
            match out.gone.iter_mut().find(|(g, _)| g == id) {
                Some(mine) => mine.1 = mine.1.min(*at),
                None => out.gone.push((*id, *at)),
            }
        }
        out.gone.sort_unstable();
        out.pass = match (&self.pass, &disk.pass) {
            (Some(m), Some(d)) if m.id == d.id => Some(SeenPass {
                first: m.first.min(d.first),
                confirmed: match (m.confirmed, d.confirmed) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                },
                ..m.clone()
            }),
            (Some(m), Some(d)) => Some(if m.id > d.id { m.clone() } else { d.clone() }),
            (m, d) => m.clone().or_else(|| d.clone()),
        };
        out
    }
}

/// A floor of the unattended verdicts on one ticket ([`TickState::unattended_tickets`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TicketFloor {
    /// The verdicts on the ticket with the one that the command was about to post.
    pub count: u32,
    /// The highest comment id of the ticket when the floor was noted. A message that starts the
    /// count again (an owner comment, an assignment without the `unattended:` line) and has a
    /// higher id ends the floor.
    pub after: u64,
    /// When the floor was noted (Unix seconds). An old floor is forgotten.
    pub at: i64,
}

/// One read of the comment feed of a repo for the verdict count ([`TickState::unattended_feed`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnattendedFeed {
    /// The UTC day (`YYYY-MM-DD`) of the read. The values of another day count for nothing.
    pub day: String,
    /// The ETag of the first page of the feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// The stamped verify results that the read counted, never below an earlier read of the day.
    pub verdicts: u32,
    /// The highest `n` of a valid `unattended:` line, never below an earlier read of the day.
    pub highest: u32,
    /// The stamped messages that the read counted, never below an earlier read of the day.
    #[serde(default)]
    pub messages: u32,
    /// The stamped questions to the owner that the read counted, never below an earlier read of
    /// the day.
    #[serde(default)]
    pub asks: u32,
}

/// The floor of a UTC day that is later, or the higher count of one day.
fn later_day_floor(a: Option<(String, u32)>, b: Option<(String, u32)>) -> Option<(String, u32)> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) if a.0 == b.0 => Some((a.0, a.1.max(b.1))),
        (Some(a), Some(b)) => Some(if a.0 > b.0 { a } else { b }),
    }
}

impl TickState {
    /// Take the counts of the unattended coordinator that a concurrent writer saved (`disk`)
    /// into this copy, so that a save of a copy that was loaded earlier lowers none of them.
    /// A floor of a day: the later day, and the higher count of one day. A floor of a ticket:
    /// the one that was noted at the higher comment id, and the higher count of one id. The memo
    /// of a feed: the later day, and the higher counts of one day.
    pub(crate) fn merge_unattended(&mut self, disk: &TickState) {
        // the results that a concurrent writer noted stay: an id is never taken away by a save
        // of an older copy. An entry that is too old is not taken from the file again.
        let now = crate::clock::now_epoch();
        for (key, d) in disk.review_results.iter().filter(|(_, d)| d.kept(now)) {
            let merged = match self.review_results.get(key) {
                Some(mine) => mine.merged(d),
                None => d.clone(),
            };
            self.review_results.insert(key.clone(), merged);
        }
        for (mine, theirs) in [
            (&mut self.unattended_floor, &disk.unattended_floor),
            (
                &mut self.unattended_messages_floor,
                &disk.unattended_messages_floor,
            ),
            (&mut self.unattended_asks_floor, &disk.unattended_asks_floor),
        ] {
            *mine = later_day_floor(mine.take(), theirs.clone());
        }
        for (key, d) in &disk.unattended_tickets {
            let keep = self
                .unattended_tickets
                .get(key)
                .is_some_and(|m| (m.after, m.count) >= (d.after, d.count));
            if !keep {
                self.unattended_tickets.insert(key.clone(), d.clone());
            }
        }
        for (repo, d) in &disk.unattended_feed {
            merge_feed(&mut self.unattended_feed, crate::base::repo_key(repo), d);
        }
    }

    /// Key the feed memos by [`crate::base::repo_key`]. A file of an older build, or of a config
    /// that spelled the repo in another case, can hold one repo under two spellings: they become
    /// one entry (the later day, the higher counts of one day), so a change of the case keeps
    /// the ETag and the floor.
    pub(crate) fn normalize_feed_keys(&mut self) {
        if self
            .unattended_feed
            .keys()
            .all(|k| crate::base::repo_key(k) == *k)
        {
            return;
        }
        for (repo, d) in std::mem::take(&mut self.unattended_feed) {
            merge_feed(&mut self.unattended_feed, crate::base::repo_key(&repo), &d);
        }
    }
}

/// Merge the feed memo `d` into the entry `key`: the later day, and the higher counts of one
/// day. The ETag of the entry stays (the counts are floors, so an unchanged feed under the kept
/// ETag cannot lower them).
fn merge_feed(map: &mut BTreeMap<String, UnattendedFeed>, key: String, d: &UnattendedFeed) {
    match map.get_mut(&key) {
        None => {
            map.insert(key, d.clone());
        }
        Some(m) if m.day == d.day => {
            m.verdicts = m.verdicts.max(d.verdicts);
            m.highest = m.highest.max(d.highest);
            m.messages = m.messages.max(d.messages);
            m.asks = m.asks.max(d.asks);
        }
        Some(m) if m.day < d.day => *m = d.clone(),
        Some(_) => {}
    }
}

/// The owner-route safety net.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OwnerState {
    /// Owner-route safety net (spec/tickets#workflow-files-the-owner-route): item id of a
    /// `Done` ticket -> the `updated` time of its board item when the net judged it. A judged
    /// ticket is not read again until the item changes.
    #[serde(default)]
    pub owner_route_judged: BTreeMap<String, String>,
    /// Unix time of the last run of the `needs-owner` label duty (`ops/needs_owner_sync.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_owner_checked: Option<i64>,
}

/// Per ticket, at most this many notes are remembered (the newest by comment id).
pub const MAX_NOTES_PER_TICKET: usize = 20;
/// At most this many tickets are remembered; above it, the ticket whose newest note is the oldest
/// goes first.
pub const MAX_NOTE_TICKETS: usize = 300;
/// A ticket whose newest note is older than this (90 days, in seconds) is forgotten. A closed
/// ticket gets no new note, so its memory ends 90 days after the close.
pub const NOTE_KEEP_SECS: i64 = 90 * 24 * 3600;

/// What a remembered note is (`ops::own_notes::note_kind`). The state file holds the kebab-case
/// name (`close`, `verify-pass`, `verify-fail`, `assignment`, `reassign`, `creation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteKind {
    /// A close note of every kind (Done or Dropped).
    Close,
    VerifyPass,
    VerifyFail,
    Assignment,
    Reassign,
    Creation,
    /// A name that this build does not know (a file of a later build): kept with its name, so
    /// that the file still loads and a save writes the name back as it was.
    Other(String),
}

impl NoteKind {
    /// The name in the state file and in the event text.
    pub fn as_str(&self) -> &str {
        match self {
            NoteKind::Close => "close",
            NoteKind::VerifyPass => "verify-pass",
            NoteKind::VerifyFail => "verify-fail",
            NoteKind::Assignment => "assignment",
            NoteKind::Reassign => "reassign",
            NoteKind::Creation => "creation",
            NoteKind::Other(name) => name,
        }
    }

    /// The kind of a name in the state file.
    fn of_name(name: &str) -> Self {
        match name {
            "close" => NoteKind::Close,
            "verify-pass" => NoteKind::VerifyPass,
            "verify-fail" => NoteKind::VerifyFail,
            "assignment" => NoteKind::Assignment,
            "reassign" => NoteKind::Reassign,
            "creation" => NoteKind::Creation,
            other => NoteKind::Other(other.to_string()),
        }
    }
}

impl Serialize for NoteKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for NoteKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(NoteKind::of_name(&String::deserialize(d)?))
    }
}

/// One signed note that this agent posted on a ticket.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostedNote {
    /// The GitHub comment id.
    pub id: u64,
    /// What the note is.
    pub kind: NoteKind,
    /// When it was posted (Unix seconds).
    pub at: i64,
}

/// The signed notes that this agent posted on tickets (`owner/repo#n` -> notes, oldest first), so
/// that the coordinator sees when one of them is deleted (`ops::own_notes`,
/// spec/security-details#deleted-notes). GitHub cannot give this back: a lost file loses it.
///
/// Bound: per ticket the newest [`MAX_NOTES_PER_TICKET`] notes; at most [`MAX_NOTE_TICKETS`]
/// tickets; a ticket whose newest note is older than [`NOTE_KEEP_SECS`] is forgotten.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub posted_notes: BTreeMap<String, Vec<PostedNote>>,
    /// Tickets (`owner/repo#n`) whose comments a later cycle reads again (the last read failed,
    /// a gone note waits until its event is reported, or the board Status contradicts the signed
    /// log while a remembered close note is still there), with the time (Unix seconds) of the
    /// mark or of the last read that kept it. A cycle reads at most
    /// `ops::own_notes::RECHECKS_PER_CYCLE` of them, the oldest first, so the reads rotate.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "recheck_any"
    )]
    pub notes_recheck: BTreeMap<String, i64>,
    /// The note ids of the file when this copy last read it, so that a merge can tell what a
    /// concurrent writer added or forgot. Not part of the file.
    #[serde(skip)]
    pub(crate) notes_loaded: BTreeSet<u64>,
    /// The recheck marks of the file when this copy last read it (see `notes_loaded`). Not part
    /// of the file.
    #[serde(skip)]
    pub(crate) recheck_loaded: BTreeMap<String, i64>,
    /// Tickets (`owner/repo#n`) whose comment list had more pages than crewboard reads at the
    /// last read, and whose `notes-not-checked` event was shown and reported, with the time
    /// (Unix seconds) of that read. Their notes stay. Such a ticket is read again when its board
    /// row changes, or [`TOO_LARGE_RECHECK_SECS`] after the last read, and not in every cycle
    /// (a read costs `MAX_PAGES` pages); a read that is complete again removes the entry
    /// (`ops::own_notes`). The Status check of the cycle (`ops::log_check`) uses it too, also for
    /// a ticket without notes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes_too_large: BTreeMap<String, i64>,
    /// The `notes_too_large` entries of the file when this copy last read it (see
    /// `notes_loaded`). Not part of the file.
    #[serde(skip)]
    pub(crate) too_large_loaded: BTreeMap<String, i64>,
}

/// A ticket of [`NoteState::notes_too_large`] is read again this long (6 hours, in seconds) after
/// its last read, also when its board row did not change.
pub const TOO_LARGE_RECHECK_SECS: i64 = 6 * 3600;

/// Merge one map of marks of this copy (`mine`) with the map of the file (`disk`). `loaded`: the
/// map of the file when this copy last read it. A mark of the file that this copy did not see
/// was set by a concurrent writer: it is added. A mark that this copy set or moved stays. A mark
/// that this copy cleared stays cleared, and a mark that a concurrent writer cleared goes when
/// this copy did not touch it.
fn merge_marks(
    mine: &mut BTreeMap<String, i64>,
    loaded: &BTreeMap<String, i64>,
    disk: &BTreeMap<String, i64>,
) {
    mine.retain(|k, at| disk.contains_key(k) || loaded.get(k) != Some(at));
    for (k, at) in disk {
        if !mine.contains_key(k) && loaded.get(k) != Some(at) {
            mine.insert(k.clone(), *at);
        }
    }
}

/// `notes_recheck` as a map, or as the list that an earlier build wrote (each mark then counts as
/// the oldest).
fn recheck_any<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Form {
        Map(BTreeMap<String, i64>),
        List(Vec<String>),
    }
    Ok(match Form::deserialize(d)? {
        Form::Map(m) => m,
        Form::List(l) => l.into_iter().map(|k| (k, 0)).collect(),
    })
}

impl NoteState {
    /// Mark a ticket for a recheck at `now` (a mark that is there already moves to `now`: it
    /// goes to the back of the rotation).
    pub fn mark(&mut self, ticket: &str, now: i64) {
        self.notes_recheck.insert(ticket.to_string(), now);
    }

    /// The remembered notes of one ticket, oldest first.
    pub fn of(&self, ticket: &str) -> &[PostedNote] {
        self.posted_notes.get(ticket).map_or(&[], Vec::as_slice)
    }

    /// Every remembered note id.
    pub fn ids(&self) -> BTreeSet<u64> {
        self.posted_notes.values().flatten().map(|n| n.id).collect()
    }

    /// Remember a note, then apply the bound.
    pub fn record(&mut self, ticket: &str, note: PostedNote, now: i64) {
        let list = self.posted_notes.entry(ticket.to_string()).or_default();
        if !list.iter().any(|n| n.id == note.id) {
            list.push(note);
        }
        self.bound(now);
    }

    /// Forget one note (it was reported, or it is gone for another reason).
    pub fn forget(&mut self, ticket: &str, id: u64) {
        if let Some(list) = self.posted_notes.get_mut(ticket) {
            list.retain(|n| n.id != id);
            if list.is_empty() {
                self.posted_notes.remove(ticket);
                self.notes_recheck.remove(ticket);
            }
        }
    }

    /// Forget the tickets whose repo is not one of `repos` (a transfer or a rename).
    pub fn drop_foreign(&mut self, repos: &[String]) {
        let ours = |key: &str| {
            key.rsplit_once('#')
                .is_some_and(|(repo, _)| repos.iter().any(|r| crate::base::same_repo(r, repo)))
        };
        self.posted_notes.retain(|k, _| ours(k));
        self.notes_recheck.retain(|k, _| ours(k));
        self.notes_too_large.retain(|k, _| ours(k));
    }

    /// Put the keys of a file that an older build wrote (`TicketRef::key`: the repo in lower case)
    /// together. The notes of `Org/Repo#7` and `org/repo#7` are one list.
    pub(crate) fn normalize_keys(&mut self) {
        let odd: Vec<String> = self
            .posted_notes
            .keys()
            .filter(|k| k.to_ascii_lowercase() != **k)
            .cloned()
            .collect();
        for k in odd {
            if let Some(list) = self.posted_notes.remove(&k) {
                let to = self.posted_notes.entry(k.to_ascii_lowercase()).or_default();
                for n in list {
                    if !to.iter().any(|x| x.id == n.id) {
                        to.push(n);
                    }
                }
            }
        }
        self.notes_recheck = std::mem::take(&mut self.notes_recheck)
            .into_iter()
            .map(|(k, at)| (k.to_ascii_lowercase(), at))
            .collect();
        self.notes_too_large = std::mem::take(&mut self.notes_too_large)
            .into_iter()
            .map(|(k, at)| (k.to_ascii_lowercase(), at))
            .collect();
    }

    /// Apply the bound of the type text.
    pub fn bound(&mut self, now: i64) {
        self.normalize_keys();
        for list in self.posted_notes.values_mut() {
            list.sort_by_key(|n| n.id);
            let extra = list.len().saturating_sub(MAX_NOTES_PER_TICKET);
            list.drain(..extra);
        }
        let newest = |l: &Vec<PostedNote>| l.iter().map(|n| n.at).max().unwrap_or(i64::MIN);
        self.posted_notes
            .retain(|_, l| !l.is_empty() && newest(l) > now - NOTE_KEEP_SECS);
        if self.posted_notes.len() > MAX_NOTE_TICKETS {
            let mut by_age: Vec<(i64, String)> = self
                .posted_notes
                .iter()
                .map(|(k, l)| (newest(l), k.clone()))
                .collect();
            by_age.sort();
            for (_, k) in by_age
                .iter()
                .take(self.posted_notes.len() - MAX_NOTE_TICKETS)
            {
                self.posted_notes.remove(k);
            }
        }
        let kept: BTreeSet<String> = self.posted_notes.keys().cloned().collect();
        self.notes_recheck.retain(|k, _| kept.contains(k));
        // A too-large ticket may have no notes (the Status check): its entry has its own bound.
        self.notes_too_large
            .retain(|_, at| *at > now - NOTE_KEEP_SECS);
        if self.notes_too_large.len() > MAX_NOTE_TICKETS {
            let mut by_age: Vec<(i64, String)> = self
                .notes_too_large
                .iter()
                .map(|(k, at)| (*at, k.clone()))
                .collect();
            by_age.sort();
            for (_, k) in by_age
                .iter()
                .take(self.notes_too_large.len() - MAX_NOTE_TICKETS)
            {
                self.notes_too_large.remove(k);
            }
        }
    }

    /// What this copy read from the file: the keys in one spelling, and the ids and marks of the
    /// file as the base of the next merge.
    pub(crate) fn loaded(&mut self) {
        self.normalize_keys();
        self.notes_loaded = self.ids();
        self.recheck_loaded = self.notes_recheck.clone();
        self.too_large_loaded = self.notes_too_large.clone();
    }

    /// Merge the notes of the file (`disk`) into this copy. A note that the file has and this
    /// copy did not know at its last read was recorded by a concurrent writer: it is added. A
    /// note that this copy knew from the file and that the file does not have any more was
    /// forgotten by a concurrent writer: it goes. A note that this copy forgot stays forgotten.
    ///
    /// The recheck marks are a union: a mark of the file that this copy did not see at its last
    /// read was set by a concurrent writer and is added; a mark that this copy set or moved since
    /// then stays. A mark that this copy cleared on purpose (it read the mark from the file and
    /// does not have it now) stays cleared, and a mark that a concurrent writer cleared goes when
    /// this copy did not touch it. Afterwards this copy counts the file's ids and marks as read.
    pub(crate) fn merge_disk(&mut self, disk: &NoteState, now: i64) {
        let on_disk = disk.ids();
        let known = std::mem::take(&mut self.notes_loaded);
        for list in self.posted_notes.values_mut() {
            list.retain(|n| on_disk.contains(&n.id) || !known.contains(&n.id));
        }
        let here = self.ids();
        for (ticket, list) in &disk.posted_notes {
            for n in list
                .iter()
                .filter(|n| !known.contains(&n.id) && !here.contains(&n.id))
            {
                self.posted_notes
                    .entry(ticket.clone())
                    .or_default()
                    .push(n.clone());
            }
        }
        let marked = std::mem::take(&mut self.recheck_loaded);
        merge_marks(&mut self.notes_recheck, &marked, &disk.notes_recheck);
        let large = std::mem::take(&mut self.too_large_loaded);
        merge_marks(&mut self.notes_too_large, &large, &disk.notes_too_large);
        self.bound(now);
        self.notes_loaded = on_disk;
        self.recheck_loaded = disk.notes_recheck.clone();
        self.too_large_loaded = disk.notes_too_large.clone();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CachedComments {
    pub etag: String,
    pub comments: Vec<crate::comments::Comment>,
    /// The comments carry the user id of their author. A cache of an older version does not;
    /// its ETag is not used, so the next read fills the ids.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_ids: bool,
}

impl StateCache {
    /// The cursor text to show when a cycle failed before it could read the real one.
    pub fn last_cursor_hint(&self) -> String {
        self.poll
            .last_cursor
            .clone()
            .unwrap_or_else(|| "unknown".into())
    }

    /// A missing file is the empty state (a first run, no warning). Any other failure to read it
    /// is tried once more after a short pause (an older binary may be writing in place, or a
    /// scanner may hold the file). If it still fails, the run goes on with empty state and one
    /// warning on stderr, which tells the two cases apart:
    /// - the content is not valid JSON: the file is COPIED to `<name>.corrupt-<unix secs>` (the
    ///   live path is never renamed, so a writer that finishes later loses nothing; the next save
    ///   replaces it);
    /// - the file cannot be read (permissions, I/O): nothing is copied, the file stays.
    pub fn load(path: &Path) -> Self {
        Self::load_with(
            path,
            &mut std::io::stderr(),
            &|p| std::fs::read_to_string(p),
            std::time::Duration::from_millis(200),
        )
    }

    pub(crate) fn load_with(
        path: &Path,
        warn: &mut dyn std::io::Write,
        read: &dyn Fn(&Path) -> std::io::Result<String>,
        pause: std::time::Duration,
    ) -> Self {
        use std::io::ErrorKind;
        let mut last = String::new();
        let mut parse_failed = false;
        for attempt in 0..2 {
            if attempt > 0 {
                crate::clock::pause(pause);
            }
            match read(path) {
                Ok(text) => match serde_json::from_str::<Self>(&text) {
                    Ok(mut s) => {
                        s.liveness.deferred_loaded = s.liveness.deferred.clone();
                        s.notes.loaded();
                        s.tick.normalize_feed_keys();
                        s.poll.registry_chain_loaded =
                            LoadedChain(s.poll.registry_chain_seen.clone());
                        return s;
                    }
                    Err(e) => {
                        parse_failed = true;
                        last = format!("not valid JSON: {e}");
                    }
                },
                Err(e) if e.kind() == ErrorKind::NotFound => return Self::default(),
                // invalid UTF-8 is damaged content, not an I/O problem
                Err(e) if e.kind() == ErrorKind::InvalidData => {
                    parse_failed = true;
                    last = format!("not valid UTF-8: {e}");
                }
                Err(e) => {
                    parse_failed = false;
                    last = format!("cannot be read ({:?}: {e})", e.kind());
                }
            }
        }
        let note = if parse_failed {
            let secs = crate::clock::now_epoch();
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".corrupt-{secs}"));
            let copy = path.with_file_name(name);
            match std::fs::copy(path, &copy) {
                Ok(_) => format!("a copy is in {}", copy.display()),
                Err(e) => format!("could not copy it to {}: {e}", copy.display()),
            }
        } else {
            "the file is left in place".to_string()
        };
        best_effort_output(writeln!(
            warn,
            "warning: state file {} {last}; {note}; starting with empty state",
            path.display()
        ));
        Self::default()
    }

    /// This copy, merged with the file as it is now (see the module text): the state parts of a
    /// concurrent writer are kept. A file that is missing or does not parse changes nothing.
    fn merged_with_disk(&self, path: &Path) -> Self {
        let Some(disk) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Self>(&t).ok())
        else {
            return self.clone();
        };
        let mut out = self.clone();
        for (k, v) in disk.selftest.selftest_used {
            out.selftest.selftest_used.entry(k).or_insert(v);
        }
        let consumed: Vec<_> = self
            .liveness
            .deferred_loaded
            .iter()
            .filter(|e| !self.liveness.deferred.contains(e))
            .collect();
        let mut merged: Vec<_> = disk
            .liveness
            .deferred
            .into_iter()
            .filter(|e| !consumed.contains(&e))
            .collect();
        for e in &self.liveness.deferred {
            if !merged.contains(e) {
                merged.push(e.clone());
            }
        }
        out.liveness.deferred = merged;
        out.notes.merge_disk(&disk.notes, crate::clock::now_epoch());
        out.tick.merge_unattended(&disk.tick);
        out.signatures
            .merge_disk(&disk.signatures, crate::clock::now_epoch());
        out.poll.registry_chain_seen = merge_chain_seen(
            std::mem::take(&mut out.poll.registry_chain_seen),
            &self.poll.registry_chain_loaded.0,
            disk.poll.registry_chain_seen,
        );
        out.poll.registry_chain_loaded = LoadedChain(out.poll.registry_chain_seen.clone());
        // the later model run wins; inside one run a message that one command showed stays
        // shown. A mark of an earlier run that an old copy brings back does not count, and it
        // is dropped here.
        out.poll.unread_run = out.poll.unread_run.max(disk.poll.unread_run);
        let run = out.poll.unread_run;
        for (key, theirs) in disk.poll.unread_shown {
            let mine = out.poll.unread_shown.entry(key).or_insert(theirs);
            if mine.run == theirs.run {
                *mine = mine.with(theirs.run, theirs.id, theirs.updated);
            } else if theirs.run > mine.run {
                *mine = theirs;
            }
        }
        out.poll.unread_shown.retain(|_, m| m.run == run);
        out
    }

    /// Read the state of `path`, let `change` change it and write it, all under the lock of the
    /// file: no other writer of the file comes between the read and the write. For a count that
    /// two processes must not both take (the budget of the unattended coordinator). An error of
    /// `change` writes nothing. A lock that cannot be taken and a write that fails are errors:
    /// the caller must not go on as if the change were saved.
    pub fn update_locked<R>(
        path: &Path,
        change: impl FnOnce(&mut StateCache) -> crate::error::CbResult<R>,
    ) -> crate::error::CbResult<R> {
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let _lock = crate::fsutil::lock_exclusive(Path::new(&lock_name)).map_err(|e| {
            crate::error::CbError::config(format!(
                "cannot lock state {}: {e}",
                Path::new(&lock_name).display()
            ))
        })?;
        let mut state = Self::load(path);
        let out = change(&mut state)?;
        let text = serde_json::to_string_pretty(&state)
            .map_err(|e| crate::error::CbError::config(format!("state {}: {e}", path.display())))?;
        crate::fsutil::write_atomic_private(path, text.as_bytes()).map_err(|e| {
            crate::error::CbError::config(format!("cannot save state {}: {e}", path.display()))
        })?;
        Ok(out)
    }

    /// Take into this copy the notes that a concurrent writer recorded or forgot since this copy
    /// read the file (`NoteState::merge_disk`). A long `watch` calls it at each cycle, so a note
    /// that a ticket command posted meanwhile is compared too. A missing or unreadable file
    /// changes nothing.
    pub fn refresh_notes(&mut self, path: &Path) {
        if let Some(disk) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Self>(&t).ok())
        {
            self.notes
                .merge_disk(&disk.notes, crate::clock::now_epoch());
        }
    }

    /// Write the state atomically (temp file, sync, rename), under the lock of the file and merged
    /// with what a concurrent writer saved since this copy was loaded. A lock file that cannot be
    /// opened is a warning: the save goes on without it. Afterwards the notes of this copy are
    /// the notes of the file, and the file counts as read: a later save of the same copy (a long
    /// `watch`) merges against what it wrote, so a mark that it moved does not undo a clear of a
    /// concurrent writer.
    pub fn save(&mut self, path: &Path) -> crate::error::CbResult<()> {
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let _lock = crate::fsutil::lock_exclusive(Path::new(&lock_name))
            .inspect_err(|e| {
                eprintln!(
                    "warning: state lock {}: {e}",
                    Path::new(&lock_name).display()
                )
            })
            .ok();
        let merged = self.merged_with_disk(path);
        let text = serde_json::to_string_pretty(&merged)
            .map_err(|e| crate::error::CbError::config(format!("state {}: {e}", path.display())))?;
        crate::fsutil::write_atomic_private(path, text.as_bytes()).map_err(|e| {
            crate::error::CbError::config(format!("cannot save state {}: {e}", path.display()))
        })?;
        self.notes = merged.notes;
        self.notes.loaded();
        // the memory of the chain is the one of the file now: a second save of this copy must
        // not write a stale memory back
        self.poll.registry_chain_seen = merged.poll.registry_chain_seen;
        self.poll.registry_chain_loaded = merged.poll.registry_chain_loaded;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventClass;
    use serde_json::Value;

    fn feed(day: &str, verdicts: u32, messages: u32) -> UnattendedFeed {
        UnattendedFeed {
            day: day.into(),
            etag: Some(format!("e-{verdicts}")),
            verdicts,
            highest: verdicts,
            messages,
            asks: 0,
        }
    }

    fn floor(count: u32, after: u64) -> TicketFloor {
        TicketFloor {
            count,
            after,
            at: 1,
        }
    }

    #[test]
    fn the_results_that_a_tick_saw_stay_through_a_stale_save_and_are_left_out_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let now = crate::clock::now_epoch();
        let mut stale = StateCache::load(&p);
        stale.save(&p).unwrap();
        assert!(
            !std::fs::read_to_string(&p)
                .unwrap()
                .contains("review_results"),
            "an empty map is not written"
        );
        StateCache::update_locked(&p, |c| {
            c.tick.review_results.insert(
                "a/b#5".into(),
                SeenResults {
                    ids: vec![3, 4],
                    at: now,
                    pass: Some(SeenPass {
                        id: 3,
                        item_updated: "u".into(),
                        first: 50,
                        confirmed: Some(70),
                    }),
                    left: vec![2],
                    gone: vec![(4, 90)],
                },
            );
            c.tick.review_results.insert(
                "a/b#6".into(),
                SeenResults {
                    ids: vec![9],
                    at: now - NOTE_KEEP_SECS - 10,
                    ..SeenResults::default()
                },
            );
            Ok(())
        })
        .unwrap();
        // a copy that knows one id of #5, and none of the other ticket
        stale.tick.review_results.insert(
            "a/b#5".into(),
            SeenResults {
                ids: vec![4, 7],
                at: now - 5,
                // the copy saw the pass first, did not see it confirmed, and noted the gone
                // result later
                pass: Some(SeenPass {
                    id: 3,
                    item_updated: "u".into(),
                    first: 40,
                    confirmed: None,
                }),
                left: vec![1],
                gone: vec![(4, 95), (5, 99)],
            },
        );
        stale.save(&p).unwrap();
        let got = StateCache::load(&p).tick.review_results;
        assert_eq!(
            got["a/b#5"],
            SeenResults {
                ids: vec![3, 4, 7],
                at: now,
                pass: Some(SeenPass {
                    id: 3,
                    item_updated: "u".into(),
                    first: 40,
                    confirmed: Some(70),
                }),
                left: vec![1, 2],
                gone: vec![(4, 90), (5, 99)],
            }
        );
        // an entry that is too old is not taken from the file again
        assert!(!got.contains_key("a/b#6"));
        // unless it holds a pass that left Review or a gone result: that one never expires
        for held in [
            SeenResults {
                left: vec![9],
                at: now - 10 * NOTE_KEEP_SECS,
                ..SeenResults::default()
            },
            SeenResults {
                gone: vec![(9, 5)],
                at: now - 10 * NOTE_KEEP_SECS,
                ..SeenResults::default()
            },
        ] {
            assert!(held.holds() && held.kept(now));
            StateCache::update_locked(&p, |c| {
                c.tick.review_results.insert("a/b#7".into(), held.clone());
                Ok(())
            })
            .unwrap();
            StateCache::load(&dir.path().join("none.json"))
                .save(&p)
                .unwrap();
            assert_eq!(StateCache::load(&p).tick.review_results["a/b#7"], held);
        }
        assert!(!SeenResults::default().holds());
        // the newest ids stay when a ticket has many
        let many: Vec<u64> = (1..=30).collect();
        let kept = SeenResults::default().with(&many, 1);
        assert_eq!(kept.ids.len(), MAX_SEEN_RESULTS);
        assert_eq!(kept.ids.first(), Some(&11));
        // a newer pass wins over an older one, from either side
        let pass = |id: u64| SeenResults {
            pass: Some(SeenPass {
                id,
                ..SeenPass::default()
            }),
            ..SeenResults::default()
        };
        assert_eq!(pass(5).merged(&pass(8)).pass.unwrap().id, 8);
        assert_eq!(pass(8).merged(&pass(5)).pass.unwrap().id, 8);
        assert_eq!(pass(8).merged(&SeenResults::default()).pass.unwrap().id, 8);
    }

    #[test]
    fn the_feed_memo_has_one_key_per_repo_in_any_case_of_the_name() {
        // a file of a config that said `Acme/Widgets`: the ETag and the counts stay
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let mut old = StateCache::default();
        old.tick
            .unattended_feed
            .insert("Acme/Widgets".into(), feed("2026-11-28", 4, 6));
        std::fs::write(&p, serde_json::to_string(&old).unwrap()).unwrap();
        let now = StateCache::load(&p);
        assert_eq!(
            now.tick.unattended_feed.keys().collect::<Vec<_>>(),
            ["acme/widgets"]
        );
        assert_eq!(
            now.tick.unattended_feed["acme/widgets"],
            feed("2026-11-28", 4, 6)
        );
        // two spellings of one repo: the higher counts of one day, one ETag
        let mut t = TickState::default();
        t.unattended_feed
            .insert("Acme/Widgets".into(), feed("2026-11-28", 4, 2));
        t.unattended_feed
            .insert("acme/widgets".into(), feed("2026-11-28", 1, 9));
        t.unattended_feed
            .insert("ACME/Gadgets".into(), feed("2026-11-27", 7, 7));
        t.unattended_feed
            .insert("acme/gadgets".into(), feed("2026-11-28", 1, 1));
        t.normalize_feed_keys();
        assert_eq!(t.unattended_feed.len(), 2, "{:?}", t.unattended_feed);
        let w = &t.unattended_feed["acme/widgets"];
        assert_eq!((w.verdicts, w.highest, w.messages), (4, 4, 9));
        assert!(w.etag.is_some());
        assert_eq!(
            t.unattended_feed["acme/gadgets"],
            feed("2026-11-28", 1, 1),
            "the later day"
        );
        // the merge with a file of another spelling keeps one key too
        let mut disk = TickState::default();
        disk.unattended_feed
            .insert("ACME/WIDGETS".into(), feed("2026-11-28", 5, 0));
        t.merge_unattended(&disk);
        assert_eq!(t.unattended_feed.len(), 2);
        assert_eq!(t.unattended_feed["acme/widgets"].verdicts, 5);
    }

    #[test]
    fn a_save_of_a_stale_copy_does_not_lower_the_counts_of_the_unattended_coordinator() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        // a watch loads the state; then a judgment notes its counts under the lock
        let mut stale = StateCache::load(&p);
        let day = |n: u32| Some(("2026-11-28".to_string(), n));
        StateCache::update_locked(&p, |c| {
            c.tick.unattended_floor = day(3);
            c.tick.unattended_messages_floor = day(7);
            c.tick.unattended_asks_floor = day(2);
            c.tick
                .unattended_tickets
                .insert("a/b#5".into(), floor(2, 40));
            c.tick
                .unattended_feed
                .insert("a/b".into(), feed("2026-11-28", 3, 7));
            Ok(())
        })
        .unwrap();
        // the watch saves its copy, which has none of them
        stale.save(&p).unwrap();
        let now = StateCache::load(&p);
        assert_eq!(now.tick.unattended_floor, day(3));
        assert_eq!(now.tick.unattended_messages_floor, day(7));
        assert_eq!(now.tick.unattended_asks_floor, day(2));
        assert_eq!(now.tick.unattended_tickets["a/b#5"], floor(2, 40));
        assert_eq!(now.tick.unattended_feed["a/b"], feed("2026-11-28", 3, 7));
        // the rules, value by value
        let mut mine = TickState {
            unattended_floor: day(5),
            unattended_messages_floor: Some(("2026-11-27".into(), 30)),
            unattended_asks_floor: Some(("2026-11-29".into(), 1)),
            ..TickState::default()
        };
        // a ticket floor that is newer on disk (a count after a release), one that is older on
        // disk, and one of the same comment id
        mine.unattended_tickets.insert("a/b#5".into(), floor(2, 40));
        mine.unattended_tickets.insert("a/b#6".into(), floor(1, 90));
        mine.unattended_tickets.insert("a/b#7".into(), floor(1, 10));
        mine.unattended_feed
            .insert("a/b".into(), feed("2026-11-28", 1, 9));
        mine.unattended_feed
            .insert("a/c".into(), feed("2026-11-27", 9, 9));
        mine.unattended_feed
            .insert("a/d".into(), feed("2026-11-29", 0, 0));
        let mut disk = TickState {
            unattended_floor: day(4),
            unattended_messages_floor: day(2),
            unattended_asks_floor: day(4),
            ..TickState::default()
        };
        disk.unattended_tickets.insert("a/b#5".into(), floor(1, 60));
        disk.unattended_tickets.insert("a/b#6".into(), floor(2, 50));
        disk.unattended_tickets.insert("a/b#7".into(), floor(2, 10));
        disk.unattended_tickets.insert("a/b#8".into(), floor(1, 5));
        disk.unattended_feed
            .insert("a/b".into(), feed("2026-11-28", 3, 7));
        disk.unattended_feed
            .insert("a/c".into(), feed("2026-11-28", 1, 1));
        disk.unattended_feed
            .insert("a/d".into(), feed("2026-11-28", 8, 8));
        mine.merge_unattended(&disk);
        assert_eq!(mine.unattended_floor, day(5), "the higher count of one day");
        assert_eq!(mine.unattended_messages_floor, day(2), "the later day");
        assert_eq!(
            mine.unattended_asks_floor,
            Some(("2026-11-29".into(), 1)),
            "the later day"
        );
        assert_eq!(mine.unattended_tickets["a/b#5"], floor(1, 60));
        assert_eq!(mine.unattended_tickets["a/b#6"], floor(1, 90));
        assert_eq!(mine.unattended_tickets["a/b#7"], floor(2, 10));
        assert_eq!(mine.unattended_tickets["a/b#8"], floor(1, 5));
        let both = &mine.unattended_feed["a/b"];
        assert_eq!((both.verdicts, both.highest, both.messages), (3, 3, 9));
        assert_eq!(mine.unattended_feed["a/c"], feed("2026-11-28", 1, 1));
        assert_eq!(mine.unattended_feed["a/d"], feed("2026-11-29", 0, 0));
        // an empty disk state changes nothing, and adds no key to the file
        let before = mine.clone();
        mine.merge_unattended(&TickState::default());
        assert_eq!(mine, before);
        let mut empty = TickState::default();
        empty.merge_unattended(&TickState::default());
        assert_eq!(empty, TickState::default());
    }

    #[test]
    fn an_update_under_the_lock_writes_nothing_when_the_change_fails() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        StateCache::update_locked(&p, |c| {
            c.tick.unattended_floor = Some(("2026-11-28".into(), 1));
            Ok(())
        })
        .unwrap();
        let r: crate::error::CbResult<()> = StateCache::update_locked(&p, |c| {
            c.tick.unattended_floor = Some(("2026-11-28".into(), 9));
            Err(crate::error::CbError::config("no"))
        });
        assert!(r.is_err());
        assert_eq!(
            StateCache::load(&p).tick.unattended_floor,
            Some(("2026-11-28".into(), 1))
        );
    }

    /// The flat format as the current build writes it (19 fields).
    const FIXTURE: &str = include_str!("../tests/fixtures/state/current-format.json");

    fn fixture_file() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("state").join("demo.claude@t1.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, FIXTURE).unwrap();
        (dir, p)
    }

    #[test]
    fn a_state_file_of_the_flat_format_loads_with_every_field_equal() {
        let (_d, p) = fixture_file();
        let c = StateCache::load(&p);
        assert_eq!(c.poll.etags.len(), 2);
        assert_eq!(c.poll.etags["registry"], "W/\"abc123\"");
        assert_eq!(c.poll.polls, 42);
        assert_eq!(c.poll.last_ok.as_deref(), Some("2026-10-23T08:15:00Z"));
        assert_eq!(
            c.poll.last_cursor.as_deref(),
            Some("example-org/app#7:1001")
        );
        let reg = c.poll.registry.as_ref().unwrap();
        assert_eq!(reg.etag, "W/\"abc123\"");
        assert_eq!(reg.comments[0].id, 1001);
        assert_eq!(
            c.poll.local_cursor.as_deref(),
            Some("example-org/app#7:1002")
        );
        assert_eq!(c.index.tickets["example-org/app#7"], "PVTI_item7");
        assert!(c.index.tickets_scanned);
        assert_eq!(
            c.index.ticket_snaps["PVTI_item7"].agent.as_deref(),
            Some("claude@t1")
        );
        assert_eq!(c.index.ticket_snaps["PVTI_item8"], TicketSnap::default());
        assert_eq!(c.selftest.selftest_used["nonce-aaaa"], (7, 1790850000));
        assert_eq!(c.liveness.liveness["claude@t1"], "stale");
        assert_eq!(c.liveness.deferred.len(), 1);
        assert_eq!(c.liveness.deferred[0].class, EventClass::Liveness);
        assert_eq!(c.liveness.deferred[0].body, "claude@t1 is stale");
        assert_eq!(c.late.late_seen["PVTI_item7|no-branch"], "-");
        assert_eq!(c.late.late_checked, Some(1790850100));
        assert_eq!(c.late.late_tick_checked, Some(1790850200));
        assert_eq!(c.late.late_green["0123abc"], 1790849000);
        assert_eq!(c.tick.tick_requested["example-org/app#7"], 1003);
        assert_eq!(
            c.tick.merged_told["PVTI_item7"],
            "https://github.com/example-org/app/pull/9"
        );
        assert_eq!(
            c.owner.owner_route_judged["PVTI_item8"],
            "2026-10-22T09:00:00Z"
        );
        // control: nothing was lost, so the JSON of the loaded struct is the fixture
        let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
        assert_eq!(serde_json::to_value(&c).unwrap(), fixture);
        // and the control can fail: an empty cache is not the fixture
        assert_ne!(
            serde_json::to_value(StateCache::default()).unwrap(),
            fixture
        );
    }

    #[test]
    fn the_signature_memory_keeps_the_first_use_for_forty_minutes() {
        use crate::protocol::replay::{COPY_LOOKBACK_SECS, Seen};
        assert_eq!(SIGNATURE_KEEP_SECS, 2 * COPY_LOOKBACK_SECS);
        let mut m = SignatureMemory::default();
        let now = 1_792_072_800;
        // a read saw two messages; the second one was created 41 minutes ago
        let seen = Seen::with_firsts([("a@h", "SIG1", 10), ("a@h", "SIG2", 11)]);
        let created = |id: u64| Some(if id == 10 { now - 60 } else { now - 2460 });
        m.record(seen.firsts(), created, now);
        assert_eq!(
            m.seen_signatures,
            [SeenSignature {
                from: "a@h".into(),
                sig: "SIG1".into(),
                comment_id: 10,
                created: now - 60,
            }]
        );
        // a later read without the comment (deleted) keeps what the memory has
        let later = Seen::with_firsts(m.firsts());
        m.record(later.firsts(), |_| None, now + 60);
        assert_eq!(m.seen_signatures.len(), 1);
        // a read that saw an earlier comment with the same signature keeps the lower id
        let earlier = Seen::with_firsts([("a@h", "SIG1", 9)]);
        m.record(earlier.firsts(), |_| Some(now - 90), now + 60);
        assert_eq!(m.seen_signatures[0].comment_id, 9);
        // a cache that another command saved meanwhile: the union, the lower id wins
        let mut other = SignatureMemory::default();
        other.record(
            [("a@h", "SIG3", 20), ("a@h", "SIG1", 30)],
            |_| Some(now),
            now,
        );
        let mut merged = m.clone();
        merged.merge_disk(&other, now + 60);
        let ids: Vec<u64> = merged
            .seen_signatures
            .iter()
            .map(|s| s.comment_id)
            .collect();
        assert_eq!(ids, [9, 20]);
        // still there with a host clock 5 minutes ahead after 20 minutes
        m.record([], |_| None, now - 90 + COPY_LOOKBACK_SECS + 300);
        assert_eq!(m.seen_signatures.len(), 1);
        // 40 minutes after the creation of the comment the entry is gone
        m.record([], |_| None, now - 90 + SIGNATURE_KEEP_SECS + 1);
        assert!(m.seen_signatures.is_empty());
    }

    #[test]
    fn a_state_file_with_or_without_the_memory_reads_in_both_directions() {
        let (d, p) = fixture_file();
        // a file of an older binary has no memory: an empty one
        let mut c = StateCache::load(&p);
        assert!(c.signatures.seen_signatures.is_empty());
        // a file with the memory: an older binary reads it as a file with one unknown key
        c.signatures.seen_signatures.push(SeenSignature {
            from: "a@h".into(),
            sig: "SIG1".into(),
            comment_id: 10,
            created: 1_792_072_800,
        });
        let out = d.path().join("with-memory.json");
        c.save(&out).unwrap();
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert!(v.get("seen_signatures").is_some(), "{v}");
        assert_eq!(StateCache::load(&out), c);
        // what an older binary sees: the same file under a key that it does not know
        let memory = v
            .as_object_mut()
            .unwrap()
            .remove("seen_signatures")
            .unwrap();
        v["a_key_of_a_later_binary"] = memory;
        let old: StateCache = serde_json::from_value(v).unwrap();
        assert!(old.signatures.seen_signatures.is_empty());
        assert_eq!(old.poll, c.poll);
    }

    #[test]
    fn save_and_load_round_trip_keeps_the_same_keys_and_values() {
        let (d, p) = fixture_file();
        let mut c = StateCache::load(&p);
        let out = d.path().join("out").join("again.json");
        c.save(&out).unwrap();
        let saved = std::fs::read_to_string(&out).unwrap();
        // same JSON modulo key order: the flat field names did not change
        let a: Value = serde_json::from_str(FIXTURE).unwrap();
        let b: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(a, b);
        assert_eq!(StateCache::load(&out), c);
        // a second round is byte-identical to the first
        let out2 = d.path().join("again2.json");
        StateCache::load(&out).save(&out2).unwrap();
        assert_eq!(std::fs::read_to_string(&out2).unwrap(), saved);
        // the keys are flat at the top: no group name appears in the file
        for group in ["poll", "index", "selftest", "late", "tick", "owner"] {
            assert!(b.get(group).is_none(), "{group} must not be a key");
        }
        assert_eq!(b.as_object().unwrap().len(), 19);
    }

    /// Moving a type between modules must not change the file: what the code writes for the
    /// fixture is the committed golden file, byte for byte (key order included). The golden
    /// file was written by the code before the move.
    #[test]
    fn a_saved_state_file_is_byte_identical_to_the_fixture() {
        let (d, p) = fixture_file();
        let out = d.path().join("saved.json");
        StateCache::load(&p).save(&out).unwrap();
        assert_eq!(
            std::fs::read_to_string(&out).unwrap().trim_end(),
            // a Windows checkout may turn the line ends of the golden file into CRLF
            include_str!("../tests/fixtures/state/saved-format.json")
                .replace("\r\n", "\n")
                .trim_end()
        );
    }

    #[test]
    fn the_replay_guard_and_the_deferred_events_are_state_and_survive_a_round_trip() {
        let (d, p) = fixture_file();
        let mut c = StateCache::load(&p);
        c.selftest
            .selftest_used
            .insert("nonce-bbbb".into(), (9, 1790850500));
        let mut e = c.liveness.deferred[0].clone();
        e.body = "second event".into();
        c.liveness.deferred.push(e);
        let out = d.path().join("s.json");
        c.save(&out).unwrap();
        let back = StateCache::load(&out);
        assert_eq!(back.selftest.selftest_used.len(), 2);
        assert_eq!(back.selftest.selftest_used["nonce-bbbb"], (9, 1790850500));
        assert_eq!(back.liveness.deferred.len(), 2);
        assert_eq!(back.liveness.deferred[1].body, "second event");
    }

    #[test]
    fn an_old_file_with_few_fields_and_an_unknown_key_still_loads() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old.json");
        std::fs::write(
            &p,
            r#"{"etags":{"registry":"x"},"polls":3,"removed_key":1}"#,
        )
        .unwrap();
        let c = StateCache::load(&p);
        assert_eq!(c.poll.polls, 3);
        assert_eq!(c.poll.etags["registry"], "x");
        assert_eq!(c.index, TicketIndex::default());
        assert_eq!(c.liveness, LivenessState::default());
    }

    const NO_PAUSE: std::time::Duration = std::time::Duration::ZERO;

    fn load_quiet(p: &Path) -> (StateCache, String) {
        let mut w = Vec::new();
        let c = StateCache::load_with(p, &mut w, &|p| std::fs::read_to_string(p), NO_PAUSE);
        (c, String::from_utf8(w).unwrap())
    }

    fn files(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_missing_file_is_empty_state_without_a_warning() {
        let d = tempfile::tempdir().unwrap();
        let (c, w) = load_quiet(&d.path().join("none.json"));
        assert_eq!(c, StateCache::default());
        assert!(w.is_empty());
        assert!(files(d.path()).is_empty());
    }

    #[test]
    fn a_corrupt_or_truncated_file_is_copied_aside_with_one_warning_and_stays_in_place() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        let mut good = StateCache::default();
        good.poll.polls = 7;
        good.save(&p).unwrap();
        let full = std::fs::read_to_string(&p).unwrap();
        for bad in ["{ not json".to_string(), full[..full.len() / 2].to_string()] {
            std::fs::write(&p, &bad).unwrap();
            let (c, w) = load_quiet(&p);
            assert_eq!(c, StateCache::default());
            assert_eq!(w.lines().count(), 1, "{w}");
            assert!(w.contains("not valid JSON"), "{w}");
            assert!(w.contains(&p.display().to_string()), "{w}");
            assert!(w.contains("s.json.corrupt-"), "{w}");
            assert_eq!(std::fs::read_to_string(&p).unwrap(), bad, "live file stays");
            let aside: Vec<_> = files(d.path())
                .into_iter()
                .filter(|f| f.contains(".corrupt-"))
                .collect();
            assert_eq!(aside.len(), 1);
            let ap = d.path().join(&aside[0]);
            assert_eq!(std::fs::read_to_string(&ap).unwrap(), bad);
            std::fs::remove_file(&ap).unwrap();
        }
    }

    #[test]
    fn a_file_that_is_invalid_at_first_and_valid_at_the_second_read_is_loaded() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        let mut good = StateCache::default();
        good.poll.polls = 9;
        let text = serde_json::to_string(&good).unwrap();
        let calls = std::cell::Cell::new(0);
        let mut w = Vec::new();
        let c = StateCache::load_with(
            &p,
            &mut w,
            &|_| {
                calls.set(calls.get() + 1);
                Ok(if calls.get() == 1 {
                    text[..text.len() / 2].to_string()
                } else {
                    text.clone()
                })
            },
            NO_PAUSE,
        );
        assert_eq!(c.poll.polls, 9);
        assert_eq!(calls.get(), 2);
        assert!(w.is_empty());
        assert!(files(d.path()).is_empty());
    }

    #[test]
    fn an_io_error_is_retried_then_warned_as_unreadable_and_nothing_is_copied() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        std::fs::write(&p, "{}").unwrap();
        let calls = std::cell::Cell::new(0);
        let mut w = Vec::new();
        let c = StateCache::load_with(
            &p,
            &mut w,
            &|_| {
                calls.set(calls.get() + 1);
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
            NO_PAUSE,
        );
        let w = String::from_utf8(w).unwrap();
        assert_eq!(c, StateCache::default());
        assert_eq!(calls.get(), 2);
        assert!(w.contains("cannot be read"), "{w}");
        assert!(w.contains("PermissionDenied"), "{w}");
        assert!(!w.contains("not valid JSON"), "{w}");
        assert_eq!(files(d.path()), ["s.json"]);
    }

    #[test]
    fn a_directory_at_the_state_path_is_an_unreadable_file_not_a_corrupt_one() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        std::fs::create_dir(&p).unwrap();
        let (c, w) = load_quiet(&p);
        assert_eq!(c, StateCache::default());
        assert!(w.contains("cannot be read"), "{w}");
        assert_eq!(files(d.path()), ["s.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_state_file_is_private_and_keeps_a_mode_that_the_owner_set() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        StateCache::default().save(&p).unwrap();
        assert_eq!(mode(&p), 0o600);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        StateCache::default().save(&p).unwrap();
        assert_eq!(mode(&p), 0o640);
    }

    #[test]
    fn a_save_that_fails_is_an_error_naming_the_path() {
        let d = tempfile::tempdir().unwrap();
        let blocker = d.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        // the parent "dir" is a file: create_dir_all fails
        let p = blocker.join("s.json");
        let e = StateCache::default().save(&p).unwrap_err();
        assert!(e.to_string().contains("s.json"), "{e}");
    }

    /// A state file with the key names `stale_seen`, `stale_checked`, `stale_tick_checked` and
    /// `stale_green`.
    const OLD_NAMES: &str = include_str!("../tests/fixtures/state/before-late-names.json");

    #[test]
    fn a_state_file_with_the_old_stale_names_loads_into_the_late_fields() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old.json");
        std::fs::write(&p, OLD_NAMES).unwrap();
        // control: the file has the `stale_*` names and none of the `late_*` names
        let raw: Value = serde_json::from_str(OLD_NAMES).unwrap();
        for old in [
            "stale_seen",
            "stale_checked",
            "stale_tick_checked",
            "stale_green",
        ] {
            assert!(raw.get(old).is_some(), "{old}");
        }
        assert!(raw.get("late_seen").is_none() && raw.get("late_checked").is_none());
        let mut c = StateCache::load(&p);
        assert_eq!(c.late.late_seen["PVTI_item7|no-branch"], "-");
        assert_eq!(c.late.late_checked, Some(1790850100));
        assert_eq!(c.late.late_tick_checked, Some(1790850200));
        assert_eq!(c.late.late_green["0123abc"], 1790849000);
        // everything else is the same as in the current format
        let (_d2, q) = fixture_file();
        let cur = StateCache::load(&q);
        assert_eq!(c.poll, cur.poll);
        assert_eq!(c.index, cur.index);
        assert_eq!(c.liveness, cur.liveness);
        assert_eq!(c.tick, cur.tick);
        // saved, it has the new names only
        let out = d.path().join("new.json");
        c.save(&out).unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert!(saved.get("late_seen").is_some() && saved.get("late_checked").is_some());
        for old in [
            "stale_seen",
            "stale_checked",
            "stale_tick_checked",
            "stale_green",
        ] {
            assert!(saved.get(old).is_none(), "{old} was written");
        }
        assert_eq!(StateCache::load(&out), c);
        // `stale_tick_checked` is `late_tick_checked`
        std::fs::write(
            &p,
            r#"{"stale_tick_checked":77,"stale_seen":{"a|take":"-"}}"#,
        )
        .unwrap();
        let t = StateCache::load(&p);
        assert_eq!(t.late.late_tick_checked, Some(77));
        assert_eq!(t.late.late_checked, None);
        assert_eq!(t.late.late_seen["a|take"], "-");
    }

    #[test]
    fn drop_foreign_forgets_tickets_of_a_former_repo_and_asks_for_a_new_scan() {
        let mut i = TicketIndex::default();
        i.tickets
            .insert("old-owner/old-repo#7".into(), "PVTI_7".into());
        i.tickets
            .insert("example-org/app#7".into(), "PVTI_7".into());
        i.tickets_scanned = true;
        // nothing foreign: untouched, the scan flag stays
        i.drop_foreign(&["old-owner/old-repo".into(), "example-org/app".into()]);
        assert_eq!(i.tickets.len(), 2);
        assert!(i.tickets_scanned);
        // the repo moved
        i.drop_foreign(&["EXAMPLE-ORG/app".into()]);
        assert_eq!(
            i.tickets.keys().collect::<Vec<_>>(),
            vec!["example-org/app#7"]
        );
        assert!(!i.tickets_scanned);
    }

    fn event(body: &str) -> crate::events::Event {
        let mut e = StateCache::load(&fixture_file().1).liveness.deferred[0].clone();
        e.body = body.to_string();
        e
    }

    #[test]
    fn two_writers_do_not_lose_each_others_state() {
        let (_d, p) = fixture_file();
        // both copies are loaded before either one saves
        let mut a = StateCache::load(&p);
        let mut b = StateCache::load(&p);
        a.liveness.deferred.push(event("from a"));
        a.selftest.selftest_used.insert("nonce-a".into(), (1, 1));
        b.liveness.deferred.push(event("from b"));
        b.selftest.selftest_used.insert("nonce-b".into(), (2, 2));
        a.save(&p).unwrap();
        b.save(&p).unwrap();
        let back = StateCache::load(&p);
        let bodies: Vec<&str> = back
            .liveness
            .deferred
            .iter()
            .map(|e| e.body.as_str())
            .collect();
        assert_eq!(bodies, ["claude@t1 is stale", "from a", "from b"]);
        assert!(back.selftest.selftest_used.contains_key("nonce-a"));
        assert!(back.selftest.selftest_used.contains_key("nonce-b"));
        // control: a plain overwrite would have lost "from a"
        assert!(!serde_json::to_string(&b).unwrap().contains("from a"));
    }

    #[test]
    fn a_consumed_event_stays_consumed_and_a_new_one_of_the_other_writer_stays() {
        let (_d, p) = fixture_file();
        let mut watch = StateCache::load(&p);
        let mut poll = StateCache::load(&p);
        // the real cycle takes what the peek kept
        let taken = std::mem::take(&mut watch.liveness.deferred);
        assert_eq!(taken.len(), 1);
        // the peek found one more
        poll.liveness.deferred.push(event("found by the peek"));
        poll.save(&p).unwrap();
        watch.save(&p).unwrap();
        let back = StateCache::load(&p);
        let bodies: Vec<&str> = back
            .liveness
            .deferred
            .iter()
            .map(|e| e.body.as_str())
            .collect();
        assert_eq!(bodies, ["found by the peek"]);
    }

    #[test]
    fn many_threads_that_load_change_and_save_keep_every_update() {
        let (_d, p) = fixture_file();
        let n = 8;
        let handles: Vec<_> = (0..n)
            .map(|i| {
                let p = p.clone();
                std::thread::spawn(move || {
                    for j in 0..5 {
                        let mut c = StateCache::load(&p);
                        c.selftest
                            .selftest_used
                            .insert(format!("nonce-{i}-{j}"), (1, 1));
                        c.liveness.deferred.push(event(&format!("e-{i}-{j}")));
                        c.save(&p).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let back = StateCache::load(&p);
        // load-modify-save is not one locked step, so a concurrent writer may save between this
        // load and save; the merge keeps what each save added
        for i in 0..n {
            for j in 0..5 {
                assert!(
                    back.selftest
                        .selftest_used
                        .contains_key(&format!("nonce-{i}-{j}")),
                    "nonce {i}-{j}"
                );
                assert!(
                    back.liveness
                        .deferred
                        .iter()
                        .any(|e| e.body == format!("e-{i}-{j}")),
                    "event {i}-{j}"
                );
            }
        }
    }

    fn posted(id: u64, at: i64) -> PostedNote {
        PostedNote {
            id,
            kind: NoteKind::Close,
            at,
        }
    }

    #[test]
    fn the_note_kinds_keep_their_names_in_the_state_file() {
        let all = [
            NoteKind::Close,
            NoteKind::VerifyPass,
            NoteKind::VerifyFail,
            NoteKind::Assignment,
            NoteKind::Reassign,
            NoteKind::Creation,
        ];
        for k in all {
            let text = serde_json::to_string(&k).unwrap();
            assert_eq!(text, format!("\"{}\"", k.as_str()));
            assert_eq!(serde_json::from_str::<NoteKind>(&text).unwrap(), k);
        }
        // a name of a later build loads as Other with its name, so the file is not lost and a
        // save writes the name back as it was
        let pin = serde_json::from_str::<NoteKind>("\"pin\"").unwrap();
        assert_eq!(pin, NoteKind::Other("pin".into()));
        assert_eq!(serde_json::to_string(&pin).unwrap(), "\"pin\"");
    }

    #[test]
    fn the_note_memory_keeps_its_bound() {
        let now = 2_000_000_000;
        let mut n = NoteState::default();
        for id in 0..(MAX_NOTES_PER_TICKET as u64 + 5) {
            n.record("o/r#1", posted(id, now), now);
        }
        let ids: Vec<u64> = n.of("o/r#1").iter().map(|x| x.id).collect();
        assert_eq!(ids.len(), MAX_NOTES_PER_TICKET);
        assert_eq!(ids[0], 5, "the oldest notes go first");
        // a ticket whose newest note is too old is forgotten, with its recheck
        n.record(
            "o/r#2",
            posted(900, now - NOTE_KEEP_SECS - 1),
            now - NOTE_KEEP_SECS - 1,
        );
        n.mark("o/r#2", now);
        n.bound(now);
        assert!(n.of("o/r#2").is_empty() && !n.notes_recheck.contains_key("o/r#2"));
        // above the ticket cap, the ticket with the oldest newest note goes first
        let mut m = NoteState::default();
        for t in 0..(MAX_NOTE_TICKETS as i64 + 2) {
            m.record(
                &format!("o/r#{}", t + 10),
                posted(t as u64, now - 1000 + t),
                now,
            );
        }
        assert_eq!(m.posted_notes.len(), MAX_NOTE_TICKETS);
        assert!(m.of("o/r#10").is_empty() && m.of("o/r#11").is_empty());
        assert!(!m.of("o/r#12").is_empty());
        // control: forget removes one note, and the empty ticket with it
        m.forget("o/r#12", 2);
        assert!(!m.posted_notes.contains_key("o/r#12"));
    }

    #[test]
    fn a_save_merges_the_recheck_marks_and_a_mark_that_this_copy_cleared_stays_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let now = crate::clock::now_epoch();
        let mut first = StateCache::default();
        for t in 1..=3 {
            first
                .notes
                .record(&format!("o/r#{t}"), posted(t * 10, now), now);
        }
        first.notes.mark("o/r#1", 100);
        first.notes.mark("o/r#3", 100);
        first.save(&p).unwrap();
        // a long `watch` and a ticket command load the file
        let mut watch = StateCache::load(&p);
        let mut cmd = StateCache::load(&p);
        // the command marks ticket 2 (its read failed) and clears ticket 3
        cmd.notes.mark("o/r#2", 200);
        cmd.notes.notes_recheck.remove("o/r#3");
        cmd.save(&p).unwrap();
        // the watch read ticket 1 and cleared its mark on purpose; it did not touch ticket 3
        watch.notes.notes_recheck.remove("o/r#1");
        watch.save(&p).unwrap();
        let back = StateCache::load(&p);
        assert_eq!(
            back.notes.notes_recheck,
            [("o/r#2".to_string(), 200)].into(),
            "the concurrent mark stays, both clears stay"
        );
        // a copy that moves a mark after its read keeps it, although the file cleared it
        let mut stale = StateCache::load(&p);
        let mut other = StateCache::load(&p);
        other.notes.notes_recheck.remove("o/r#2");
        other.save(&p).unwrap();
        stale.notes.mark("o/r#2", 300);
        stale.save(&p).unwrap();
        assert_eq!(
            StateCache::load(&p).notes.notes_recheck,
            [("o/r#2".to_string(), 300)].into()
        );
        // control: a refresh brings a concurrent mark into a copy in memory
        let mut mem = StateCache::load(&p);
        let mut w = StateCache::load(&p);
        w.notes.mark("o/r#1", 400);
        w.save(&p).unwrap();
        mem.refresh_notes(&p);
        assert_eq!(mem.notes.notes_recheck.get("o/r#1"), Some(&400));
    }

    #[test]
    fn a_mark_that_a_long_watch_moved_and_saved_does_not_undo_a_later_clear_of_another_writer() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let now = crate::clock::now_epoch();
        let mut first = StateCache::default();
        first.notes.record("o/r#1", posted(10, now), now);
        first.notes.mark("o/r#1", 100);
        first.save(&p).unwrap();
        // a long `watch` moves the mark (a read that keeps it) and saves
        let mut watch = StateCache::load(&p);
        watch.notes.mark("o/r#1", 200);
        watch.save(&p).unwrap();
        // a ticket command clears the mark afterwards
        let mut cmd = StateCache::load(&p);
        cmd.notes.notes_recheck.remove("o/r#1");
        cmd.save(&p).unwrap();
        // the watch saves again without a change to the mark: the clear stays
        watch.save(&p).unwrap();
        assert!(
            StateCache::load(&p).notes.notes_recheck.is_empty(),
            "the moved mark came back"
        );
        // the same for the too-large memory
        let mut watch = StateCache::load(&p);
        watch.notes.notes_too_large.insert("o/r#1".into(), now);
        watch.save(&p).unwrap();
        let mut cmd = StateCache::load(&p);
        assert_eq!(cmd.notes.notes_too_large.get("o/r#1"), Some(&now));
        cmd.notes.notes_too_large.remove("o/r#1");
        cmd.save(&p).unwrap();
        watch.save(&p).unwrap();
        assert!(StateCache::load(&p).notes.notes_too_large.is_empty());
        // control: a mark that the watch moves after its save stays
        watch.notes.mark("o/r#1", 400);
        watch.save(&p).unwrap();
        assert_eq!(
            StateCache::load(&p).notes.notes_recheck.get("o/r#1"),
            Some(&400)
        );
    }

    #[test]
    fn the_recheck_marks_of_an_earlier_build_load_as_the_oldest_marks() {
        // an earlier build wrote the marks as a list; a parse error would empty the whole file
        let old = r#"{"posted_notes":{"o/r#1":[{"id":10,"kind":"close","at":5}]},"notes_recheck":["o/r#1"]}"#;
        let s: StateCache = serde_json::from_str(old).unwrap();
        assert_eq!(s.notes.notes_recheck, [("o/r#1".to_string(), 0)].into());
        assert_eq!(s.notes.ids(), [10].into());
        // the current form is a map with the time of the mark, and it round-trips
        let mut n = StateCache::default();
        n.notes.record("o/r#2", posted(20, 7), 7);
        n.notes.mark("o/r#2", 1234);
        let text = serde_json::to_string(&n).unwrap();
        assert!(text.contains(r#""notes_recheck":{"o/r#2":1234}"#), "{text}");
        let back: StateCache = serde_json::from_str(&text).unwrap();
        assert_eq!(back.notes.notes_recheck, n.notes.notes_recheck);
    }

    #[test]
    fn a_save_keeps_the_higher_shown_mark_of_each_ticket_and_an_empty_map_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let mut first = StateCache::default();
        first.save(&p).unwrap();
        assert!(
            !std::fs::read_to_string(&p)
                .unwrap()
                .contains("unread_shown"),
            "an empty map is left out of the file"
        );
        // a long command loaded the file; two refusals note their marks meanwhile
        let mut stale = StateCache::load(&p);
        let mut cmd = StateCache::load(&p);
        let mark = |id, updated, run| UnreadShown { id, updated, run };
        cmd.poll
            .unread_shown
            .insert("o/r#1".into(), mark(40, 400, 0));
        cmd.poll.unread_shown.insert("o/r#2".into(), mark(7, 70, 0));
        cmd.save(&p).unwrap();
        // the older copy has a lower mark for one ticket and a higher one for another
        stale
            .poll
            .unread_shown
            .insert("o/r#1".into(), mark(30, 500, 0));
        stale
            .poll
            .unread_shown
            .insert("o/r#3".into(), mark(9, 90, 0));
        stale.save(&p).unwrap();
        let back = StateCache::load(&p);
        assert_eq!(
            back.poll.unread_shown,
            BTreeMap::from([
                ("o/r#1".to_string(), mark(40, 500, 0)),
                ("o/r#2".to_string(), mark(7, 70, 0)),
                ("o/r#3".to_string(), mark(9, 90, 0))
            ])
        );
        assert!(!std::fs::read_to_string(&p).unwrap().contains("unread_run"));

        // a model run starts: the marks are gone, and an old copy does not bring them back
        let old = StateCache::load(&p);
        StateCache::update_locked(&p, |c| {
            c.poll.start_unread_run(1000);
            Ok(())
        })
        .unwrap();
        let mut old = old;
        old.save(&p).unwrap();
        let back = StateCache::load(&p);
        assert_eq!(back.poll.unread_run, 1000);
        assert!(
            back.poll.unread_shown.is_empty(),
            "{:?}",
            back.poll.unread_shown
        );
        // a mark of the new run stays, and a second start at the same second is a new run
        let mut next = StateCache::load(&p);
        next.poll
            .unread_shown
            .insert("o/r#1".into(), mark(41, 410, 1000));
        next.save(&p).unwrap();
        assert_eq!(StateCache::load(&p).poll.unread_shown.len(), 1);
        let mut again = StateCache::load(&p);
        again.poll.start_unread_run(1000);
        assert_eq!(again.poll.unread_run, 1001);
    }

    #[test]
    fn a_mark_covers_a_comment_version_of_its_run_only() {
        let m = UnreadShown {
            id: 9,
            updated: 90,
            run: 5,
        };
        assert!(m.covers(5, 9, 90) && m.covers(5, 3, 10));
        assert!(!m.covers(5, 10, 80), "a newer comment");
        assert!(
            !m.covers(5, 3, 91),
            "a comment that was edited after the mark"
        );
        assert!(!m.covers(6, 3, 10), "another model run");
        assert_eq!(
            m.with(5, 12, 80),
            UnreadShown {
                id: 12,
                updated: 90,
                run: 5
            }
        );
        assert_eq!(
            m.with(6, 2, 20),
            UnreadShown {
                id: 2,
                updated: 20,
                run: 6
            }
        );
    }

    #[test]
    fn a_save_keeps_the_notes_of_a_concurrent_writer_and_what_this_copy_forgot_stays_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let now = crate::clock::now_epoch();
        let mut first = StateCache::default();
        first.notes.record("o/r#1", posted(10, now), now);
        first.notes.record("o/r#1", posted(11, now), now);
        first.save(&p).unwrap();
        // a long `watch` loaded the file
        let mut watch = StateCache::load(&p);
        // a ticket command records a new note meanwhile
        let mut cmd = StateCache::load(&p);
        cmd.notes.record("o/r#2", posted(20, now), now);
        cmd.save(&p).unwrap();
        // the watch reported note 10 and forgets it, then saves its older copy
        watch.notes.forget("o/r#1", 10);
        watch.save(&p).unwrap();
        let back = StateCache::load(&p);
        assert_eq!(back.notes.ids(), [11, 20].into());
        // a refresh brings the concurrent note into the copy in memory
        let mut stale = StateCache::default();
        stale.refresh_notes(&p);
        assert_eq!(stale.notes.ids(), [11, 20].into());
        // a copy that forgot 11 after its refresh does not get it back from the file
        stale.notes.forget("o/r#1", 11);
        stale.refresh_notes(&p);
        assert_eq!(stale.notes.ids(), [20].into());
        stale.save(&p).unwrap();
        assert_eq!(StateCache::load(&p).notes.ids(), [20].into());
    }

    /// `(issue, lower bound, freeze)` of each link of a chain memory.
    fn seen(links: &[(u64, Option<u64>, Option<u64>)]) -> Vec<SeenLink> {
        links
            .iter()
            .map(|(issue, from, frozen_at)| SeenLink {
                issue: *issue,
                from: *from,
                frozen_at: *frozen_at,
                read_to: None,
            })
            .collect()
    }

    /// The memory of the registry chain is state: a save must not let a stale copy change it.
    #[test]
    fn a_save_keeps_the_chain_memory_of_the_file_against_a_stale_copy() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let on_disk = || StateCache::load(&p).poll.registry_chain_seen;
        let one = seen(&[(2, Some(0), None)]);
        let two = seen(&[(2, Some(0), Some(10)), (7, Some(9), None)]);
        let three = seen(&[
            (2, Some(0), Some(10)),
            (7, Some(9), Some(40)),
            (8, Some(39), None),
        ]);
        // the first read stores the memory
        let mut first = StateCache::default();
        first.poll.registry_chain_seen = one.clone();
        first.save(&p).unwrap();
        assert_eq!(on_disk(), one);
        // a copy from before a move does not bring the shorter chain back
        let mut stale = StateCache::load(&p);
        let mut moved = StateCache::load(&p);
        moved.poll.registry_chain_seen = two.clone();
        moved.save(&p).unwrap();
        stale.save(&p).unwrap();
        assert_eq!(on_disk(), two);
        // two processes read at once: the longer chain stays, whoever saves last
        let mut a = StateCache::load(&p);
        let mut b = StateCache::load(&p);
        let mut read = two.clone();
        read[1].read_to = Some(30);
        a.poll.registry_chain_seen = read;
        a.save(&p).unwrap();
        b.poll.registry_chain_seen = three.clone();
        b.save(&p).unwrap();
        assert_eq!(on_disk(), three);
        a.save(&p).unwrap();
        assert_eq!(on_disk(), three);
        // a stale copy never overwrites a different chain of the file
        let mut stale = StateCache::load(&p);
        let other = seen(&[(2, Some(0), Some(10)), (9, Some(50), None)]);
        std::fs::write(
            &p,
            serde_json::json!({ "registry_chain_seen": other }).to_string(),
        )
        .unwrap();
        stale.save(&p).unwrap();
        assert_eq!(on_disk(), other);
        // the operator removed the key (the way out of `registry-chain-cut`): a stale copy does
        // not bring it back, and the next read stores a chain again
        let mut stale = StateCache::load(&p);
        std::fs::write(&p, "{}").unwrap();
        stale.save(&p).unwrap();
        assert!(on_disk().is_empty());
        let mut fresh = StateCache::load(&p);
        fresh.poll.registry_chain_seen = one.clone();
        fresh.save(&p).unwrap();
        assert_eq!(on_disk(), one);
        // the same copy saves twice
        fresh.poll.registry_chain_seen = two.clone();
        fresh.save(&p).unwrap();
        assert_eq!(on_disk(), two);
    }

    /// A copy that saves twice without a registry read between (a tick does) must not write
    /// its stale memory with the second save.
    #[test]
    fn a_second_save_of_a_stale_copy_does_not_bring_its_memory_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let on_disk = || StateCache::load(&p).poll.registry_chain_seen;
        let one = seen(&[(2, Some(0), None)]);
        let two = seen(&[(2, Some(0), Some(10)), (7, Some(9), None)]);
        let mut first = StateCache::default();
        first.poll.registry_chain_seen = one.clone();
        first.save(&p).unwrap();
        // another process stores the move between the load and the two saves
        let mut stale = StateCache::load(&p);
        let mut moved = StateCache::load(&p);
        moved.poll.registry_chain_seen = two.clone();
        moved.save(&p).unwrap();
        stale.save(&p).unwrap();
        assert_eq!(on_disk(), two);
        stale.save(&p).unwrap();
        assert_eq!(on_disk(), two, "the second save");
        assert_eq!(stale.poll.registry_chain_seen, two);
        // the operator removes the key between the load and the two saves
        let mut stale = StateCache::load(&p);
        std::fs::write(&p, "{}").unwrap();
        stale.save(&p).unwrap();
        assert!(on_disk().is_empty());
        stale.save(&p).unwrap();
        assert!(on_disk().is_empty(), "the second save");
    }

    /// A racing copy must not remove the guard of the file: the file holds a comment of its
    /// current issue (`read_to`), and the copy freezes that issue below it.
    #[test]
    fn a_save_keeps_the_file_when_the_copy_freezes_an_issue_below_what_the_file_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let on_disk = || StateCache::load(&p).poll.registry_chain_seen;
        let mut first = StateCache::default();
        first.poll.registry_chain_seen = seen(&[(2, Some(0), None)]);
        first.save(&p).unwrap();
        let mut racing = StateCache::load(&p);
        let mut reader = StateCache::load(&p);
        let mut read = seen(&[(2, Some(0), None)]);
        read[0].read_to = Some(30);
        reader.poll.registry_chain_seen = read.clone();
        reader.save(&p).unwrap();
        // the racing copy read a chain that freezes the issue 2 at the comment 10
        racing.poll.registry_chain_seen = seen(&[(2, Some(0), Some(10)), (7, Some(9), None)]);
        racing.save(&p).unwrap();
        assert_eq!(on_disk(), read);
        // control: a freeze that is not below what the file read
        let mut later = StateCache::load(&p);
        let mut other = StateCache::load(&p);
        other.poll.registry_chain_seen = read.clone();
        other.poll.registry_chain_seen[0].read_to = Some(31);
        other.save(&p).unwrap();
        let moved = seen(&[(2, Some(0), Some(40)), (7, Some(39), None)]);
        later.poll.registry_chain_seen = moved.clone();
        later.save(&p).unwrap();
        assert_eq!(on_disk(), moved);
    }

    /// The forms of the key in the file: the full one, and the two earlier ones.
    #[test]
    fn the_chain_memory_reads_its_earlier_forms() {
        let s: StateCache = serde_json::from_str(
            r#"{"registry_chain_seen":[2,{"issue":7,"from":9},{"issue":8,"from":20,"frozen_at":80,"read_to":77}]}"#,
        )
        .unwrap();
        let mut want = seen(&[(2, None, None), (7, Some(9), None), (8, Some(20), Some(80))]);
        want[2].read_to = Some(77);
        assert_eq!(s.poll.registry_chain_seen, want);
        assert_eq!(
            serde_json::to_value(&want).unwrap(),
            serde_json::json!([
                {"issue": 2},
                {"issue": 7, "from": 9},
                {"issue": 8, "from": 20, "frozen_at": 80, "read_to": 77}
            ])
        );
        let none: StateCache = serde_json::from_str("{}").unwrap();
        assert!(none.poll.registry_chain_seen.is_empty());
    }
}
