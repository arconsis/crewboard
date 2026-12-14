//! The board on GitHub (a Project v2): [`BoardStore`] for the client. The GraphQL documents, the
//! parsers of their answers and the read of the workflows of the project are here.

use super::{BackendError, Client};
use crate::backend::board::{
    BoardSchema, BoardStore, CellValue, Draft, FieldInfo, IssueBody, ItemId, ItemSnapshot,
    ListedValue, Missing, OptionInfo, OptionInput, OwnerInfo, OwnerKind, StatusUpdate, Workflow,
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

fn parse_fields(v: &Value) -> Result<BTreeMap<String, FieldInfo>, BackendError> {
    let nodes = v
        .pointer("/fields/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| BackendError::Shape("project has no fields.nodes".into()))?;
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
pub(crate) fn parse_schema(p: &Value, kind: OwnerKind) -> Result<BoardSchema, BackendError> {
    let s = |k: &str| {
        p.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| BackendError::Shape(format!("project `{k}` missing")))
    };
    Ok(BoardSchema {
        project_id: s("id")?,
        number: p
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| BackendError::Shape("project `number` missing".into()))?,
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
fn parse_item_node(v: &Value) -> Result<Option<ItemSnapshot>, BackendError> {
    if v.is_null() {
        return Ok(None);
    }
    let shape = |m: &str| BackendError::Shape(format!("item: {m}"));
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
        archived: v
            .get("isArchived")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        id: ItemId::from(s("id")?),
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
fn read_items(client: &Client, ids: &[ItemId]) -> Result<Vec<Option<ItemSnapshot>>, BackendError> {
    let q =
        format!("query($ids:[ID!]!){{nodes(ids:$ids){{... on ProjectV2Item{{{ITEM_FRAGMENT}}}}}}}");
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(100) {
        let d = client.graphql(&q, json!({"ids": chunk}))?;
        let nodes = d
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| BackendError::Shape("nodes(ids:) did not return a list".into()))?;
        if nodes.len() != chunk.len() {
            return Err(BackendError::Shape(format!(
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
    ids: &[ItemId],
) -> Result<Vec<Option<ItemSnapshot>>, BackendError> {
    let read = read_items(client, ids);
    let Err(BackendError::GraphQl(message)) = &read else {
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

/// The most pages one item listing of the board follows (100 items each, so 10000 items).
const ITEM_LIST_MAX_PAGES: usize = 100;

/// The error of a board with more items than one item listing follows. The `items` connection
/// of GitHub leaves out archived items when the query names no `archivedStates` (GraphQL
/// reference, `ProjectV2.items`), and no query here names it: so archiving makes the list
/// shorter.
fn item_list_too_long() -> BackendError {
    BackendError::PageLimit(format!(
        "items of the board: more than {ITEM_LIST_MAX_PAGES} pages ({} items), and one item listing stops there. The listing leaves out archived items: on the board, archive the items of tickets that ended (merged or closed), then run the command again",
        ITEM_LIST_MAX_PAGES * 100
    ))
}

/// Page through the project items with `query` (cursor in `$after`, 100 per page) and hand
/// the `nodes` of each page to `each`. `extra` holds the other variables of the query. A board
/// with more than [`ITEM_LIST_MAX_PAGES`] pages is an error, never a cut list.
fn each_item_page(
    client: &Client,
    project_id: &str,
    query: &str,
    extra: Value,
    each: impl FnMut(&[Value]),
) -> Result<(), BackendError> {
    item_pages(&|vars| client.graphql(query, vars), project_id, extra, each)
}

/// [`each_item_page`] over `get`, which sends the query with the variables it is given.
fn item_pages(
    get: &dyn Fn(Value) -> Result<Value, BackendError>,
    project_id: &str,
    extra: Value,
    mut each: impl FnMut(&[Value]),
) -> Result<(), BackendError> {
    let mut after = Value::Null;
    for _ in 0..ITEM_LIST_MAX_PAGES {
        let mut vars = json!({"p": project_id, "after": after});
        if let (Some(v), Some(x)) = (vars.as_object_mut(), extra.as_object()) {
            v.extend(x.iter().map(|(k, val)| (k.clone(), val.clone())));
        }
        let d = get(vars)?;
        let items = d
            .pointer("/node/items")
            .ok_or_else(|| BackendError::Shape("project has no items".into()))?;
        each(
            items
                .get("nodes")
                .and_then(Value::as_array)
                .ok_or_else(|| BackendError::Shape("items has no nodes".into()))?,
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
    Err(item_list_too_long())
}

/// The option list of an `updateProjectV2Field` call. GitHub replaces the whole list, and an
/// option sent without its id gets a new id, which empties that value on every item. So
/// every option that has an id is sent WITH its id, its color and its description.
fn options_payload(f: &FieldInfo, desired: &[OptionInput]) -> Vec<Value> {
    desired
        .iter()
        .map(|d| {
            let known = d
                .id
                .as_ref()
                .and_then(|id| f.options.iter().find(|o| &o.id == id));
            let mut o = json!({
                "name": d.name,
                "color": known.map_or_else(|| default_color(&d.name).to_string(), |k| k.color.clone()),
                "description": known.map(|k| k.description.clone()).unwrap_or_default(),
            });
            if let Some(id) = &d.id {
                o["id"] = json!(id);
            }
            o
        })
        .collect()
}

/// Colors for the options we create. Others are gray.
pub fn default_color(name: &str) -> &'static str {
    match name {
        "Work" | "Ready" | "requested" => "BLUE",
        "Agent" | "Done" | "active" => "GREEN",
        "Backlog" | "left" => "GRAY",
        "In Progress" | "approved" | "paused" => "YELLOW",
        "Review" | "Dev" => "PURPLE",
        "Blocked" | "draining" => "RED",
        "Coordinator" => "ORANGE",
        _ => "GRAY",
    }
}

/// The workflows in a `workflows(first:30){nodes{id number name enabled}}` answer.
fn parse_workflows(v: &Value) -> Result<Vec<Workflow>, BackendError> {
    let nodes = v
        .pointer("/workflows/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| BackendError::Shape("project has no workflows.nodes".into()))?;
    Ok(nodes
        .iter()
        .filter_map(|n| {
            Some(Workflow {
                id: n.get("id")?.as_str()?.to_string(),
                name: n.get("name")?.as_str()?.to_string(),
                enabled: n.get("enabled")?.as_bool()?,
            })
        })
        .collect())
}

/// The actor of the last `project_v2_item_status_changed` event of a timeline. `None`: the
/// timeline has no such event.
fn last_status_actor(timeline: &[Value]) -> Option<String> {
    timeline
        .iter()
        .rev()
        .find(|e| e.get("event").and_then(Value::as_str) == Some("project_v2_item_status_changed"))
        .and_then(|e| e.pointer("/actor/login").and_then(Value::as_str))
        .map(str::to_string)
}

/// The id at `pointer` of the answer of a mutation, or a shape error that names `what`.
fn id_at(d: &Value, pointer: &str, what: &str) -> Result<String, BackendError> {
    d.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| BackendError::Shape(what.into()))
}

impl BoardStore for Client {
    fn board_owner(&self, login: &str) -> Result<OwnerInfo, BackendError> {
        let u = super::api::users::get(self, login)?;
        let kind = match u.kind.as_deref() {
            Some("Organization") => OwnerKind::Org,
            Some("User") => OwnerKind::User,
            other => {
                return Err(BackendError::Shape(format!(
                    "owner type {other:?} of {login}"
                )));
            }
        };
        let node_id = u
            .node_id
            .ok_or_else(|| BackendError::Shape("owner has no node_id".into()))?;
        Ok(OwnerInfo { kind, node_id })
    }

    fn board_schema(&self, owner: &str, number: u64) -> Result<Option<BoardSchema>, BackendError> {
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
        ids: &[ItemId],
        missing: Missing,
    ) -> Result<Vec<Option<ItemSnapshot>>, BackendError> {
        match missing {
            Missing::AsAnswered => read_items(self, ids),
            Missing::IsNone => read_items_tolerant(self, ids),
        }
    }

    fn board_issue_bodies(&self, ids: &[ItemId]) -> Result<Vec<Option<IssueBody>>, BackendError> {
        const Q: &str = "query($ids:[ID!]!){nodes(ids:$ids){... on ProjectV2Item{id content{... on Issue{state body}}}}}";
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(100) {
            let d = self.graphql(Q, json!({"ids": chunk}))?;
            let nodes = d
                .get("nodes")
                .and_then(Value::as_array)
                .filter(|n| n.len() == chunk.len())
                .ok_or_else(|| {
                    BackendError::Shape("nodes(ids:) did not return one entry per id".into())
                })?;
            out.extend(nodes.iter().map(issue_body_of));
        }
        Ok(out)
    }

    fn board_item_ids(&self, project_id: &str) -> Result<Vec<ItemId>, BackendError> {
        let q = "query($p:ID!,$after:String){node(id:$p){... on ProjectV2{items(first:100,after:$after){pageInfo{hasNextPage endCursor} nodes{id}}}}}";
        let mut ids = Vec::new();
        each_item_page(self, project_id, q, json!({}), |nodes| {
            ids.extend(
                nodes
                    .iter()
                    .filter_map(|n| n.get("id").and_then(Value::as_str))
                    .map(ItemId::from),
            );
        })?;
        Ok(ids)
    }

    /// `items.totalCount` counts archived items too (seen on GitHub, 2026-12). An answer
    /// without the count is an error: a caller must not take it for an empty board.
    fn board_items_total(&self, project_id: &str) -> Result<u64, BackendError> {
        self.graphql(
            "query($p:ID!){node(id:$p){... on ProjectV2{items(first:1){totalCount}}}}",
            json!({"p": project_id}),
        )?
        .pointer("/node/items/totalCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| BackendError::Shape("the project has no items.totalCount".into()))
    }

    fn board_select_values(
        &self,
        project_id: &str,
        field: &str,
    ) -> Result<Vec<ListedValue>, BackendError> {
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
                    item_id: ItemId::from(id),
                    option_id: s("optionId"),
                    name: s("name"),
                });
            }
        })?;
        Ok(out)
    }

    fn board_draft(&self, item_id: &ItemId) -> Result<Option<Draft>, BackendError> {
        let d = self.graphql(
            "query($i:ID!){node(id:$i){... on ProjectV2Item{content{__typename ... on DraftIssue{id body}}}}}",
            json!({"i": item_id}),
        )?;
        let c = d
            .pointer("/node/content")
            .ok_or_else(|| BackendError::Shape(format!("item {item_id} has no content")))?;
        if c.get("__typename").and_then(Value::as_str) != Some("DraftIssue") {
            return Ok(None);
        }
        let id = c
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| BackendError::Shape("draft issue has no id".into()))?;
        Ok(Some(Draft {
            id: id.to_string(),
            body: c
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        }))
    }

    fn board_write(
        &self,
        project_id: &str,
        item_id: &ItemId,
        field_id: &str,
        value: CellValue<'_>,
    ) -> Result<(), BackendError> {
        match value {
            CellValue::Text(t) => self.graphql(
                "mutation($p:ID!,$i:ID!,$f:ID!,$t:String!){updateProjectV2ItemFieldValue(input:{projectId:$p,itemId:$i,fieldId:$f,value:{text:$t}}){projectV2Item{id}}}",
                json!({"p": project_id, "i": item_id, "f": field_id, "t": t}),
            )?,
            CellValue::OptionId(o) => self.graphql(
                "mutation($p:ID!,$i:ID!,$f:ID!,$o:String!){updateProjectV2ItemFieldValue(input:{projectId:$p,itemId:$i,fieldId:$f,value:{singleSelectOptionId:$o}}){projectV2Item{id}}}",
                json!({"p": project_id, "i": item_id, "f": field_id, "o": o}),
            )?,
            CellValue::Number(n) => self.graphql(
                "mutation($p:ID!,$i:ID!,$f:ID!,$n:Float!){updateProjectV2ItemFieldValue(input:{projectId:$p,itemId:$i,fieldId:$f,value:{number:$n}}){projectV2Item{id}}}",
                json!({"p": project_id, "i": item_id, "f": field_id, "n": n as f64}),
            )?,
            CellValue::Clear => self.graphql(
                "mutation($p:ID!,$i:ID!,$f:ID!){clearProjectV2ItemFieldValue(input:{projectId:$p,itemId:$i,fieldId:$f}){projectV2Item{id}}}",
                json!({"p": project_id, "i": item_id, "f": field_id}),
            )?,
        };
        Ok(())
    }

    fn board_add_issue(&self, project_id: &str, content_id: &str) -> Result<ItemId, BackendError> {
        let d = self.graphql(
            "mutation($p:ID!,$c:ID!){addProjectV2ItemById(input:{projectId:$p,contentId:$c}){item{id}}}",
            json!({"p": project_id, "c": content_id}),
        )?;
        id_at(
            &d,
            "/addProjectV2ItemById/item/id",
            "addProjectV2ItemById returned no item id",
        )
        .map(ItemId::from)
    }

    fn board_add_draft(
        &self,
        project_id: &str,
        title: &str,
        body: &str,
    ) -> Result<ItemId, BackendError> {
        let d = self.graphql(
            "mutation($p:ID!,$t:String!,$b:String!){addProjectV2DraftIssue(input:{projectId:$p,title:$t,body:$b}){projectItem{id}}}",
            json!({"p": project_id, "t": title, "b": body}),
        )?;
        id_at(
            &d,
            "/addProjectV2DraftIssue/projectItem/id",
            "addProjectV2DraftIssue returned no item id",
        )
        .map(ItemId::from)
    }

    fn board_set_draft_body(&self, draft_id: &str, body: &str) -> Result<(), BackendError> {
        let d = self.graphql(
            "mutation($d:ID!,$b:String!){updateProjectV2DraftIssue(input:{draftIssueId:$d,body:$b}){draftIssue{id}}}",
            json!({"d": draft_id, "b": body}),
        )?;
        id_at(
            &d,
            "/updateProjectV2DraftIssue/draftIssue/id",
            "updateProjectV2DraftIssue returned no draft issue",
        )
        .map(|_| ())
    }

    fn board_add_number_field(&self, project_id: &str, name: &str) -> Result<(), BackendError> {
        self.graphql(
            "mutation($p:ID!,$n:String!){createProjectV2Field(input:{projectId:$p,dataType:NUMBER,name:$n}){projectV2Field{... on ProjectV2Field{id}}}}",
            json!({"p": project_id, "n": name}),
        )?;
        Ok(())
    }

    fn board_set_options(
        &self,
        field: &FieldInfo,
        desired: &[OptionInput],
    ) -> Result<(), BackendError> {
        let inputs = options_payload(field, desired);
        self.graphql(
            "mutation($f:ID!,$o:[ProjectV2SingleSelectFieldOptionInput!]!){updateProjectV2Field(input:{fieldId:$f,singleSelectOptions:$o}){projectV2Field{... on ProjectV2SingleSelectField{id}}}}",
            json!({"f": field.id, "o": inputs}),
        )?;
        Ok(())
    }

    fn board_workflows(
        &self,
        owner: &str,
        kind: &OwnerKind,
        number: u64,
    ) -> Result<Vec<Workflow>, BackendError> {
        let root = graphql_root(kind);
        let q = format!(
            "query($l:String!,$n:Int!){{{root}(login:$l){{projectV2(number:$n){{workflows(first:30){{nodes{{id number name enabled}}}}}}}}}}"
        );
        let d = self.graphql(&q, json!({"l": owner, "n": number}))?;
        let p = d
            .pointer(&format!("/{root}/projectV2"))
            .filter(|p| p.is_object())
            .ok_or_else(|| {
                BackendError::Shape("project not found in the workflows answer".into())
            })?;
        parse_workflows(p)
    }

    fn board_delete_workflow(&self, workflow_id: &str) -> Result<(), BackendError> {
        self.graphql(
            "mutation($w:ID!){deleteProjectV2Workflow(input:{workflowId:$w}){deletedWorkflowId}}",
            json!({"w": workflow_id}),
        )?;
        Ok(())
    }

    fn board_last_status_actor(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Option<String>, BackendError> {
        let t = super::api::issues::timeline(self, repo, issue)?;
        if t.truncated {
            return Ok(None);
        }
        Ok(last_status_actor(&t.items))
    }

    fn board_add_status_update(
        &self,
        project_id: &str,
        status: &str,
        body: &str,
    ) -> Result<String, BackendError> {
        let d = self.graphql(
            "mutation($p:ID!,$s:ProjectV2StatusUpdateStatus!,$b:String!){createProjectV2StatusUpdate(input:{projectId:$p,status:$s,body:$b}){statusUpdate{id status body createdAt}}}",
            json!({"p": project_id, "s": status, "b": body}),
        )?;
        id_at(
            &d,
            "/createProjectV2StatusUpdate/statusUpdate/id",
            "createProjectV2StatusUpdate returned no id",
        )
    }

    fn board_newest_status_update(
        &self,
        project_id: &str,
    ) -> Result<Option<StatusUpdate>, BackendError> {
        let r = self.graphql(
            "query($p:ID!){node(id:$p){... on ProjectV2{statusUpdates(first:1,orderBy:{field:CREATED_AT,direction:DESC}){nodes{id status body createdAt}}}}}",
            json!({"p": project_id}),
        )?;
        let text = |node: &Value, k: &str| {
            node.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        Ok(r.pointer("/node/statusUpdates/nodes/0")
            .map(|node| StatusUpdate {
                id: text(node, "id"),
                body: text(node, "body"),
                created_at: text(node, "createdAt"),
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::fields::Field;

    #[test]
    fn the_graphql_roots_differ_for_org_and_user() {
        assert_eq!(graphql_root(&OwnerKind::Org), "organization");
        assert_eq!(graphql_root(&OwnerKind::User), "user");
    }

    /// An item listing of `pages` pages of one item each: what the read gave, the items that
    /// it handed on, and the requests.
    fn listing(pages: usize) -> (Result<(), BackendError>, usize, usize) {
        let requests = std::cell::Cell::new(0);
        let get = |vars: Value| {
            requests.set(requests.get() + 1);
            assert_eq!(vars["p"], "PVT_x");
            assert_eq!(vars["f"], "Agent");
            let at = vars["after"]
                .as_str()
                .map_or(0, |c| c.parse::<usize>().unwrap());
            Ok(json!({"node": {"items": {
                "pageInfo": {"hasNextPage": at + 1 < pages, "endCursor": (at + 1).to_string()},
                "nodes": [{"id": format!("PVTI_{at}")}],
            }}}))
        };
        let mut seen = 0;
        let r = item_pages(&get, "PVT_x", json!({"f": "Agent"}), |nodes| {
            seen += nodes.len()
        });
        (r, seen, requests.get())
    }

    #[test]
    fn an_item_listing_of_100_pages_is_read_and_a_longer_one_is_a_list_too_long_error() {
        let (r, seen, requests) = listing(ITEM_LIST_MAX_PAGES);
        r.unwrap();
        assert_eq!((seen, requests), (100, 100));

        let (r, _, requests) = listing(ITEM_LIST_MAX_PAGES + 1);
        let e = r.unwrap_err();
        assert!(matches!(e, BackendError::PageLimit(_)), "{e}");
        assert_eq!(
            e.to_string(),
            "list too long: items of the board: more than 100 pages (10000 items), and one item listing stops there. The listing leaves out archived items: on the board, archive the items of tickets that ended (merged or closed), then run the command again"
        );
        // the read stops at the bound
        assert_eq!(requests, 100);
    }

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
        // the archived state of the board comes with the item
        assert!(!it.archived);
        let mut archived = node();
        archived["isArchived"] = json!(true);
        assert!(parse_item_node(&archived).unwrap().unwrap().archived);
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
    fn colors_are_known_for_our_names() {
        assert_eq!(default_color("Blocked"), "RED");
        assert_eq!(default_color("claude@host-a"), "GRAY");
    }

    #[test]
    fn the_options_payload_keeps_every_existing_id_color_and_description() {
        let b = parse_schema(&project_json(), OwnerKind::Org).unwrap();
        let f = &b.fields["Kind"];
        let inputs = |d: &[crate::rules::options::DesiredOption]| -> Vec<OptionInput> {
            d.iter()
                .map(|d| OptionInput {
                    id: d.id.clone(),
                    name: d.name.clone(),
                })
                .collect()
        };
        // an add: the complete list, the two old options with their ids, the new one without
        let desired = crate::rules::options::merge_options(
            &f.options
                .iter()
                .map(|o| crate::rules::options::OptionEntry {
                    id: o.id.clone(),
                    name: o.name.clone(),
                })
                .collect::<Vec<_>>(),
            &crate::rules::options::OptionChange::Add { name: "P9".into() },
        )
        .unwrap();
        let p = options_payload(f, &inputs(&desired));
        assert_eq!(p.len(), 3);
        assert_eq!(
            (p[0]["id"].as_str(), p[0]["name"].as_str()),
            (Some("o1"), Some("Work"))
        );
        assert_eq!(
            (p[1]["id"].as_str(), p[1]["color"].as_str()),
            (Some("o2"), Some("GREEN"))
        );
        assert_eq!(p[1]["description"], "d");
        assert!(p[2].get("id").is_none(), "a new option has no id: {}", p[2]);
        // control: a list built without the ids sends no ids (this is what wipes values)
        let bad = vec![OptionInput {
            id: None,
            name: "Work".into(),
        }];
        assert!(options_payload(f, &bad)[0].get("id").is_none());
    }

    #[test]
    fn the_workflows_answer_is_parsed_and_a_wrong_shape_is_an_error() {
        let v = json!({"workflows": {"nodes": [
            {"id": "W1", "number": 1, "name": "Item closed", "enabled": true},
            {"id": "W2", "number": 2, "name": "Item reopened", "enabled": false},
        ]}});
        let got = parse_workflows(&v).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].id.as_str(), got[0].name.as_str()),
            ("W1", "Item closed")
        );
        assert!(got[0].enabled && !got[1].enabled);
        assert!(parse_workflows(&json!({"workflows": null})).is_err());
    }

    #[test]
    fn the_last_status_change_names_the_actor() {
        let t = [
            json!({"event": "project_v2_item_status_changed", "actor": {"login": "crew-account"}}),
            json!({"event": "commented", "actor": {"login": "someone"}}),
            json!({"event": "project_v2_item_status_changed", "actor": {"login": "github-project-automation[bot]"}}),
            json!({"event": "labeled", "actor": {"login": "crew-account"}}),
        ];
        assert_eq!(
            last_status_actor(&t).as_deref(),
            Some("github-project-automation[bot]")
        );
        assert_eq!(last_status_actor(&[json!({"event": "commented"})]), None);
        assert_eq!(last_status_actor(&[]), None);
    }
}
