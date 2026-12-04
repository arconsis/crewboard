//! GitHub accounts: `GET users/<login>`.

use crate::github::{BackendError, Client};
use serde_json::Value;

/// One account as `GET users/<login>` gives it (`kind` is the field `type`).
pub use crate::backend::identity::Account as User;

/// The account `login`. An account that is not there is the HTTP 404 of the client: wrap the
/// call in [`crate::github::optional`] for `None`.
pub fn get(client: &Client, login: &str) -> Result<User, BackendError> {
    let r = client.get(&format!("users/{login}"))?;
    let s = |k: &str| r.body.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(User {
        id: r.body.get("id").and_then(Value::as_u64),
        node_id: s("node_id"),
        kind: s("type"),
    })
}
