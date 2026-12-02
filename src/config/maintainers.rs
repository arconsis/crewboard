//! The maintainer group (spec/security-details#maintainers): the root owner and the logins that
//! the root owner added in the registry issue.
//!
//! The root owner is `owner_login` of the board config. It is pinned at join and always counts.
//! The root owner adds a person with the headerless registry comment `/crew maintainer add
//! <login> id=<user id>` and ends the power with `/crew maintainer remove <login> id=<user id>`.
//! `registry::resolve` reads these comments in the same pass as the approvals and builds a
//! [`MaintainerList`]; `ctx::load_world` keeps it in the [`MaintainerCell`] of the board config,
//! so every reader of the registry gets the group of its own read. Before the first read the
//! group is the root owner alone (fail closed).
//!
//! A comment of a maintainer counts when its author has the pinned user id and GitHub created it
//! at or after the add and before the remove ([`Group::standing`]). The past acts stay valid
//! after a remove; a new add starts a new stretch. After the remove the person has no power at
//! all. `crewboard maintainer remove` also writes `until=` into the add comment, so a deleted
//! remove comment does not give the power back; a deleted add comment removes the stretch and
//! its past acts (fail closed). The user id is the person: the login is for display.
//!
//! Pure: no reads here.

use std::sync::{Arc, RwLock};

/// The Unix seconds of a time `YYYY-MM-DDTHH:MM:SSZ` (the `until=` of an add comment).
pub fn epoch_of(ts: &str) -> Option<i64> {
    crate::clock::parse_ts(ts)
}

/// One stretch of power of one person: from the add comment to the remove comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The login as the add comment wrote it. For display: a person is matched by `id`.
    pub login: String,
    /// The GitHub user id that the add comment pinned. A comment counts only from this id.
    pub id: u64,
    /// The `created_at` of the add comment (Unix seconds): the first moment that counts.
    pub since: i64,
    /// The `created_at` of the remove comment: the first moment that does not count. `None`:
    /// still a maintainer.
    pub until: Option<i64>,
    /// The id of the add comment; 0 when unknown. `crewboard maintainer remove` writes `until=`
    /// into it.
    pub add_comment: u64,
}

impl Member {
    /// Is `epoch` inside this stretch? At or after `since`, before `until`.
    fn covers(&self, epoch: i64) -> bool {
        self.since <= epoch && self.until.is_none_or(|u| epoch < u)
    }
}

/// The stretches of every person that the root owner ever added, in the order of the registry.
/// The default is the group of the root owner alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaintainerList {
    pub members: Vec<Member>,
}

impl MaintainerList {
    /// Apply `/crew maintainer add`: a new stretch from `at`. `until`: the end that the root
    /// owner wrote into the add comment when it removed the person (`until=`). `Err`: why it
    /// changes nothing (a stretch of the person covers `at`: it is a maintainer already).
    pub fn add(&mut self, login: &str, id: u64, at: i64, until: Option<i64>) -> Result<(), String> {
        if self.members.iter().any(|m| m.id == id && m.covers(at)) {
            return Err(format!("{login} (id {id}) is a maintainer already"));
        }
        self.members.push(Member {
            login: login.to_string(),
            id,
            since: at,
            until: until.map(|u| u.max(at)),
            add_comment: 0,
        });
        Ok(())
    }

    /// Apply `/crew maintainer remove`: every stretch of `id` that covers `at` ends at `at`. A
    /// stretch whose `until=` of the add is `at` already ended here (`crewboard maintainer
    /// remove` wrote it): no change, no note. `Err`: why it changes nothing (no stretch of the
    /// person covers `at`).
    pub fn remove(&mut self, login: &str, id: u64, at: i64) -> Result<(), String> {
        let mut hit = false;
        for m in self.members.iter_mut().filter(|m| m.id == id) {
            if m.covers(at) {
                m.until = Some(at);
                hit = true;
            } else if m.until == Some(at) && m.since <= at {
                hit = true;
            }
        }
        if hit {
            Ok(())
        } else {
            Err(format!("{login} (id {id}) is not a maintainer"))
        }
    }
}

