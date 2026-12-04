//! The id of an item on the board: the agent row of an agent, the row of a ticket.
//!
//! The host gives it as text (a node id such as `PVTI_...`). The type keeps an item id apart
//! from the other ids of the board (the project, a field, an option) and from free text. It is
//! stored as plain text: in the agent config, in the join body (`item=<id>`) and in the keys of
//! the state file, so earlier files read back unchanged.

use serde::{Deserialize, Serialize};

/// The id of one item on the board. Two ids are equal when their text is equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ItemId(String);

impl ItemId {
    /// The text of the id, as the host gave it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ItemId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for ItemId {
    fn from(s: String) -> Self {
        ItemId(s)
    }
}

impl From<&str> for ItemId {
    fn from(s: &str) -> Self {
        ItemId(s.to_string())
    }
}

impl AsRef<str> for ItemId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for ItemId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for ItemId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for ItemId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

#[cfg(test)]
mod tests {
    use super::ItemId;

    #[test]
    fn an_item_id_is_its_text_in_and_out() {
        let id = ItemId::from("PVTI_x");
        assert_eq!(id.as_str(), "PVTI_x");
        assert_eq!(id.to_string(), "PVTI_x");
        assert!(id == "PVTI_x");
        assert!(id != "PVTI_y");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"PVTI_x\"");
        assert_eq!(serde_json::from_str::<ItemId>("\"PVTI_x\"").unwrap(), id);
        // the text is kept as given: no letter case rule
        assert_ne!(ItemId::from("pvti_x"), id);
    }
}
