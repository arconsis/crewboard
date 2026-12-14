//! The board: the shared table of tickets and agents (fact 12 of
//! `docs/design/backend-contract.md`): the schema, items by id, the item listing, the row of an
//! agent, the writes of a value, of a row and of the options of a field, and the automations of
//! the board that write behind the crew.
//!
//! The rules of the board are not here. `crate::board::Board` keeps "one writer per field" and
//! the size limits, and it calls this trait.

use crate::base::BackendError;
pub use crate::base::ItemId;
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
    pub id: ItemId,
    pub updated_at: String,
    pub item_type: String,
    pub project_number: Option<u64>,
    /// `OPEN` or `CLOSED` for an item that is an issue; `None` for a draft item.
    pub issue_state: Option<String>,
    /// The item is archived on the board: the item listing leaves it out, and a read by id
    /// returns it.
    pub archived: bool,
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
    pub item_id: ItemId,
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

/// A value for one field of one item, as the server takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellValue<'a> {
    Text(&'a str),
    /// A single-select option by its id.
    OptionId(&'a str),
    Number(i64),
    Clear,
}

/// One option in a write of the whole option list of a field. `id: None` is a new option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionInput {
    pub id: Option<String>,
    pub name: String,
}

/// One automation of the board (on GitHub: a workflow of the project).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// One status update of the board: a short text about the state of the work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusUpdate {
    pub id: String,
    pub body: String,
    pub created_at: String,
}

/// The reads and the writes of the board. A write of a value, a row or an option list checks no
/// rule of the crew here: its one caller is `crate::board::Board`, which checks first. The
/// delete of an automation has no rule of the crew; its one caller is
/// `crate::builtin_workflows`. A status update is posted from one file, `ops/report_status.rs`,
/// which checks the size of the text.
pub trait BoardStore {
    /// The owner of the boards of `login`.
    fn board_owner(&self, login: &str) -> Result<OwnerInfo, BackendError>;

    /// The board `number` of `owner`. `None` when it is not there or not visible.
    fn board_schema(&self, owner: &str, number: u64) -> Result<Option<BoardSchema>, BackendError>;

    /// Items by id: one entry per id, `None` for an unknown id.
    fn board_items(
        &self,
        ids: &[ItemId],
        missing: Missing,
    ) -> Result<Vec<Option<ItemSnapshot>>, BackendError>;

    /// The issue bodies of items by item id: one entry per id, `None` for an unknown id or an
    /// item that is no issue.
    fn board_issue_bodies(&self, ids: &[ItemId]) -> Result<Vec<Option<IssueBody>>, BackendError>;

    /// All item ids that the listing of the board `project_id` returns. The listing can lag.
    fn board_item_ids(&self, project_id: &str) -> Result<Vec<ItemId>, BackendError>;

    /// The number of items of the board `project_id`, with the items that the listing leaves
    /// out (archived ones). A caller compares it with the size of a listing to know whether
    /// the listing is the whole board.
    fn board_items_total(&self, project_id: &str) -> Result<u64, BackendError>;

    /// The value of the single-select field `field` on every listed item.
    fn board_select_values(
        &self,
        project_id: &str,
        field: &str,
    ) -> Result<Vec<ListedValue>, BackendError>;

    /// The draft issue behind an item. `None` if the item is not a draft issue.
    fn board_draft(&self, item_id: &ItemId) -> Result<Option<Draft>, BackendError>;

    /// Write (or clear) the value of the field `field_id` on one item.
    fn board_write(
        &self,
        project_id: &str,
        item_id: &ItemId,
        field_id: &str,
        value: CellValue<'_>,
    ) -> Result<(), BackendError>;

    /// Add the issue `content_id` to the board. An issue that is on the board returns its item
    /// id. Returns the item id.
    fn board_add_issue(&self, project_id: &str, content_id: &str) -> Result<ItemId, BackendError>;

    /// Create a draft item. Returns its item id.
    fn board_add_draft(
        &self,
        project_id: &str,
        title: &str,
        body: &str,
    ) -> Result<ItemId, BackendError>;

    /// Write the body of a draft issue.
    fn board_set_draft_body(&self, draft_id: &str, body: &str) -> Result<(), BackendError>;

    /// Create the number field `name`.
    fn board_add_number_field(&self, project_id: &str, name: &str) -> Result<(), BackendError>;

    /// Replace the whole option list of the single-select field `field`. An option of `desired`
    /// with an id keeps the color and the description that `field` has for that id.
    fn board_set_options(
        &self,
        field: &FieldInfo,
        desired: &[OptionInput],
    ) -> Result<(), BackendError>;

    /// The automations of the board `number` of `owner`.
    fn board_workflows(
        &self,
        owner: &str,
        kind: &OwnerKind,
        number: u64,
    ) -> Result<Vec<Workflow>, BackendError>;

    /// Delete one automation of the board.
    fn board_delete_workflow(&self, workflow_id: &str) -> Result<(), BackendError>;

    /// The account that made the last `Status` change of an issue. `None`: the server cannot
    /// tell (it has no such change, or its list of changes is cut).
    fn board_last_status_actor(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Option<String>, BackendError>;

    /// Post a status update with the state `status` (a name of the server) and the text `body`.
    /// Returns its id.
    fn board_add_status_update(
        &self,
        project_id: &str,
        status: &str,
        body: &str,
    ) -> Result<String, BackendError>;

    /// The newest status update of the board. `None`: the answer has none. A field that the
    /// answer does not have as a text is the empty text.
    fn board_newest_status_update(
        &self,
        project_id: &str,
    ) -> Result<Option<StatusUpdate>, BackendError>;
}
