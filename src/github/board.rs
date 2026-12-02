//! The board on GitHub (a Project v2): [`BoardStore`] for the client. The GraphQL documents of
//! the reads and the parsers of their answers are here.

use super::{Client, GhError};
use crate::backend::board::{
    BoardSchema, BoardStore, Draft, FieldInfo, IssueBody, ItemSnapshot, ListedValue, Missing,
    OptionInfo, OwnerInfo, OwnerKind,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PROJECT_FIELDS: &str = "id number title url public fields(first:50){nodes{__typename \
... on ProjectV2FieldCommon{id name dataType} \
... on ProjectV2SingleSelectField{options{id name color description}}}}";

/// GraphQL selection for one item (used by `nodes(ids:)` and by listings).
const ITEM_FRAGMENT: &str = "id updatedAt type isArchived project{number} content{... on Issue{state}} \
fieldValues(first:30){nodes{__typename \
... on ProjectV2ItemFieldTextValue{text field{... on ProjectV2FieldCommon{name}}} \
... on ProjectV2ItemFieldSingleSelectValue{name field{... on ProjectV2FieldCommon{name}}} \
... on ProjectV2ItemFieldNumberValue{number field{... on ProjectV2FieldCommon{name}}}}}";

/// The GraphQL root field of the owner: `organization` or `user`.
pub fn graphql_root(kind: &OwnerKind) -> &'static str {
    match kind {
        OwnerKind::Org => "organization",
        OwnerKind::User => "user",
    }
}

