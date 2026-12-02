//! Project items as read by id (spec/board#item-ids-are-the-source-of-truth).
//!
//! Read side of the board. The type is in `backend/board.rs`, and its parser is in
//! `github/board.rs`. `board.rs` writes the fields; `ticket/` and `ops/status.rs` use the items.

pub use crate::backend::board::ItemSnapshot;
