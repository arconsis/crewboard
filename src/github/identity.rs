//! Accounts and the token on GitHub: [`Identity`] for the client. The login, the id and the
//! scopes of the token are the reads of the client itself (`GET /user`, the `x-oauth-scopes`
//! header); an account is `GET users/<login>`.

use super::api::users;
use super::{Client, GhError};
use crate::backend::identity::{Account, Identity, RateLimit};
use serde_json::Value;

impl Identity for Client {
    fn me(&self) -> Result<String, GhError> {
        self.viewer_login()
    }

    fn my_id(&self) -> Result<Option<u64>, GhError> {
        self.viewer_id()
    }

    fn token_scopes(&self) -> Option<String> {
        self.oauth_scopes()
    }

    fn account(&self, login: &str) -> Result<Account, GhError> {
        users::get(self, login)
    }

    fn push_access(&self, repo: &str) -> Result<Option<bool>, GhError> {
        Ok(self
            .get(&format!("repos/{repo}"))?
            .body
            .pointer("/permissions/push")
            .and_then(Value::as_bool))
    }

    fn budget(&self, resource: &str) -> Result<RateLimit, GhError> {
        self.rate_limit_of(resource)
    }
}