fn parse_fields(v: &Value) -> Result<BTreeMap<String, FieldInfo>, GhError> {
    let nodes = v
        .pointer("/fields/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| GhError::Shape("project has no fields.nodes".into()))?;
    let mut out = BTreeMap::new();
    for n in nodes {
        let (Some(id), Some(name)) = (
            n.get("id").and_then(Value::as_str),
            n.get("name").and_then(Value::as_str),
        ) else {
            continue; // a field type we do not read
        };
        let options = n
            .get("options")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|o| {
                        Some(OptionInfo {
                            id: o.get("id")?.as_str()?.to_string(),
                            name: o.get("name")?.as_str()?.to_string(),
                            color: o.get("color")?.as_str()?.to_string(),
                            description: o
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.insert(
            name.to_string(),
            FieldInfo {
                id: id.to_string(),
                name: name.to_string(),
                data_type: n
                    .get("dataType")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                options,
            },
        );
    }
    Ok(out)
}

/// The board of one `projectV2` object of an answer.
pub(crate) fn parse_schema(p: &Value, kind: OwnerKind) -> Result<BoardSchema, GhError> {
    let s = |k: &str| {
        p.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| GhError::Shape(format!("project `{k}` missing")))
    };
    Ok(BoardSchema {
        project_id: s("id")?,
        number: p
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| GhError::Shape("project `number` missing".into()))?,
        title: s("title")?,
        url: s("url")?,
        public: p.get("public").and_then(Value::as_bool).unwrap_or(false),
        owner_kind: kind,
        fields: parse_fields(p)?,
    })
}

/// One node of the issue bodies: `None` for a null node or one without an issue.
fn issue_body_of(n: &Value) -> Option<IssueBody> {
    let c = n.get("content")?;
    Some(IssueBody {
        open: c.get("state")?.as_str()? == "OPEN",
        body: c.get("body")?.as_str()?.to_string(),
    })
}

/// A number field value as text: a whole number has no decimal point (`3`, not `3.0`).
fn number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Parse one element of a `nodes(ids:)` answer. `null` (unknown id) is `Ok(None)`.
fn parse_item_node(v: &Value) -> Result<Option<ItemSnapshot>, GhError> {
    if v.is_null() {
        return Ok(None);
    }
    let shape = |m: &str| GhError::Shape(format!("item: {m}"));
    let s = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| shape(&format!("`{k}` missing")))
    };
    let mut fields = BTreeMap::new();
    let nodes = v
        .pointer("/fieldValues/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| shape("`fieldValues.nodes` missing"))?;
    for n in nodes {
        // Value types we do not read (dates, numbers, ...) come back as `{}`.
        let Some(name) = n.pointer("/field/name").and_then(Value::as_str) else {
            continue;
        };
        let val = n
            .get("text")
            .and_then(Value::as_str)
            .or_else(|| n.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .or_else(|| n.get("number").and_then(Value::as_f64).map(number_text));
        if let Some(val) = val {
            fields.insert(name.to_string(), val);
        }
    }
    Ok(Some(ItemSnapshot {
        id: s("id")?,
        updated_at: s("updatedAt")?,
        item_type: s("type")?,
        project_number: v.pointer("/project/number").and_then(Value::as_u64),
        issue_state: v
            .pointer("/content/state")
            .and_then(Value::as_str)
            .map(str::to_string),
        fields,
    }))
}

/// Items by id, in one request for each 100 ids.
fn read_items(client: &Client, ids: &[String]) -> Result<Vec<Option<ItemSnapshot>>, GhError> {
    let q =
        format!("query($ids:[ID!]!){{nodes(ids:$ids){{... on ProjectV2Item{{{ITEM_FRAGMENT}}}}}}}");
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(100) {
        let d = client.graphql(&q, json!({"ids": chunk}))?;
        let nodes = d
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| GhError::Shape("nodes(ids:) did not return a list".into()))?;
        if nodes.len() != chunk.len() {
            return Err(GhError::Shape(format!(
                "nodes(ids:) returned {} entries for {} ids",
                nodes.len(),
                chunk.len()
            )));
        }
        for n in nodes {
            // An id of another object type returns `{}`: treat it as unknown.
            out.push(if n.as_object().is_some_and(|o| o.is_empty()) {
                None
            } else {
                parse_item_node(n)?
            });
        }
    }
    Ok(out)
}

/// Read items by id, with `None` for deleted items as well as null nodes.
/// Only an exact node-resolution error for the requested id counts as a missing item.
fn read_items_tolerant(
    client: &Client,
    ids: &[String],
) -> Result<Vec<Option<ItemSnapshot>>, GhError> {
    let read = read_items(client, ids);
    let Err(GhError::GraphQl(message)) = &read else {
        return read;
    };
    const PREFIX: &str = "Could not resolve to a node with the global id of '";
    if !message.starts_with(PREFIX)
        || message.split("; ").any(|part| {
            !part.starts_with(PREFIX)
                && part
                    .strip_prefix("and ")
                    .and_then(|s| s.strip_suffix(" more"))
                    .and_then(|s| s.parse::<usize>().ok())
                    .is_none()
        })
    {
        return read;
    }
    if ids.len() == 1 {
        let expected = format!("{PREFIX}{}'", ids[0]);
        return if message.trim_end_matches('.') == expected {
            Ok(vec![None])
        } else {
            read
        };
    }
    // Split failed batches only. Single-id reads also avoid the client's error-message cap.
    let middle = ids.len() / 2;
    let mut left = read_items_tolerant(client, &ids[..middle])?;
    left.extend(read_items_tolerant(client, &ids[middle..])?);
    Ok(left)
}

/// Page through the project items with `query` (cursor in `$after`, 100 per page) and hand
/// the `nodes` of each page to `each`. `extra` holds the other variables of the query.
fn each_item_page(
    client: &Client,
    project_id: &str,
    query: &str,
    extra: Value,
    mut each: impl FnMut(&[Value]),
) -> Result<(), GhError> {
    let mut after = Value::Null;
    for _ in 0..100 {
        let mut vars = json!({"p": project_id, "after": after});
        if let (Some(v), Some(x)) = (vars.as_object_mut(), extra.as_object()) {
            v.extend(x.iter().map(|(k, val)| (k.clone(), val.clone())));
        }
        let d = client.graphql(query, vars)?;
        let items = d
            .pointer("/node/items")
            .ok_or_else(|| GhError::Shape("project has no items".into()))?;
        each(
            items
                .get("nodes")
                .and_then(Value::as_array)
                .ok_or_else(|| GhError::Shape("items has no nodes".into()))?,
        );
        if items
            .pointer("/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            != Some(true)
        {
            return Ok(());
        }
        after = items
            .pointer("/pageInfo/endCursor")
            .cloned()
            .unwrap_or(Value::Null);
    }
    Err(GhError::Shape(
        "item listing has more than 10,000 items".into(),
    ))
}

impl BoardStore for Client {
    fn board_owner(&self, login: &str) -> Result<OwnerInfo, GhError> {
        let u = super::api::users::get(self, login)?;
        let kind = match u.kind.as_deref() {
            Some("Organization") => OwnerKind::Org,
            Some("User") => OwnerKind::User,
            other => {
                return Err(GhError::Shape(format!("owner type {other:?} of {login}")));
            }
        };
        let node_id = u
            .node_id
            .ok_or_else(|| GhError::Shape("owner has no node_id".into()))?;
        Ok(OwnerInfo { kind, node_id })
    }

    fn board_schema(&self, owner: &str, number: u64) -> Result<Option<BoardSchema>, GhError> {
        let kind = self.board_owner(owner)?.kind;
        let root = graphql_root(&kind);
        let q = format!(
            "query($l:String!,$n:Int!){{{root}(login:$l){{projectV2(number:$n){{{PROJECT_FIELDS}}}}}}}"
        );
        let d = self.graphql(&q, json!({"l": owner, "n": number}))?;
        let Some(p) = d
            .pointer(&format!("/{root}/projectV2"))
            .filter(|p| p.is_object())
        else {
            return Ok(None);
        };
        parse_schema(p, kind).map(Some)
    }

    fn board_items(
        &self,
        ids: &[String],
        missing: Missing,
    ) -> Result<Vec<Option<ItemSnapshot>>, GhError> {
        match missing {
            Missing::AsAnswered => read_items(self, ids),
            Missing::IsNone => read_items_tolerant(self, ids),
        }
    }

    fn board_issue_bodies(&self, ids: &[String]) -> Result<Vec<Option<IssueBody>>, GhError> {
        const Q: &str = "query($ids:[ID!]!){nodes(ids:$ids){... on ProjectV2Item{id content{... on Issue{state body}}}}}";
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(100) {
            let d = self.graphql(Q, json!({"ids": chunk}))?;
            let nodes = d
                .get("nodes")
                .and_then(Value::as_array)
                .filter(|n| n.len() == chunk.len())
                .ok_or_else(|| {
                    GhError::Shape("nodes(ids:) did not return one entry per id".into())
                })?;
            out.extend(nodes.iter().map(issue_body_of));
        }
        Ok(out)
    }

    fn board_item_ids(&self, project_id: &str) -> Result<Vec<String>, GhError> {
        let q = "query($p:ID!,$after:String){node(id:$p){... on ProjectV2{items(first:100,after:$after){pageInfo{hasNextPage endCursor} nodes{id}}}}}";
        let mut ids = Vec::new();
        each_item_page(self, project_id, q, json!({}), |nodes| {
            ids.extend(
                nodes
                    .iter()
                    .filter_map(|n| n.get("id").and_then(Value::as_str))
                    .map(str::to_string),
            );
        })?;
        Ok(ids)
    }

    fn board_select_values(
        &self,
        project_id: &str,
        field: &str,
    ) -> Result<Vec<ListedValue>, GhError> {
        let q = "query($p:ID!,$f:String!,$after:String){node(id:$p){... on ProjectV2{items(first:100,after:$after){pageInfo{hasNextPage endCursor} nodes{id v:fieldValueByName(name:$f){... on ProjectV2ItemFieldSingleSelectValue{name optionId}}}}}}}";
        let mut out = Vec::new();
        each_item_page(self, project_id, q, json!({"f": field}), |nodes| {
            for n in nodes {
                let Some(id) = n.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let s = |k: &str| {
                    n.pointer(&format!("/v/{k}"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                out.push(ListedValue {
                    item_id: id.to_string(),
                    option_id: s("optionId"),
                    name: s("name"),
                });
            }
        })?;
        Ok(out)
    }

    fn board_draft(&self, item_id: &str) -> Result<Option<Draft>, GhError> {
        let d = self.graphql(
            "query($i:ID!){node(id:$i){... on ProjectV2Item{content{__typename ... on DraftIssue{id body}}}}}",
            json!({"i": item_id}),
        )?;
        let c = d
            .pointer("/node/content")
            .ok_or_else(|| GhError::Shape(format!("item {item_id} has no content")))?;
        if c.get("__typename").and_then(Value::as_str) != Some("DraftIssue") {
            return Ok(None);
        }
        let id = c
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| GhError::Shape("draft issue has no id".into()))?;
        Ok(Some(Draft {
            id: id.to_string(),
            body: c
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::fields::Field;

    fn node() -> Value {
        json!({
            "id": "PVTI_x", "updatedAt": "2026-10-15T14:00:00Z", "type": "DRAFT_ISSUE",
            "isArchived": false, "project": {"number": 15},
            "fieldValues": {"nodes": [
                {"__typename": "ProjectV2ItemFieldTextValue", "text": "ssh-ed25519 AAAA x@y", "field": {"name": "Key"}},
                {"__typename": "ProjectV2ItemFieldSingleSelectValue", "name": "requested", "field": {"name": "State"}},
                {}
            ]}
        })
    }

    #[test]
    fn parses_text_and_select_values_and_skips_unknown_types() {
        let it = parse_item_node(&node()).unwrap().unwrap();
        assert_eq!(it.get(Field::Key), Some("ssh-ed25519 AAAA x@y"));
        assert_eq!(it.get(Field::State), Some("requested"));
        assert_eq!(it.get(Field::Role), None);
        assert_eq!(it.project_number, Some(15));
        assert_eq!(it.fields.len(), 2);
    }

    #[test]
    fn the_issue_state_comes_from_the_content_and_a_draft_has_none() {
        let mut n = node();
        assert!(!parse_item_node(&n).unwrap().unwrap().issue_closed());
        assert_eq!(parse_item_node(&n).unwrap().unwrap().issue_state, None);
        n["content"] = json!({"state": "CLOSED"});
        assert!(parse_item_node(&n).unwrap().unwrap().issue_closed());
        n["content"] = json!({"state": "OPEN"});
        assert!(!parse_item_node(&n).unwrap().unwrap().issue_closed());
        n["content"] = json!({});
        assert_eq!(parse_item_node(&n).unwrap().unwrap().issue_state, None);
    }

    #[test]
    fn a_number_value_is_read_as_text_without_a_decimal_point() {
        let mut n = node();
        n["fieldValues"]["nodes"].as_array_mut().unwrap().extend([
            json!({"__typename": "ProjectV2ItemFieldNumberValue", "number": 3.0, "field": {"name": "Order"}}),
            json!({"__typename": "ProjectV2ItemFieldNumberValue", "number": 2.5, "field": {"name": "Weight"}}),
        ]);
        let it = parse_item_node(&n).unwrap().unwrap();
        assert_eq!(it.get(Field::Order), Some("3"));
        assert_eq!(it.fields.get("Weight").map(String::as_str), Some("2.5"));
        // control: a number node without a value adds nothing
        let mut n = node();
        n["fieldValues"]["nodes"].as_array_mut().unwrap().push(
            json!({"__typename": "ProjectV2ItemFieldNumberValue", "field": {"name": "Order"}}),
        );
        assert_eq!(
            parse_item_node(&n).unwrap().unwrap().get(Field::Order),
            None
        );
    }

    #[test]
    fn null_node_is_an_unknown_id_and_broken_nodes_are_errors() {
        assert_eq!(parse_item_node(&Value::Null).unwrap(), None);
        let mut n = node();
        n.as_object_mut().unwrap().remove("updatedAt");
        assert!(parse_item_node(&n).is_err());
        let mut n = node();
        n.as_object_mut().unwrap().remove("fieldValues");
        assert!(parse_item_node(&n).is_err());
    }
}
