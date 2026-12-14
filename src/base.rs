//! Base types that every module may import: who acts ([`Role`], [`Actor`]), a rule said no
//! ([`Refusal`], [`Verdict`]) and a GitHub failure ([`BackendError`]). This module imports nothing
//! from the crate. [`ignore`] names the reasons for dropping a result on purpose (it lives in the
//! crate `host-lock`, which needs it too, and is re-exported here). [`ids`] is the
//! catalog of the rule ids that a refusal names. [`TicketRef`] names one ticket; [`fields::Field`]
//! names one field of the board. [`Login`] is a GitHub login with the one rule to compare two.

pub mod ci;
pub mod fields;
pub mod ids;
pub mod install_path;
mod item_id;
mod login;
mod named;
pub mod quoted;
pub mod runtime;
pub mod shell;
pub mod trust_path;
pub use host_lock::ignore;
mod branch;
mod seen_link;
mod ticket_ref;

pub use branch::is_ticket_branch;
/// The one rule for repo names: ASCII lower case (spec/messages#repo-names).
pub use crewboard_protocol::canonical::{repo_key, same_repo};
pub use item_id::ItemId;
pub use login::Login;
pub use named::Named;
pub use seen_link::SeenLink;
pub use ticket_ref::TicketRef;

use std::fmt;

/// What a tool name may look like, for the error of a bad name.
pub const TOOL_NAME_RULE: &str = "a-z, 0-9, '-', '_', '.', '+'; at most 40 characters";

/// Tool names: what a command line can start safely. No path, no space. The agent config
/// (`tools`), `join --tool` and `detect_tools` of `.crewboard.toml` use it.
pub fn valid_tool_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.' | '+')
        })
        && !s.starts_with('-')
}

/// An agent's role on the board (`Role` field, spec/board#fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Coordinator,
    Dev,
}

impl Role {
    /// The role named `dev` or `coordinator` (the spelling of the CLI and the owner commands).
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "dev" => Some(Role::Dev),
            "coordinator" => Some(Role::Coordinator),
            _ => None,
        }
    }
}

impl Role {
    /// Like [`Role::parse`], with the text that the CLI and the owner commands print.
    pub fn parse_named(s: &str) -> Result<Role, String> {
        Role::parse(s).ok_or_else(|| format!("role '{s}' is not dev or coordinator"))
    }
}

/// Who performs an action: the owner, or an agent with a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    Owner,
    Agent(Role),
}

impl Actor {
    pub fn is_owner(self) -> bool {
        self == Actor::Owner
    }
    pub fn is_coordinator(self) -> bool {
        self == Actor::Agent(Role::Coordinator)
    }
    pub fn is_dev(self) -> bool {
        self == Actor::Agent(Role::Dev)
    }
}

/// A rule said no. `rule` is an id of the catalog ([`ids`]); the CLI prints it and exits 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub rule: ids::RuleId,
    pub message: String,
}

impl Refusal {
    pub fn new(rule: ids::RuleId, message: impl Into<String>) -> Self {
        Refusal {
            rule,
            message: message.into(),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "refused [rule={}]: {}", self.rule, self.message)
    }
}

impl std::error::Error for Refusal {}

pub type Verdict = Result<(), Refusal>;

/// Everything that can go wrong in a call to the backend: the server that holds the record, the
/// board, the repo and the checks. Today the one backend is GitHub
/// (`docs/design/backend-contract.md`), and the texts of the variants name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendError {
    /// No token, or the token was refused (HTTP 401).
    Auth(String),
    /// Transport failure: DNS, TLS, timeout, connection reset.
    Network(String),
    /// HTTP status >= 400 on REST (or a non-200 GraphQL status).
    /// `accepted_permissions` is the value of the `x-accepted-github-permissions` header
    /// (e.g. `checks=read`), kept so a 403 can name the permission the token lacks.
    Http {
        status: u16,
        message: String,
        accepted_permissions: Option<String>,
    },
    /// HTTP 200 on GraphQL, but the `errors` array is present.
    GraphQl(String),
    /// HTTP 200 on GraphQL, with `INSUFFICIENT_SCOPES` errors: the token lacks a scope.
    /// `needed` is the union of the "requires one of" lists, `granted` the scopes of the token,
    /// `other` the distinct messages of any other errors in the same answer.
    InsufficientScopes {
        needed: Vec<String>,
        granted: Vec<String>,
        other: Vec<String>,
    },
    /// The answer has a different shape than expected.
    Shape(String),
    /// A list that the caller needs complete has more pages than crewboard reads
    /// ([`MAX_PAGES`]; [`FEED_MAX_PAGES`] for the comment feed of a repo). A repeat gives the
    /// same answer.
    PageLimit(String),
    /// A long read stopped itself, because it would use up the request budget that the other
    /// commands of the account need ([`FEED_BUDGET_RESERVE`]). Nothing was changed.
    BudgetReserve(String),
    /// "temporary conflict" after the retries were used up.
    ConflictExhausted(String),
    /// The client refused a write before it sent it (the write cap of a wake,
    /// `github::write_cap`). Nothing went to GitHub; the CLI exits 2 like any refusal.
    Refused(Refusal),
}