/// The place of the list in a board config. Clones share it, so a context and the copies of its
/// config see the list of the latest registry read. It never compares (a config is equal
/// whatever it holds) and is never written to a file.
#[derive(Debug, Clone, Default)]
pub struct MaintainerCell(Arc<RwLock<Arc<MaintainerList>>>);

impl MaintainerCell {
    /// The list of the latest registry read; empty before the first one.
    pub fn get(&self) -> Arc<MaintainerList> {
        self.0.read().map(|g| g.clone()).unwrap_or_default()
    }

    /// Keep the list of a registry read.
    pub fn set(&self, list: MaintainerList) {
        if let Ok(mut g) = self.0.write() {
            *g = Arc::new(list);
        }
    }
}

impl PartialEq for MaintainerCell {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for MaintainerCell {}

/// What an act of a login counts as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The root owner.
    Root,
    /// A maintainer at the time of the act: every owner act counts.
    Maintainer,
    /// Nobody, also a person before the add or after the remove: the act does not count.
    None,
}

impl Standing {
    /// Does the act count as an owner act?
    pub fn grants(self) -> bool {
        self != Standing::None
    }
}

/// The group of a board: the root owner and the list. Logins compare without letter case.
#[derive(Debug, Clone)]
pub struct Group {
    root: String,
    root_id: Option<u64>,
    list: Arc<MaintainerList>,
}

impl Group {
    pub fn new(root: &str, list: Arc<MaintainerList>) -> Self {
        Group {
            root: root.to_string(),
            root_id: None,
            list,
        }
    }

    /// The group with the pinned user id of the root owner (`owner_id` of the board config).
    pub fn with_root_id(mut self, id: Option<u64>) -> Self {
        self.root_id = id;
        self
    }

    /// The pinned user id of the root owner, if the board config has one.
    pub fn root_id(&self) -> Option<u64> {
        self.root_id
    }

    /// Is the account `login` with the user id `id` the root owner? With a pinned user id the
    /// id alone decides: a renamed account keeps the power, another account that took the old
    /// login has none, and an account without a user id has none (fail closed). Without a pinned
    /// id the login decides.
    pub fn is_root_account(&self, login: &str, id: Option<u64>) -> bool {
        match self.root_id {
            Some(root) => id == Some(root),
            None => self.is_root(login),
        }
    }

    /// The root owner: `owner_login` of the board config.
    pub fn root(&self) -> &str {
        &self.root
    }

    /// Is `login` the login of the root owner (`owner_login`)? The login alone: it names the
    /// owner and refuses an agent that acts as that login. Who has the power of the root owner,
    /// [`Self::is_root_account`] decides.
    pub fn is_root(&self, login: &str) -> bool {
        crate::base::Login::of(login).is(&self.root)
    }

    /// The standing of an act of `login` with the GitHub user id `id` at `created` (the
    /// `created_at` of its comment, or the time of a merge). `edited`: the last edit time of an
    /// edited comment. The root owner is known by its pinned user id, or by its login on a board
    /// without one ([`Self::is_root_account`]). Another person counts only by the pinned id (a
    /// renamed login keeps it): a maintainer when `created` is inside one of its stretches and
    /// the edit is inside the same stretch.
    pub fn standing(
        &self,
        login: &str,
        id: Option<u64>,
        created: i64,
        edited: Option<i64>,
    ) -> Standing {
        if self.is_root_account(login, id) {
            return Standing::Root;
        }
        let Some(id) = id else {
            return Standing::None;
        };
        if self
            .list
            .members
            .iter()
            .any(|m| m.id == id && m.covers(created) && edited.is_none_or(|e| m.covers(e)))
        {
            return Standing::Maintainer;
        }
        Standing::None
    }

    /// Does an act of `login` (user id `id`) at `epoch` count as an act of a maintainer?
    pub fn counts_at(&self, login: &str, id: Option<u64>, epoch: i64) -> bool {
        self.standing(login, id, epoch, None).grants()
    }

    /// Is `login` the root owner or a login that the root owner ever added, by login alone?
    /// Agents may not act as such a login, and the editors of its edited comments are read.
    pub fn named(&self, login: &str) -> bool {
        self.is_root(login)
            || self
                .list
                .members
                .iter()
                .any(|m| crate::base::Login::of(&m.login).is(login))
    }

