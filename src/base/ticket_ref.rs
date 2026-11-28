//! One ticket: an issue in a repo of the initiative (spec/tickets).

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

use super::{repo_key, same_repo};

/// A ticket by its repo (`owner/name`) and issue number. `Display` is `owner/name#n`, the form of
/// the CLI, the messages and the state file, in the spelling it was made with. Two refs of one
/// ticket can differ in the case of the repo (GitHub names are case-insensitive), so equality,
/// hash and order use [`TicketRef::key`]: `Org/Repo#7` and `org/repo#7` are one ticket, also as a
/// map key.
#[derive(Debug, Clone)]
pub struct TicketRef {
    /// `owner/name`, as GitHub or the user wrote it.
    pub repo: String,
    pub issue: u64,
}

impl TicketRef {
    pub fn new(repo: impl Into<String>, issue: u64) -> Self {
        TicketRef {
            repo: repo.into(),
            issue,
        }
    }

    /// Parse `owner/name#n`. `None` for any other text.
    pub fn parse(s: &str) -> Option<Self> {
        let (repo, n) = s.rsplit_once('#')?;
        let (owner, name) = repo.split_once('/')?;
        if owner.is_empty() || name.is_empty() || name.contains('/') {
            return None;
        }
        Some(TicketRef::new(repo, n.parse().ok()?))
    }

    /// The key of the ticket for comparisons and for the note memory of the state file:
    /// `owner/name#n` with the repo in lower case, so `Org/Repo#7` and `org/repo#7` are one
    /// ticket.
    pub fn key(&self) -> String {
        format!("{}#{}", repo_key(&self.repo), self.issue)
    }

    /// Is this the issue `issue` of `repo` (any case of the repo name)?
    pub fn is(&self, repo: &str, issue: u64) -> bool {
        self.issue == issue && same_repo(&self.repo, repo)
    }
}

impl PartialEq for TicketRef {
    fn eq(&self, other: &Self) -> bool {
        other.is(&self.repo, self.issue)
    }
}

impl Eq for TicketRef {}

impl Hash for TicketRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        repo_key(&self.repo).hash(state);
        self.issue.hash(state);
    }
}

impl PartialOrd for TicketRef {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TicketRef {
    fn cmp(&self, other: &Self) -> Ordering {
        (repo_key(&self.repo), self.issue).cmp(&(repo_key(&other.repo), other.issue))
    }
}

impl TicketRef {
    /// The owner and the name of the repo; `None` when the repo has no `/`.
    pub fn owner_and_name(&self) -> Option<(&str, &str)> {
        self.repo.split_once('/')
    }
}

impl fmt::Display for TicketRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.repo, self.issue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_parse_are_inverse() {
        let t = TicketRef::new("Org/Repo", 7);
        assert_eq!(t.to_string(), "Org/Repo#7");
        assert_eq!(TicketRef::parse("Org/Repo#7").map(|p| p.repo), Some(t.repo));
        for bad in ["7", "o/r", "o/r#", "o/r#x", "/r#1", "o/#1", "o/r/x#1", "#1"] {
            assert_eq!(TicketRef::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_key_ignores_the_case_of_the_repo_and_the_display_keeps_it() {
        let a = TicketRef::new("Org/Repo", 7);
        let b = TicketRef::new("org/repo", 7);
        assert_eq!(a.key(), "org/repo#7");
        assert_eq!(a.key(), b.key());
        assert_ne!(a.key(), TicketRef::new("org/repo", 8).key());
        assert_ne!(a.key(), TicketRef::new("org/other", 7).key());
        assert_eq!(a.owner_and_name(), Some(("Org", "Repo")));
        assert_eq!(
            b.to_string(),
            "org/repo#7",
            "the display keeps the spelling"
        );
    }

    #[test]
    fn equality_hash_and_order_ignore_the_case_of_the_repo() {
        use std::collections::{BTreeMap, HashSet};
        let a = TicketRef::new("Acme/Widgets", 7);
        let b = TicketRef::new("acme/widgets", 7);
        assert_eq!(a, b);
        assert!(a.is("ACME/widgets", 7));
        assert!(!a.is("acme/widgets", 8));
        assert!(!a.is("acme/gadgets", 7));
        assert_ne!(a, TicketRef::new("acme/gadgets", 7));
        assert_ne!(a, TicketRef::new("acme/widgets", 8));
        let set: HashSet<TicketRef> = [a.clone()].into_iter().collect();
        assert!(set.contains(&b));
        assert!(!set.contains(&TicketRef::new("acme/gadgets", 7)));
        let mut map = BTreeMap::new();
        map.insert(a.clone(), 1);
        map.insert(b.clone(), 2);
        assert_eq!(map.len(), 1);
        assert_eq!(map.get(&TicketRef::new("ACME/WIDGETS", 7)), Some(&2));
        // the order is the order of the key: by the lower-case repo, then the number
        let mut v = [
            TicketRef::new("b/x", 1),
            TicketRef::new("A/x", 2),
            TicketRef::new("a/x", 1),
        ];
        v.sort();
        let shown: Vec<String> = v.iter().map(ToString::to_string).collect();
        assert_eq!(shown, ["a/x#1", "A/x#2", "b/x#1"]);
    }
}