/// The most pages one list read of the backend follows (100 items each, so 5000 items). A list
/// that is longer is an error, never a cut list.
pub const MAX_PAGES: usize = 50;

/// The most pages one read of the comment feed of a repo follows, over all its windows (100
/// comments each, so about 40000 comments). The feed is the one list that grows for the whole
/// life of a repo, so it is read in windows of [`MAX_PAGES`] pages
/// (spec/events#polling-and-rate-limits). This bound stops a read that would use up the
/// request budget; a feed that is longer is an error, never a cut feed.
pub const FEED_MAX_PAGES: usize = 400;

/// The most pages one read of the WHOLE comment feed of a repo follows (`status`, `audit`):
/// about 250000 comments. Such a read is wanted: it is the full read that finds a deleted
/// comment, and `status` keeps its result as a local copy, so it is rare
/// (spec/events#the-local-copy-of-the-feed). It prints a progress line for each
/// [`MAX_PAGES`] pages. The bound is for one repo, and it is half of the hourly request budget
/// of an account; it only stops a runaway read. What keeps the budget for the other commands is
/// [`FEED_BUDGET_RESERVE`].
pub const FEED_FULL_MAX_PAGES: usize = 2500;

/// The read of the whole feed stops when the account has fewer REST requests left than this
/// (as the last answer of the host said). `watch`, `tick` and `verify` of the same account
/// need requests in the same hour.
pub const FEED_BUDGET_RESERVE: u64 = 500;

/// The start of the message of a rate limit error: `rate limited; retry after <N> s (<limit>)`.
pub const RATE_LIMITED: &str = "rate limited; retry after ";

impl BackendError {
    /// HTTP 404: the thing asked for is not there (or the token may not see it).
    pub fn is_not_found(&self) -> bool {
        matches!(self, BackendError::Http { status: 404, .. })
    }

    /// A failure that may go away by itself: a transport error (connect, send, timeout, reset)
    /// or HTTP 500, 502, 503, 504. An auth error, a 4xx, a GraphQL error or a bad shape is
    /// never transient. A transient error does not say whether the request was applied.
    pub fn is_transient(&self) -> bool {
        match self {
            BackendError::Network(_) => true,
            BackendError::Http { status, .. } => matches!(status, 500 | 502..=504),
            _ => false,
        }
    }

    /// The error of a rate limit answer that the client did not wait out.
    pub fn rate_limited(status: u16, wait: u64, what: &str) -> BackendError {
        BackendError::Http {
            status,
            message: format!("{RATE_LIMITED}{wait} s ({what})"),
            accepted_permissions: None,
        }
    }

    /// The seconds that a rate limit error asks to wait before the next request. `None`: the
    /// error is no rate limit error.
    pub fn rate_limit_wait(&self) -> Option<u64> {
        let BackendError::Http {
            status: 403 | 429,
            message,
            ..
        } = self
        else {
            return None;
        };
        let rest = message.strip_prefix(RATE_LIMITED)?;
        let digits = rest.split(' ').next()?;
        digits.parse().ok()
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackendError::Auth(m) => write!(f, "GitHub authentication failed: {m}"),
            BackendError::Network(m) => write!(f, "network error: {m}"),
            BackendError::Http {
                status, message, ..
            } => write!(f, "GitHub HTTP {status}: {message}"),
            BackendError::GraphQl(m) => write!(f, "GitHub GraphQL error: {m}"),
            BackendError::InsufficientScopes {
                needed,
                granted,
                other,
            } => {
                write!(f, "{}", scope_message(needed, granted))?;
                if !other.is_empty() {
                    write!(f, " Other GitHub GraphQL errors: {}", other.join("; "))?;
                }
                Ok(())
            }
            BackendError::Shape(m) => write!(f, "unexpected GitHub answer: {m}"),
            BackendError::PageLimit(m) => write!(f, "list too long: {m}"),
            BackendError::BudgetReserve(m) => write!(f, "request budget: {m}"),
            BackendError::ConflictExhausted(m) => {
                write!(f, "GitHub write conflict persisted after 3 retries: {m}")
            }
            BackendError::Refused(r) => write!(f, "{r}"),
        }
    }
}

/// The scope name for `gh auth refresh -s`: the two project scopes are one scope for `gh`.
fn refresh_scope(scope: &str) -> &str {
    match scope {
        "read:project" | "project" => "project",
        other => other,
    }
}

/// One line for a token that lacks scopes: what is missing, what the token has, the fix.
fn scope_message(needed: &[String], granted: &[String]) -> String {
    let mut refresh: Vec<&str> = Vec::new();
    for n in needed {
        let r = refresh_scope(n);
        if !refresh.contains(&r) {
            refresh.push(r);
        }
    }
    let has = if granted.is_empty() {
        "none".to_string()
    } else {
        granted.join(", ")
    };
    let (noun, pron) = if needed.len() == 1 {
        ("scope", "that scope")
    } else {
        ("scopes", "those scopes")
    };
    format!(
        "the GitHub token lacks the {noun} {} (it has: {has}). For a gh login: gh auth refresh -h github.com -s {}. Or create a token with {pron}.",
        needed.join(", "),
        refresh.join(","),
    )
}

impl std::error::Error for BackendError {}
