//! The raw calls that `init` makes to set up the repos of an initiative: the facts of a repo,
//! its labels, the registry issue with its lock and its pin, the permission of the agent
//! account, the views of the project, and the pull request with the first files. The calls
//! decide nothing: `ops::init` says what is missing and what to create, and it checks each
//! repo name (`owner/name`) before it passes it here.

use super::api::{issues, users};
use super::{Client, GhError, is_already_exists, optional};
use crate::backend::board::OwnerKind;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

pub(crate) use super::api::issues::IssueSummary;
pub(crate) use super::api::users::User;

/// What `init` reads of one repo. A field that the answer does not have is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct RepoFacts {
    pub node_id: Option<String>,
    /// `owner/name` as GitHub spells it.
    pub full_name: Option<String>,
    pub default_branch: Option<String>,
    pub private: Option<bool>,
}

fn repo_facts(body: &Value) -> RepoFacts {
    let s = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
    RepoFacts {
        node_id: s("node_id"),
        full_name: s("full_name"),
        default_branch: s("default_branch"),
        private: body.get("private").and_then(Value::as_bool),
    }
}

/// The facts of `repo`.
pub(crate) fn repo(client: &Client, repo: &str) -> Result<RepoFacts, GhError> {
    Ok(repo_facts(&client.get(&format!("repos/{repo}"))?.body))
}

/// Was a label made by this call, or was it there?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    Created,
    Existed,
}

/// Create the label `name` in `repo`. One that exists is left as it is.
pub(crate) fn create_label(
    client: &Client,
    repo: &str,
    name: &str,
    color: &str,
    description: &str,
) -> Result<Made, GhError> {
    match client.post(
        &format!("repos/{repo}/labels"),
        &json!({"name": name, "color": color, "description": description}),
    ) {
        Ok(_) => Ok(Made::Created),
        Err(e) if is_already_exists(&e) => Ok(Made::Existed),
        Err(e) => Err(e),
    }
}

/// Issue `number` of `repo`.
pub(crate) fn issue(client: &Client, repo: &str, number: u64) -> Result<IssueSummary, GhError> {
    issues::get(client, repo, number)
}

