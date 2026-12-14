//! The board (GitHub Project v2): schema, item reads by id, field writes.
//!
//! Rules built in here (spec/board#fields, spec/board#item-ids-are-the-source-of-truth):
//!
//! - Every field value is written by [`Board::write`], which asks the field-writer table
//!   ([`check_field_write`]) first: "one writer per field" holds by construction. Two fields
//!   are the exception: `Status` and `State` are written by [`Board::write_status`] and
//!   [`Board::write_state`], which run no check of their own. Their gate is the transition
//!   check of the caller (`rules::status`, `rules::lifecycle`). A field is a [`Field`], never a
//!   string.
//! - Every text write checks the 1024-byte limit first
//!   ([`crate::rules::limits::check_text_field`]).
//! - Single-select options are written only by [`Board::write_options`]: it merges with the
//!   existing ids (the complete-list rule), writes, reads back, and checks with
//!   `verify_ids_kept` that no earlier id was lost.
//! - Known items are read by id (`nodes(ids:)`). The item listing is used only to
//!   discover items and to report items that are missing from it.

use crate::backend::board::{BoardSchema, BoardStore, CellValue, Missing, OptionInput};
/// The id of a board item, the type of every item id of [`Board`].
pub use crate::base::ItemId;
use crate::base::{BackendError, ids};
use crate::error::{CbError, CbResult};
use crate::items::ItemSnapshot;
use crate::rules::fields::{Field, FieldType, Item, WriteCtx, check_field_write};
use crate::rules::lifecycle::State;
use crate::rules::limits::check_text_field;
use crate::rules::options::{
    DesiredOption, OptionEntry, check_option_limit, names_missing_after, rebase_on_fresh,
    verify_ids_kept, verify_ids_kept_except,
};
use crate::rules::status::Status;
use std::collections::BTreeMap;

pub use crate::backend::board::{
    Draft, FieldInfo, IssueBody, ListedValue, OptionInfo, OwnerInfo, OwnerKind,
};

/// What the owner does about an archived board item that is still in use. Every write to such
/// an item fails, and the item listing leaves it out.
pub const ARCHIVED_FIX: &str =
    "The owner restores the item on the board: project menu \"Archived items\", then \"Restore\"";

/// True for the GraphQL error of GitHub for a field write to an archived item (type
/// `VALIDATION`, message `The item is archived and cannot be updated`; seen 2026-12).
fn is_archived_refusal(message: &str) -> bool {
    message.contains("item is archived")
}

/// A field by its name on the board. Crew code names a field with a [`Field`]; a test can name a
/// scratch field of its own. There is no impl for `str`, so a misspelt field name does not
/// compile.
pub trait FieldName {
    fn board_name(&self) -> &str;
}

impl FieldName for Field {
    fn board_name(&self) -> &str {
        self.name()
    }
}

/// The item that a field write goes to: a ticket (`Work`) or an agent item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemRef<'a> {
    pub item: Item,
    pub id: &'a ItemId,
}

impl<'a> ItemRef<'a> {
    pub fn work(id: &'a ItemId) -> Self {
        ItemRef {
            item: Item::Work,
            id,
        }
    }

    pub fn agent(id: &'a ItemId) -> Self {
        ItemRef {
            item: Item::Agent,
            id,
        }
    }
}

