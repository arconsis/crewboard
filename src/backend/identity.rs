//! Accounts and the token (fact 7 of `docs/design/backend-contract.md`): who the token belongs
//! to, the scopes of the token, an account by its login, the write access of the token to a
//! repo, and the request budget. The compare of logins and user ids stays in `base` (`Login`)
//! and in the callers: this trait only reads.

use crate::base::BackendError;

/// One account as a read by its login gives it. A field that the answer does not have is
/// `None`. It has no `PartialEq`: two accounts are never compared by value; a caller compares
/// the user id, or a login through `base::Login`.
#[derive(Debug, Clone)]
pub struct Account {
    /// The numeric user id.
    pub id: Option<u64>,
    pub node_id: Option<String>,
    /// The kind of the account (`User` or `Organization`).
    pub kind: Option<String>,
}

/// The request budget of one resource of the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    pub remaining: u64,
    pub limit: u64,
    /// When the budget is full again, as Unix seconds.
    pub reset: i64,
}

/// The reads of accounts and of the token.
pub trait Identity {
    /// The login of the account that the token belongs to. The backend reads it once per run.
    fn me(&self) -> Result<String, BackendError>;

    /// The user id of that account, read with [`Identity::me`]. `None`: the answer had no id.
    fn my_id(&self) -> Result<Option<u64>, BackendError>;

    /// The scopes of a classic token, as the last answer named them (for example
    /// `project, repo`). `None`: no answer named them yet, or the token is fine-grained.
    fn token_scopes(&self) -> Option<String>;

    /// The account `login`. An account that is not there is the "not found" error of the
    /// backend (wrap the call in [`super::optional`] for `None`).
    fn account(&self, login: &str) -> Result<Account, BackendError>;

    /// May the token push to `repo`? `None`: the answer does not say. A repo that the token
    /// cannot see is the "not found" error of the backend.
    fn push_access(&self, repo: &str) -> Result<Option<bool>, BackendError>;

    /// The request budget of `resource` (`core` for REST, `graphql`).
    fn budget(&self, resource: &str) -> Result<RateLimit, BackendError>;
}
