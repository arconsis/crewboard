//! One link of the chain memory of a host (spec/board#registry-chain). It lives here because
//! the state file holds it and the registry logic compares it.

/// One registry issue of the chain memory of a host (the state key `registry_chain_seen`,
/// spec/board#registry-chain): what the last read of the host saw of the issue.
///
/// In the file: `{"issue": 7, "from": 9, "frozen_at": 80}`. A value that is not there is not
/// remembered (the forms of earlier state files: a plain issue number, and `{issue, from}`);
/// the next read stores it. The current issue has no `frozen_at`.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(from = "SeenRepr", into = "SeenRepr")]
pub struct SeenLink {
    pub issue: u64,
    /// The lower bound of the issue: the first comment id of it that counts (0 for the first
    /// issue).
    pub from: Option<u64>,
    /// The comment id where the issue is frozen. `None` for the last link: the current issue.
    pub frozen_at: Option<u64>,
    /// For the current issue: the highest comment id of it that the host read as a part of the
    /// log. A freeze below it would take comments back that the host read.
    pub read_to: Option<u64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum SeenRepr {
    Issue(u64),
    Link {
        issue: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frozen_at: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        read_to: Option<u64>,
    },
}

impl From<SeenRepr> for SeenLink {
    fn from(r: SeenRepr) -> Self {
        match r {
            SeenRepr::Issue(issue) => SeenLink {
                issue,
                from: None,
                frozen_at: None,
                read_to: None,
            },
            SeenRepr::Link {
                issue,
                from,
                frozen_at,
                read_to,
            } => SeenLink {
                issue,
                from,
                frozen_at,
                read_to,
            },
        }
    }
}

impl From<SeenLink> for SeenRepr {
    fn from(l: SeenLink) -> Self {
        SeenRepr::Link {
            issue: l.issue,
            from: l.from,
            frozen_at: l.frozen_at,
            read_to: l.read_to,
        }
    }
}