    /// The root owner and every login ever added, each once.
    pub fn named_logins(&self) -> Vec<String> {
        let mut v = vec![self.root.clone()];
        for m in &self.list.members {
            if !crate::base::Login::of(&m.login).is_one_of(&v) {
                v.push(m.login.clone());
            }
        }
        v
    }

    /// [`Self::named_logins`] and the pinned user ids: the comments whose editors the feed reads.
    pub fn named_set(&self) -> crate::base::Named {
        let mut ids: Vec<u64> = self.list.members.iter().map(|m| m.id).collect();
        ids.extend(self.root_id);
        ids.sort_unstable();
        ids.dedup();
        crate::base::Named {
            logins: self.named_logins(),
            ids,
        }
    }

    /// Is `id` the pinned user id of the root owner, or the user id of a person that the root
    /// owner ever added? A renamed login keeps it.
    pub fn named_id(&self, id: u64) -> bool {
        self.root_id == Some(id) || self.list.members.iter().any(|m| m.id == id)
    }

    /// Was any person ever added?
    pub fn has_others(&self) -> bool {
        !self.list.members.is_empty()
    }

    /// The stretches that cover `now`.
    pub fn active(&self, now: i64) -> impl Iterator<Item = &Member> {
        self.list.members.iter().filter(move |m| m.covers(now))
    }