/// A value for [`Board::write`]. Its type must be the type of the field ([`Field::kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldValue<'a> {
    Text(&'a str),
    /// A single-select option by name. The option must exist.
    Option(&'a str),
    Number(i64),
    /// No value (for example the `Agent` of a reassigned ticket).
    Clear,
}

impl FieldInfo {
    pub fn entries(&self) -> Vec<OptionEntry> {
        self.options
            .iter()
            .map(|o| OptionEntry {
                id: o.id.clone(),
                name: o.name.clone(),
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct Board {
    pub project_id: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub public: bool,
    pub owner: String,
    pub owner_kind: OwnerKind,
    pub fields: BTreeMap<String, FieldInfo>,
}

/// Look up the owner of a project: organisation or user.
pub fn owner_info(store: &dyn BoardStore, login: &str) -> CbResult<OwnerInfo> {
    Ok(store.board_owner(login)?)
}

impl Board {
    /// The Status field of the board has the option of `status` (a board that `init` made
    /// before the option existed lacks Dropped).
    pub fn has_status_option(&self, status: Status) -> bool {
        self.has_field(Field::Status)
            .is_some_and(|f| f.option_id(status.name()).is_some())
    }

    /// Load the project by owner login and number.
    pub fn load(store: &dyn BoardStore, owner: &str, number: u64) -> CbResult<Board> {
        let schema = store.board_schema(owner, number)?.ok_or_else(|| {
            CbError::config(format!(
                "project {number} of {owner} not found or not visible"
            ))
        })?;
        Ok(Board::from_schema(schema, owner))
    }

    fn from_schema(s: BoardSchema, owner: &str) -> Board {
        Board {
            project_id: s.project_id,
            number: s.number,
            title: s.title,
            url: s.url,
            public: s.public,
            owner: owner.to_string(),
            owner_kind: s.owner_kind,
            fields: s.fields,
        }
    }

    /// Re-read the fields (after a schema write).
    pub fn reload(&mut self, store: &dyn BoardStore) -> CbResult<()> {
        let fresh = Board::load(store, &self.owner, self.number)?;
        self.fields = fresh.fields;
        Ok(())
    }

    /// The field, or a config error that names `init` when the board lacks it.
    pub fn field(&self, field: impl FieldName) -> CbResult<&FieldInfo> {
        self.field_by_name(field.board_name())
    }

    /// [`Board::field`] by the name on the board (inside the option writer, where the name is
    /// already resolved).
    fn field_by_name(&self, name: &str) -> CbResult<&FieldInfo> {
        self.fields.get(name).ok_or_else(|| {
            CbError::config(format!(
                "the board has no field '{name}'; run `crewboard init --project {}` first",
                self.number
            ))
        })
    }

    /// The field, or `None` when the board lacks it.
    pub fn has_field(&self, field: impl FieldName) -> Option<&FieldInfo> {
        self.fields.get(field.board_name())
    }

    /// Replace the cached options of a field (after a fresh read).
    pub fn cache_options(&mut self, field: impl FieldName, options: Vec<OptionInfo>) {
        if let Some(f) = self.fields.get_mut(field.board_name()) {
            f.options = options;
        }
    }

    /// Read items by id. The answer has one entry per id, `None` for an unknown id.
    pub fn read_items(
        &self,
        store: &dyn BoardStore,
        ids: &[ItemId],
    ) -> CbResult<Vec<Option<ItemSnapshot>>> {
        Ok(store.board_items(ids, Missing::AsAnswered)?)
    }

    /// The issue bodies of items, read by item id in one request for each 100 ids. The answer
    /// has one entry per id: `None` for an unknown id or an item that is no issue (a draft).
    /// The path check of `assign` reads the bodies of the other tickets in work with it.
    pub fn read_issue_bodies(
        &self,
        store: &dyn BoardStore,
        ids: &[ItemId],
    ) -> CbResult<Vec<Option<IssueBody>>> {
        Ok(store.board_issue_bodies(ids)?)
    }

    /// Read items by id, with `None` for deleted items as well as null nodes.
    pub fn read_items_tolerant(
        &self,
        store: &dyn BoardStore,
        ids: &[ItemId],
    ) -> CbResult<Vec<Option<ItemSnapshot>>> {
        Ok(store.board_items(ids, Missing::IsNone)?)
    }

    /// Read one item by id; it must exist and belong to this project.
    pub fn read_item(&self, store: &dyn BoardStore, id: &ItemId) -> CbResult<ItemSnapshot> {
        let it = self
            .read_items_tolerant(store, std::slice::from_ref(id))?
            .into_iter()
            .next()
            .flatten()
            .ok_or_else(|| CbError::config(format!("item {id} not found on the board")))?;
        if it.project_number.is_some_and(|n| n != self.number) {
            return Err(CbError::config(format!(
                "item {id} belongs to another project"
            )));
        }
        Ok(it)
    }

    /// The number of items of the board, with the archived ones that a listing leaves out.
    pub fn count_items(&self, store: &dyn BoardStore) -> CbResult<u64> {
        Ok(store.board_items_total(&self.project_id)?)
    }

    /// All item ids that the (eventually consistent) listing returns. Pages through all.
    pub fn list_item_ids(&self, store: &dyn BoardStore) -> CbResult<Vec<ItemId>> {
        Ok(store.board_item_ids(&self.project_id)?)
    }

    /// The value of one single-select field on every listed item. The option is `None` for an
    /// item without a value. One read per 100
    /// items. The listing lags for items added in the last minutes, so a caller
    /// that must know every user of an option adds the items it knows by id.
    pub fn list_select_values(
        &self,
        store: &dyn BoardStore,
        field: impl FieldName,
    ) -> CbResult<Vec<ListedValue>> {
        Ok(store.board_select_values(&self.project_id, field.board_name())?)
    }

    /// The draft issue behind an agent item: its id (`DI_...`, not the item id) and body.
    /// `None` if the item is not a draft issue.
    pub fn read_draft(&self, store: &dyn BoardStore, item_id: &ItemId) -> CbResult<Option<Draft>> {
        Ok(store.board_draft(item_id)?)
    }

    /// Write the body of a draft issue (the agent item, spec/profiles#storage). Same size rule as a
    /// message body.
    pub fn set_draft_body(
        &self,
        store: &dyn BoardStore,
        draft_id: &str,
        body: &str,
    ) -> CbResult<()> {
        crate::rules::limits::check_body(body)?;
        Ok(store.board_set_draft_body(draft_id, body)?)
    }

    /// Create a draft item (an agent item). Returns its id.
    pub fn add_draft(&self, store: &dyn BoardStore, title: &str, body: &str) -> CbResult<ItemId> {
        Ok(store.board_add_draft(&self.project_id, title, body)?)
    }

    /// THE write of a field value (spec/board#fields, "One writer per field"). The field-writer
    /// table decides first ([`check_field_write`]): a refused write sends no request. `who` holds
    /// the facts of the write. `Status` and `State` are refused here (`use-transition`): their
    /// writers are [`Board::write_status`] and [`Board::write_state`].
    pub fn write(
        &self,
        store: &dyn BoardStore,
        at: ItemRef<'_>,
        field: Field,
        value: FieldValue<'_>,
        who: &WriteCtx,
    ) -> CbResult<()> {
        check_field_write(at.item, field, who)?;
        self.put(store, at.id, field, value)
    }

    /// The `Status` of a ticket. The Status flow (spec/tickets#status-flow-and-writers) is checked
    /// by the caller with the transition rules of [`crate::rules::status`].
    pub fn write_status(
        &self,
        store: &dyn BoardStore,
        item_id: &ItemId,
        to: Status,
    ) -> CbResult<()> {
        self.put(store, item_id, Field::Status, FieldValue::Option(to.name()))
    }

    /// The `State` of an agent item. The lifecycle (spec/board#lifecycle) is checked by the
    /// caller with the transition rules of [`crate::rules::lifecycle`].
    pub fn write_state(&self, store: &dyn BoardStore, item_id: &ItemId, to: State) -> CbResult<()> {
        self.put(store, item_id, Field::State, FieldValue::Option(to.name()))
    }

    /// The request behind every field write. The value type must be the field type
    /// ([`value_fits`]): a wrong type is an error before any request, in every build.
    fn put(
        &self,
        store: &dyn BoardStore,
        item_id: &ItemId,
        field: Field,
        value: FieldValue<'_>,
    ) -> CbResult<()> {
        value_fits(field, value)?;
        match value {
            FieldValue::Text(t) => self.set_text(store, item_id, field, t),
            FieldValue::Option(o) => self.set_select(store, item_id, field, o),
            FieldValue::Number(n) => self.set_number(store, item_id, field, n),
            FieldValue::Clear => self.clear_field(store, item_id, field),
        }
    }

    /// The one call that sends a field value. GitHub refuses a write to an archived item
    /// (`The item is archived and cannot be updated`): that error gets a text that names the
    /// item, the field and the fix. It stays a GitHub error with the same exit code.
    fn cell(
        &self,
        store: &dyn BoardStore,
        item_id: &ItemId,
        field: Field,
        field_id: &str,
        value: CellValue<'_>,
    ) -> CbResult<()> {
        match store.board_write(&self.project_id, item_id, field_id, value) {
            Err(BackendError::GraphQl(m)) if is_archived_refusal(&m) => {
                Err(BackendError::GraphQl(format!(
                    "the board item {item_id} is archived, so GitHub refuses the write of its field {field} (\"{m}\"). {ARCHIVED_FIX}"
                ))
                .into())
            }
            other => Ok(other?),
        }
    }

    /// The text write. Refuses a value over 1024 bytes before any request.
    fn set_text(
        &self,
        store: &dyn BoardStore,
        item_id: &ItemId,
        field: Field,
        value: &str,
    ) -> CbResult<()> {
        check_text_field(field.name(), value)?;
        let f = self.field(field)?;
        self.cell(store, item_id, field, &f.id, CellValue::Text(value))
    }

    /// Add an issue to the project. Idempotent: an issue that is on the board returns its
    /// existing item id. Returns the item id.
    pub fn add_issue_item(&self, store: &dyn BoardStore, issue_node_id: &str) -> CbResult<ItemId> {
        Ok(store.board_add_issue(&self.project_id, issue_node_id)?)
    }

    /// Clear a field value.
    fn clear_field(&self, store: &dyn BoardStore, item_id: &ItemId, field: Field) -> CbResult<()> {
        let f = self.field(field)?;
        self.cell(store, item_id, field, &f.id, CellValue::Clear)
    }

    /// Set a single-select value by option name. The option must exist.
    fn set_select(
        &self,
        store: &dyn BoardStore,
        item_id: &ItemId,
        field: Field,
        option: &str,
    ) -> CbResult<()> {
        let f = self.field(field)?;
        let oid = f.option_id(option).ok_or_else(|| {
            CbError::refused(
                ids::OPTION_MISSING,
                format!("field {field} has no option '{option}'"),
            )
        })?;
        self.cell(store, item_id, field, &f.id, CellValue::OptionId(oid))
    }

    /// Set a number field. A number field has no options: nothing to keep or resend.
    fn set_number(
        &self,
        store: &dyn BoardStore,
        item_id: &ItemId,
        field: Field,
        value: i64,
    ) -> CbResult<()> {
        let f = self.field(field)?;
        if f.data_type != "NUMBER" {
            return Err(CbError::refused(
                ids::FIELD_TYPE_MISMATCH,
                format!(
                    "field {field} exists as {}, it must be a number",
                    f.data_type
                ),
            ));
        }
        self.cell(store, item_id, field, &f.id, CellValue::Number(value))
    }

    /// Make sure a number field exists. A missing field is created; a field of another type is
    /// refused (`field-type-mismatch`). Returns true if the field was created. Used for the
    /// optional `Order` field.
    pub fn ensure_number_field(&mut self, store: &dyn BoardStore, field: Field) -> CbResult<bool> {
        let name = field.name();
        match self.fields.get(name) {
            None => {
                store.board_add_number_field(&self.project_id, name)?;
                self.reload(store)?;
                Ok(true)
            }
            Some(f) if f.data_type != "NUMBER" => Err(CbError::refused(
                ids::FIELD_TYPE_MISMATCH,
                format!(
                    "field {name} exists as {}, it must be a number",
                    f.data_type
                ),
            )),
            Some(_) => Ok(false),
        }
    }

    /// Read the options of one single-select field from the store (not from the cache).
    pub fn read_options(
        &self,
        store: &dyn BoardStore,
        field: impl FieldName,
    ) -> CbResult<Vec<OptionInfo>> {
        self.read_options_by_name(store, field.board_name())
    }

    /// [`Board::read_options`] by the name on the board (inside the option writer).
    fn read_options_by_name(
        &self,
        store: &dyn BoardStore,
        name: &str,
    ) -> CbResult<Vec<OptionInfo>> {
        let fresh = Board::load(store, &self.owner, self.number)?;
        Ok(fresh.field_by_name(name)?.options.clone())
    }

    /// THE writer of single-select options (spec/board#fields). `desired` must come from
    /// `merge_options` / `plan_options`, which keep every id. After the write it reads the
    /// field back and refuses (exit 2, rule `option-id-lost`) if an earlier id is gone.
    pub fn write_options(
        &mut self,
        store: &dyn BoardStore,
        field: impl FieldName,
        desired: &[DesiredOption],
    ) -> CbResult<Vec<OptionInfo>> {
        self.write_options_inner(store, field.board_name(), desired, &[], &[])
    }

    /// The same writer for `init`, which turns a pristine built-in name into ours: `renames`
    /// (`from`, `to`, the pairs given to `plan_options`) are the only name changes the
    /// read-back accepts.
    pub fn write_options_renaming(
        &mut self,
        store: &dyn BoardStore,
        field: impl FieldName,
        desired: &[DesiredOption],
        renames: &[(&str, &str)],
    ) -> CbResult<Vec<OptionInfo>> {
        self.write_options_inner(store, field.board_name(), desired, &[], renames)
    }

    /// The same writer for `prune`: the ids in `removing` are meant to be gone. Every other
    /// earlier id must be in `desired` before the write and must still be there after it.
    pub fn write_options_removing(
        &mut self,
        store: &dyn BoardStore,
        field: impl FieldName,
        desired: &[DesiredOption],
        removing: &[String],
    ) -> CbResult<Vec<OptionInfo>> {
        self.write_options_inner(store, field.board_name(), desired, removing, &[])
    }

    /// The one write behind the three public writers. A kept id keeps its name unless
    /// `renames` plans the change.
    fn write_options_inner(
        &mut self,
        store: &dyn BoardStore,
        field: &str,
        desired: &[DesiredOption],
        removing: &[String],
        renames: &[(&str, &str)],
    ) -> CbResult<Vec<OptionInfo>> {
        // The write replaces the whole list, so an option that a concurrent writer added after
        // the caller planned would be deleted. Read the list right before the write, carry what
        // is new, and check the read-back against that list. One retry if the write was still
        // overtaken; then a refusal (`option-lost-concurrently`). The window that is left is the
        // round trip between the read and the write (spec/board#fields).
        let mut desired = desired.to_vec();
        for attempt in 0..2 {
            let fresh = Board::load(store, &self.owner, self.number)?;
            let f = fresh.field_by_name(field)?.clone();
            let before = f.entries();
            desired = rebase_on_fresh(&desired, &before, removing);
            let expected: Vec<OptionEntry> = before
                .iter()
                .filter(|o| !removing.contains(&o.id))
                .cloned()
                .collect();
            // A caller that built `desired` without the current ids is refused before the write.
            verify_ids_kept(
                &expected,
                &desired
                    .iter()
                    .filter_map(|d| {
                        d.id.as_ref().map(|id| OptionEntry {
                            id: id.clone(),
                            name: d.name.clone(),
                        })
                    })
                    .collect::<Vec<_>>(),
            )?;
            // GitHub refuses more than 100 options with a raw GraphQL error: refuse first, by name.
            check_option_limit(field, desired.len())?;
            let inputs: Vec<OptionInput> = desired
                .iter()
                .map(|d| OptionInput {
                    id: d.id.clone(),
                    name: d.name.clone(),
                })
                .collect();
            store.board_set_options(&f, &inputs)?;
            // Read back from the server and check that every earlier id survived.
            let after = self.read_options_by_name(store, field)?;
            let after_entries: Vec<OptionEntry> = after
                .iter()
                .map(|o| OptionEntry {
                    id: o.id.clone(),
                    name: o.name.clone(),
                })
                .collect();
            verify_ids_kept_except(&before, &after_entries, removing, renames)?;
            let lost = names_missing_after(&desired, &after_entries);
            if !lost.is_empty() {
                if attempt == 0 {
                    continue;
                }
                return Err(CbError::refused(
                    ids::OPTION_LOST_CONCURRENTLY,
                    format!(
                        "another writer changed the options of {field} at the same time and the options {} are not there after the write; run the command again",
                        lost.join(", ")
                    ),
                ));
            }
            if let Some(fi) = self.fields.get_mut(field) {
                fi.options = after.clone();
            }
            return Ok(after);
        }
        Err(CbError::config("option write: no attempt ran"))
    }
}

/// A value of the type of the field (`Clear` fits every field). The other case is a bug of the
/// caller: an internal error, and the request is not sent, so a text mutation never reaches a
/// single-select field.
fn value_fits(field: Field, value: FieldValue<'_>) -> CbResult<()> {
    let fits = matches!(
        (field.kind(), value),
        (FieldType::Text, FieldValue::Text(_))
            | (FieldType::SingleSelect, FieldValue::Option(_))
            | (FieldType::Number, FieldValue::Number(_))
            | (_, FieldValue::Clear)
    );
    if fits {
        Ok(())
    } else {
        Err(CbError::config(format!(
            "internal error: the field {field} ({:?}) gets a value of another type; nothing was sent",
            field.kind()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The board of one `projectV2` answer.
    fn board_of(p: &Value, owner: &str, kind: OwnerKind) -> CbResult<Board> {
        Ok(Board::from_schema(
            crate::github::board::parse_schema(p, kind)?,
            owner,
        ))
    }

    fn project_json() -> Value {
        json!({
            "id": "PVT_x", "number": 15, "title": "t", "url": "https://x", "public": false,
            "fields": {"nodes": [
                {"__typename": "ProjectV2Field", "id": "F1", "name": "Gate", "dataType": "TEXT"},
                {"__typename": "ProjectV2SingleSelectField", "id": "F2", "name": "Kind", "dataType": "SINGLE_SELECT",
                 "options": [{"id": "o1", "name": "Work", "color": "BLUE", "description": ""},
                             {"id": "o2", "name": "Agent", "color": "GREEN", "description": "d"}]},
                {}
            ]}
        })
    }

    #[test]
    fn a_value_of_another_type_is_an_internal_error_in_every_build() {
        assert!(value_fits(Field::Gate, FieldValue::Text("x")).is_ok());
        assert!(value_fits(Field::Kind, FieldValue::Option("o1")).is_ok());
        assert!(value_fits(Field::Order, FieldValue::Number(1)).is_ok());
        for f in Field::ALL {
            assert!(value_fits(f, FieldValue::Clear).is_ok(), "{f}");
        }
        let e = value_fits(Field::Kind, FieldValue::Text("Work")).unwrap_err();
        assert!(
            e.to_string().contains(
                "internal error: the field Kind (SingleSelect) gets a value of another type"
            ),
            "{e}"
        );
        assert!(value_fits(Field::Gate, FieldValue::Option("o1")).is_err());
        assert!(value_fits(Field::Order, FieldValue::Text("1")).is_err());
    }

    #[test]
    fn parses_fields_and_options() {
        let b = board_of(&project_json(), "example-org", OwnerKind::Org).unwrap();
        assert_eq!(b.number, 15);
        assert_eq!(b.fields.len(), 2);
        assert_eq!(b.field(Field::Kind).unwrap().option_id("Agent"), Some("o2"));
        assert_eq!(b.field(Field::Kind).unwrap().option_id("Nope"), None);
        assert_eq!(b.field(Field::Gate).unwrap().data_type, "TEXT");
    }

    #[test]
    fn a_missing_field_is_a_config_error_that_names_init() {
        let b = board_of(&project_json(), "example-org", OwnerKind::Org).unwrap();
        let e = b.field(Field::Cursor).unwrap_err();
        assert_eq!(e.exit(), crate::exit::Exit::Config);
        assert!(e.to_string().contains("init"));
        assert!(board_of(&json!({"id": "x"}), "o", OwnerKind::Org).is_err());
    }
}
