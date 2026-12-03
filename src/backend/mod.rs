//! The backend seam: what the commands need from the server that holds the record, the board,
//! the repo and the checks (`docs/design/backend-contract.md`). A trait of this module names
//! no path and no call of one host. Today the one implementation is in `github/`.
//!
//! The seam is built in steps. A command that is not behind it yet still calls `github/`.

pub mod board;
pub mod checks;
pub mod hosting;
pub mod identity;
pub mod record;

use crate::base::BackendError;

/// Turn the "not found" error of the backend into `None`; every other error stays an error.
pub fn optional<T>(r: Result<T, BackendError>) -> Result<Option<T>, BackendError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(e),
    }
}
