//! The backend seam: what the commands need from the server that holds the record, the board,
//! the repo and the checks (`docs/design/backend-contract.md`). A trait of this module names
//! no path and no call of one host. Today the one implementation is in `github/`.
//!
//! The seam is built in steps. A command that is not behind it yet still calls `github/`.

pub mod checks;
