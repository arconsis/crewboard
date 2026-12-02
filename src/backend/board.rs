//! The board: the shared table of tickets and agents (fact 12 of
//! `docs/design/backend-contract.md`). This step has the reads: the schema, items by id, the
//! item listing and the row of an agent.
//!
//! The rules of the board are not here. `crate::board::Board` keeps "one writer per field" and
//! the size limits, and it calls this trait.

use crate::base::BackendError;
use crate::base::fields::Field;
use std::collections::BTreeMap;

/// Who owns a board: an organisation or a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerKind {
    Org,
    User,
}

/// The owner of a board, with the id that the server has for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerInfo {
    pub kind: OwnerKind,
    pub node_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionInfo {
    pub id: String,
    pub name: String,
    pub color: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    pub id: String,
    pub name: String,
    pub data_type: String,
    pub options: Vec<OptionInfo>,
}

impl FieldInfo {
    pub fn option_id(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.id.as_str())
    }
}

/// The board as the server gives it: its ids, its title and its fields by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSchema {
    pub project_id: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub public: bool,
    pub owner_kind: OwnerKind,
    pub fields: BTreeMap<String, FieldInfo>,
}

/// One item of the board, read by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSnapshot {
    pub id: String,
    pub updated_at: String,
    pub item_type: String,
    pub project_number: Option<u64>,
    /// `OPEN` or `CLOSED` for an item that is an issue; `None` for a draft item.
    pub issue_state: Option<String>,
    /// Board field name -> text or option name. Fields without a value are absent. Crew code
    /// reads a value with [`ItemSnapshot::get`].
    pub fields: BTreeMap<String, String>,
}

impl ItemSnapshot {
    /// The issue behind the item is closed. `false` for an open issue and for a draft item.
    pub fn issue_closed(&self) -> bool {
        self.issue_state.as_deref() == Some("CLOSED")
    }

    /// The value of `field`, or `None` when the item has no value for it.
    pub fn get(&self, field: Field) -> Option<&str> {
        self.fields.get(field.name()).map(String::as_str)
    }
}

/// The value of one single-select field on one listed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedValue {
    pub item_id: String,
    pub option_id: Option<String>,
    pub name: Option<String>,
}

/// The draft issue of a draft item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub id: String,
    pub body: String,
}

/// The issue behind a ticket item. The body is not signed: it is data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueBody {
    pub open: bool,
    pub body: String,
}

/// What a read by id does with an item that the server does not have any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The answer of the server decides: an unknown id can be `None` or an error.
    AsAnswered,
    /// A deleted item is `None`, as an unknown id is. Every other error stays an error.
    IsNone,
}

/// The reads of the board.
pub trait BoardStore {
    /// The owner of the boards of `login`.
    fn board_owner(&self, login: &str) -> Result<OwnerInfo, BackendError>;

    /// The board `number` of `owner`. `None` when it is not there or not visible.
    fn board_schema(&self, owner: &str, number: u64) -> Result<Option<BoardSchema>, BackendError>;

    /// Items by id: one entry per id, `None` for an unknown id.
    fn board_items(
        &self,
        ids: &[String],
        missing: Missing,
    ) -> Result<Vec<Option<ItemSnapshot>>, BackendError>;

    /// The issue bodies of items by item id: one entry per id, `None` for an unknown id or an
    /// item that is no issue.
    fn board_issue_bodies(&self, ids: &[String]) -> Result<Vec<Option<IssueBody>>, BackendError>;

    /// All item ids that the listing of the board `project_id` returns. The listing can lag.
    fn board_item_ids(&self, project_id: &str) -> Result<Vec<String>, BackendError>;

    /// The value of the single-select field `field` on every listed item.
    fn board_select_values(
        &self,
        project_id: &str,
        field: &str,
    ) -> Result<Vec<ListedValue>, BackendError>;

    /// The draft issue behind an item. `None` if the item is not a draft issue.
    fn board_draft(&self, item_id: &str) -> Result<Option<Draft>, BackendError>;
}