/// Create an issue. Returns its number and its node id; a field that the answer does not have
/// is 0 or empty.
pub(crate) fn create_issue(
    client: &Client,
    repo: &str,
    title: &str,
    body: &str,
    labels: &[&str],
) -> Result<(u64, String), GhError> {
    let r = client.post(
        &format!("repos/{repo}/issues"),
        &json!({"title": title, "body": body, "labels": labels}),
    )?;
    Ok((
        r.body.get("number").and_then(Value::as_u64).unwrap_or(0),
        r.body
            .get("node_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

/// Lock the conversation of issue `number`, so that only collaborators can comment.
pub(crate) fn lock_issue(client: &Client, repo: &str, number: u64) -> Result<(), GhError> {
    client.send(
        "PUT",
        &format!("repos/{repo}/issues/{number}/lock"),
        Some(&json!({})),
    )?;
    Ok(())
}

/// The numbers of the pinned issues of the repo `owner`/`name`.
pub(crate) fn pinned_issues(client: &Client, owner: &str, name: &str) -> Result<Vec<u64>, GhError> {
    let pinned = client.graphql(
        "query($o:String!,$n:String!){repository(owner:$o,name:$n){pinnedIssues(first:5){nodes{issue{number}}}}}",
        json!({"o": owner, "n": name}),
    )?;
    Ok(pinned
        .pointer("/repository/pinnedIssues/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| GhError::Shape("no pinnedIssues".into()))?
        .iter()
        .filter_map(|p| p.pointer("/issue/number").and_then(Value::as_u64))
        .collect())
}

/// Pin the issue with the node id `node_id`.
pub(crate) fn pin_issue(client: &Client, node_id: &str) -> Result<(), GhError> {
    client.graphql(
        "mutation($i:ID!){pinIssue(input:{issueId:$i}){issue{number}}}",
        json!({"i": node_id}),
    )?;
    Ok(())
}

/// The account `login`; `None`: there is no such account.
pub(crate) fn account(client: &Client, login: &str) -> Result<Option<User>, GhError> {
    optional(users::get(client, login))
}

/// The permission of `login` on `repo` (`write`, `admin`, ...); `none` when the answer names
/// no permission.
pub(crate) fn permission(client: &Client, repo: &str, login: &str) -> Result<String, GhError> {
    let p = client.get(&format!("repos/{repo}/collaborators/{login}/permission"))?;
    Ok(p.body
        .get("permission")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_string())
}

/// The REST root of the owner of a project.
fn owner_base(kind: &OwnerKind, login: &str) -> String {
    match kind {
        OwnerKind::Org => format!("orgs/{login}"),
        OwnerKind::User => format!("users/{login}"),
    }
}

/// The fields of project `number` of the owner, as the REST API lists them (name and id).
pub(crate) fn project_fields(
    client: &Client,
    kind: &OwnerKind,
    owner: &str,
    number: u64,
) -> Result<Vec<Value>, GhError> {
    super::projects::rest_fields(client, &owner_base(kind, owner), number)
}

/// Create a view of project `number` of the owner.
pub(crate) fn create_project_view(
    client: &Client,
    kind: &OwnerKind,
    owner: &str,
    number: u64,
    body: &Value,
) -> Result<(), GhError> {
    super::projects::create_view(client, &owner_base(kind, owner), number, body)?;
    Ok(())
}

/// The commit at the head of `branch`. A repo without a commit answers with HTTP 409 or 404.
pub(crate) fn branch_head(client: &Client, repo: &str, branch: &str) -> Result<String, GhError> {
    let head = client.get(&format!("repos/{repo}/git/ref/heads/{branch}"))?;
    Ok(head
        .body
        .pointer("/object/sha")
        .and_then(Value::as_str)
        .ok_or_else(|| GhError::Shape("default branch ref has no sha".into()))?
        .to_string())
}

/// Is there a branch `branch`?
pub(crate) fn branch_exists(client: &Client, repo: &str, branch: &str) -> Result<bool, GhError> {
    Ok(optional(client.get(&format!("repos/{repo}/git/ref/heads/{branch}")))?.is_some())
}

/// Create the branch `branch` at the commit `sha`.
pub(crate) fn create_branch(
    client: &Client,
    repo: &str,
    branch: &str,
    sha: &str,
) -> Result<(), GhError> {
    client.post(
        &format!("repos/{repo}/git/refs"),
        &json!({"ref": format!("refs/heads/{branch}"), "sha": sha}),
    )?;
    Ok(())
}

/// One file to write on a branch ([`put_file`]).
pub(crate) struct FileWrite<'a> {
    pub path: &'a str,
    pub text: &'a str,
    pub branch: &'a str,
    /// The commit message.
    pub message: &'a str,
    /// The blob SHA of the file that the write replaces; `None`: the file is new.
    pub replaces: Option<&'a str>,
}

fn file_body(w: &FileWrite<'_>) -> Value {
    let mut body = json!({
        "message": w.message,
        "content": STANDARD.encode(w.text.as_bytes()),
        "branch": w.branch,
    });
    if let Some(sha) = w.replaces {
        body["sha"] = json!(sha);
    }
    body
}

/// Write one file on a branch of `repo`, as one commit.
pub(crate) fn put_file(client: &Client, repo: &str, w: &FileWrite<'_>) -> Result<(), GhError> {
    client.send(
        "PUT",
        &format!("repos/{repo}/contents/{}", w.path),
        Some(&file_body(w)),
    )?;
    Ok(())
}

/// The page of the first open pull request of `repo` from the branch `branch` of `head_owner`.
pub(crate) fn open_pull_url(
    client: &Client,
    repo: &str,
    head_owner: &str,
    branch: &str,
) -> Result<Option<String>, GhError> {
    let open = client.get(&format!(
        "repos/{repo}/pulls?state=open&head={head_owner}:{branch}"
    ))?;
    Ok(open
        .body
        .as_array()
        .and_then(|a| a.first())
        .and_then(|p| p.get("html_url").and_then(Value::as_str))
        .map(str::to_string))
}

/// Open a pull request from `head` into `base`. Returns its page, or `?` when the answer names
/// none.
pub(crate) fn create_pull(
    client: &Client,
    repo: &str,
    title: &str,
    head: &str,
    base: &str,
    body: &str,
) -> Result<String, GhError> {
    let pr = client.post(
        &format!("repos/{repo}/pulls"),
        &json!({"title": title, "head": head, "base": base, "body": body}),
    )?;
    Ok(pr
        .body
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_of_a_repo_are_none_for_a_missing_or_wrong_field() {
        let f = repo_facts(
            &json!({"node_id": "R_1", "full_name": "O/r", "default_branch": "trunk",
            "private": false}),
        );
        assert_eq!(
            f,
            RepoFacts {
                node_id: Some("R_1".into()),
                full_name: Some("O/r".into()),
                default_branch: Some("trunk".into()),
                private: Some(false),
            }
        );
        assert_eq!(
            repo_facts(&json!({"private": "no", "node_id": 7})),
            RepoFacts::default()
        );
    }

    #[test]
    fn a_file_write_names_the_old_blob_only_when_it_replaces_one() {
        let mut w = FileWrite {
            path: "AUTHORITY.md",
            text: "hi\n",
            branch: "crewboard/init-x",
            message: "m",
            replaces: None,
        };
        assert_eq!(
            file_body(&w),
            json!({"message": "m", "content": "aGkK", "branch": "crewboard/init-x"})
        );
        w.replaces = Some("abc");
        assert_eq!(
            file_body(&w),
            json!({"message": "m", "content": "aGkK", "branch": "crewboard/init-x", "sha": "abc"})
        );
    }

    #[test]
    fn the_rest_root_of_a_project_owner_differs_for_org_and_user() {
        assert_eq!(
            owner_base(&OwnerKind::Org, "example-org"),
            "orgs/example-org"
        );
        assert_eq!(
            owner_base(&OwnerKind::User, "owner-login"),
            "users/owner-login"
        );
    }
}
