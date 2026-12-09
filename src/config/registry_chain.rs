//! The chain of registry issues (spec/board#registry-chain).
//!
//! GitHub refuses a comment on an issue with 2500 comments. `registry_issue` of the board config
//! is the FIRST registry issue for ever. The owner command `/crew registry-next #<n>` in a
//! registry issue names the next one: the issue is frozen at that comment, and the log goes on
//! in `#<n>`. The next issue must point back with `/crew registry-from #<prev>`, and it counts
//! from that comment on. The registry log is the comments of every issue of the chain, each
//! from its back pointer to its freeze.
//!
//! `ctx::read_registry` reads the chain and keeps it in the [`ChainCell`] of the board config.
//! Before the first read the cell is empty: a reader then knows the first issue only, and a
//! writer gets an error ([`super::BoardConfig::registry_post`]), never the first issue. A post
//! into a frozen issue would be lost without an error.
//!
//! Pure: no reads here.

use std::sync::{Arc, RwLock};

/// The comment counts of one registry issue that matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryLimits {
    /// From this count `doctor`, `status` and `start` warn.
    pub warn: usize,
    /// From this count every registry post but the next-command is refused: the rest is the
    /// reserve of the move.
    pub reserve: usize,
    /// GitHub refuses a comment on an issue with this many comments.
    pub full: usize,
}

impl RegistryLimits {
    /// The limits of GitHub: 2500 comments on one issue, a reserve of 20, a warning from 2000.
    pub const GITHUB: RegistryLimits = RegistryLimits {
        warn: 2000,
        reserve: 2480,
        full: 2500,
    };

    /// `warn,reserve,full` as three rising counts (the hidden test variable of `ctx`).
    pub fn parse(s: &str) -> Option<RegistryLimits> {
        let mut it = s.split(',').map(|p| p.trim().parse::<usize>().ok());
        let l = RegistryLimits {
            warn: it.next()??,
            reserve: it.next()??,
            full: it.next()??,
        };
        (it.next().is_none() && l.warn <= l.reserve && l.reserve < l.full).then_some(l)
    }
}

/// One registry issue of the chain as the latest read saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub issue: u64,
    /// Every comment that the issue has now, also the ones that do not count.
    pub comments: usize,
    /// The comment id of the back pointer of this issue (`/crew registry-from`): a comment of
    /// this issue counts only from this id on. 0 for the first issue.
    pub from: u64,
    /// The comment id where this issue is frozen: the id of its valid next-command, or the
    /// `at=` of that command. A comment of this issue counts only up to this id. `None`: the
    /// current issue.
    pub frozen_at: Option<u64>,
    /// The comment id of the valid next-command of this issue. `None`: the current issue.
    pub moved_by: Option<u64>,
}

impl Link {
    /// Does a comment of this issue with the id `comment_id` count?
    pub fn reads(&self, comment_id: u64) -> bool {
        comment_id >= self.from && self.frozen_at.is_none_or(|f| comment_id <= f)
    }
}

/// The chain of one registry read: the first issue first, the current issue last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    pub links: Vec<Link>,
    pub limits: RegistryLimits,
}

impl Chain {
    /// The link of `issue`, if the chain has it.
    pub fn link(&self, issue: u64) -> Option<&Link> {
        self.links.iter().find(|l| l.issue == issue)
    }

    /// The current issue: the place of every new registry post.
    pub fn current(&self) -> Option<&Link> {
        self.links.last()
    }

    /// The issue numbers, the first issue first.
    pub fn issues(&self) -> Vec<u64> {
        self.links.iter().map(|l| l.issue).collect()
    }
}

/// The chain of the latest registry read, shared by every clone of a board config. It never
/// compares (a config is equal whatever it holds) and is never written to a file.
#[derive(Debug, Clone, Default)]
pub struct ChainCell(Arc<RwLock<Option<Arc<Chain>>>>);

impl ChainCell {
    /// The chain of the latest registry read; `None` before the first one.
    pub fn get(&self) -> Option<Arc<Chain>> {
        self.0.read().ok().and_then(|g| g.clone())
    }

    /// Keep the chain of a registry read.
    pub fn set(&self, chain: Chain) {
        if let Ok(mut g) = self.0.write() {
            *g = Some(Arc::new(chain));
        }
    }
}

impl PartialEq for ChainCell {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ChainCell {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_reads_the_comments_from_its_back_pointer_to_its_move() {
        let first = Link {
            issue: 2,
            comments: 9,
            from: 0,
            frozen_at: Some(50),
            moved_by: Some(50),
        };
        assert!(first.reads(1) && first.reads(50));
        assert!(!first.reads(51), "a comment after the move does not count");
        let current = Link {
            issue: 7,
            comments: 3,
            from: 49,
            frozen_at: None,
            moved_by: None,
        };
        assert!(current.reads(49) && current.reads(u64::MAX));
        assert!(
            !current.reads(48),
            "a comment before the back pointer does not count"
        );
    }

    #[test]
    fn the_limits_read_three_rising_counts_only() {
        assert_eq!(
            RegistryLimits::parse("3, 5,6"),
            Some(RegistryLimits {
                warn: 3,
                reserve: 5,
                full: 6
            })
        );
        for bad in ["", "3,5", "3,5,6,7", "6,5,7", "3,6,6", "a,5,6"] {
            assert_eq!(RegistryLimits::parse(bad), None, "{bad}");
        }
        let g = RegistryLimits::GITHUB;
        assert!(g.warn < g.reserve && g.reserve < g.full && g.full == 2500);
    }
}