    /// The stretches that ended at or before `now`.
    pub fn removed(&self, now: i64) -> impl Iterator<Item = &Member> {
        self.list
            .members
            .iter()
            .filter(move |m| m.until.is_some_and(|u| u <= now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000;

    fn group(list: MaintainerList) -> Group {
        Group::new("owner-login", Arc::new(list))
    }

    #[test]
    fn with_a_pinned_user_id_the_id_alone_is_the_root_owner() {
        let pinned = group(MaintainerList::default()).with_root_id(Some(7));
        // the pinned account, also under a new login
        assert_eq!(
            pinned.standing("owner-login", Some(7), T, None),
            Standing::Root
        );
        assert_eq!(
            pinned.standing("renamed-login", Some(7), T, None),
            Standing::Root
        );
        // must not count: another account with the old login, an account without a user id
        assert_eq!(
            pinned.standing("owner-login", Some(8), T, None),
            Standing::None
        );
        assert_eq!(
            pinned.standing("Owner-Login", None, T, None),
            Standing::None
        );
        assert!(pinned.named_id(7) && !pinned.named_id(8));
        assert!(pinned.named_set().ids.contains(&7));
        // control: without a pinned id the login decides, as before
        let by_login = group(MaintainerList::default());
        assert_eq!(
            by_login.standing("Owner-Login", None, T, None),
            Standing::Root
        );
        assert_eq!(
            by_login.standing("renamed-login", Some(7), T, None),
            Standing::None
        );
        assert!(!by_login.named_id(7));
    }

    #[test]
    fn the_root_owner_always_counts_and_a_person_inside_a_stretch_with_the_pinned_id() {
        let mut l = MaintainerList::default();
        l.add("Maint-A", 501, T, None).unwrap();
        let g = group(l.clone());
        assert_eq!(g.standing("OWNER-login", None, 0, None), Standing::Root);
        assert_eq!(
            g.standing("maint-a", Some(501), T, None),
            Standing::Maintainer
        );
        // a comment planted before the add, another id (a renamed login), no id
        assert_eq!(
            g.standing("maint-a", Some(501), T - 1, None),
            Standing::None
        );
        assert_eq!(
            g.standing("maint-a", Some(777), T + 1, None),
            Standing::None
        );
        assert_eq!(g.standing("maint-a", None, T + 1, None), Standing::None);
        // the id is the person: a renamed login keeps the stretch
        assert_eq!(
            g.standing("renamed", Some(501), T + 1, None),
            Standing::Maintainer
        );
        assert!(g.named_id(501) && !g.named_id(777));
        // the remove ends the stretch; the past acts stay
        l.remove("maint-a", 501, T + 100).unwrap();
        let g = group(l.clone());
        assert_eq!(
            g.standing("maint-a", Some(501), T + 99, None),
            Standing::Maintainer
        );
        // after the remove: no power at all
        assert_eq!(
            g.standing("maint-a", Some(501), T + 100, None),
            Standing::None
        );
        // an edit at or after the remove voids an old comment; an edit inside the stretch does not
        assert_eq!(
            g.standing("maint-a", Some(501), T + 10, Some(T + 20)),
            Standing::Maintainer
        );
        assert_eq!(
            g.standing("maint-a", Some(501), T + 10, Some(T + 100)),
            Standing::None
        );
        assert_eq!(
            g.standing("maint-a", Some(501), T + 200, Some(T + 300)),
            Standing::None
        );
        // a new add starts a new stretch
        l.add("maint-a", 501, T + 500, None).unwrap();
        let g = group(l);
        assert_eq!(
            g.standing("maint-a", Some(501), T + 300, None),
            Standing::None
        );
        assert_eq!(
            g.standing("maint-a", Some(501), T + 500, None),
            Standing::Maintainer
        );
        assert!(g.named("MAINT-A") && g.named("owner-login") && !g.named("mallory"));
        assert_eq!(g.named_logins(), ["owner-login", "Maint-A"]);
    }

    #[test]
    fn an_add_twice_and_a_remove_without_an_add_change_nothing() {
        let mut l = MaintainerList::default();
        assert!(l.remove("maint-a", 501, T).is_err());
        l.add("maint-a", 501, T, None).unwrap();
        assert!(l.add("maint-a", 501, T + 1, None).is_err());
        assert_eq!(l.members.len(), 1);
        // control: without a list the group is the root owner alone
        let g = group(MaintainerList::default());
        assert!(!g.has_others());
        assert_eq!(g.named_logins(), ["owner-login"]);
        assert_eq!(g.standing("maint-a", Some(501), T, None), Standing::None);
    }

    #[test]
    fn the_until_of_the_add_ends_the_stretch_also_without_the_remove_comment() {
        // the remove comment was deleted: the until= of the add keeps the stretch closed
        let mut l = MaintainerList::default();
        l.add("maint-a", 501, T, Some(T + 100)).unwrap();
        let g = group(l.clone());
        assert_eq!(
            g.standing("maint-a", Some(501), T + 99, None),
            Standing::Maintainer
        );
        assert_eq!(
            g.standing("maint-a", Some(501), T + 100, None),
            Standing::None
        );
        // the remove comment that wrote the until= changes nothing more; the earlier end wins
        l.remove("maint-a", 501, T + 100).unwrap();
        l.remove("maint-a", 501, T + 50).unwrap();
        assert_eq!(l.members[0].until, Some(T + 50));
        // a remove after the end is a note; a new add starts a new stretch
        assert!(l.remove("maint-a", 501, T + 200).is_err());
        l.add("maint-a", 501, T + 300, None).unwrap();
        assert_eq!(l.members.len(), 2);
    }

    #[test]
    fn a_future_until_keeps_the_stretch_open_until_then_and_blocks_an_add_inside_it() {
        let mut l = MaintainerList::default();
        l.add("maint-a", 501, T, Some(T + 1000)).unwrap();
        let g = group(l.clone());
        assert_eq!(g.active(T + 10).count(), 1);
        assert_eq!(g.removed(T + 10).count(), 0);
        assert_eq!(g.active(T + 1000).count(), 0);
        assert_eq!(g.removed(T + 1000).count(), 1);
        // an add inside the stretch overlaps it: a note, no second stretch
        assert!(l.add("maint-a", 501, T + 500, None).is_err());
        assert_eq!(l.members.len(), 1);
        // a remove ends every stretch that covers its time
        l.remove("maint-a", 501, T + 200).unwrap();
        assert_eq!(l.members[0].until, Some(T + 200));
        // after the end an add starts a new stretch
        l.add("maint-a", 501, T + 300, None).unwrap();
        assert_eq!(l.members.len(), 2);
    }

    #[test]
    fn the_cell_is_shared_by_clones_and_never_compares() {
        let a = MaintainerCell::default();
        let b = a.clone();
        let mut l = MaintainerList::default();
        l.add("maint-a", 501, T, None).unwrap();
        a.set(l.clone());
        assert_eq!(*b.get(), l);
        assert_eq!(a, MaintainerCell::default());
    }
}
