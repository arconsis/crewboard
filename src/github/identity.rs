//! Accounts and the token on GitHub: [`Identity`] for the client. The login, the id and the
//! scopes of the token are the reads of the client itself (`GET /user`, the `x-oauth-scopes`
//! header); an account is `GET users/<login>`.

use super::api::users;
use super::{BackendError, Client};
use crate::backend::identity::{Account, Identity, RateLimit};
use serde_json::Value;

/// `permissions.push` of a `GET repos/<repo>` answer; `None` when the answer does not say it as a
/// bool.
fn push_of(body: &Value) -> Option<bool> {
    body.pointer("/permissions/push").and_then(Value::as_bool)
}

impl Identity for Client {
    fn me(&self) -> Result<String, BackendError> {
        self.viewer_login()
    }

    fn my_id(&self) -> Result<Option<u64>, BackendError> {
        self.viewer_id()
    }

    fn token_scopes(&self) -> Option<String> {
        self.oauth_scopes()
    }

    fn account(&self, login: &str) -> Result<Account, BackendError> {
        users::get(self, login)
    }

    fn push_access(&self, repo: &str) -> Result<Option<bool>, BackendError> {
        Ok(push_of(&self.get(&format!("repos/{repo}"))?.body))
    }

    fn budget(&self, resource: &str) -> Result<RateLimit, BackendError> {
        self.rate_limit_of(resource)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn push_access_is_said_only_by_a_bool() {
        assert_eq!(push_of(&json!({"permissions": {"push": true}})), Some(true));
        assert_eq!(
            push_of(&json!({"permissions": {"push": false}})),
            Some(false)
        );
        for body in [
            json!({}),
            json!([]),
            json!({"permissions": {}}),
            json!({"permissions": {"push": "true"}}),
        ] {
            assert_eq!(push_of(&body), None, "{body}");
        }
    }
}
