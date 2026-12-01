//! The persons whose edited comments the feed must check (spec/security-details#maintainers): the
//! root owner and every person that the root owner ever added, by login and by pinned user id. A
//! renamed maintainer keeps the id, so a comment counts as theirs by either.

/// Logins and user ids of the maintainer group, as far as a reader knows them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    pub logins: Vec<String>,
    pub ids: Vec<u64>,
}

impl Named {
    /// A set of logins without ids: the root owner alone, before the group is known.
    pub fn logins_only(logins: Vec<String>) -> Self {
        Named {
            logins,
            ids: Vec::new(),
        }
    }

    /// Is a comment of `login` with the user id `id` by one of them? Logins compare without
    /// letter case.
    pub fn has(&self, login: &str, id: Option<u64>) -> bool {
        self.logins.iter().any(|l| l.eq_ignore_ascii_case(login))
            || id.is_some_and(|i| self.ids.contains(&i))
    }
}
