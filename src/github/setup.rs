//! The raw calls that `init` makes to set up the repos of an initiative: the facts of a repo,
//! its labels, the registry issue with its lock and its pin, the permission of the agent
//! account, the views of the project, and the pull request with the first files. The calls
//! decide nothing: `ops::init` says what is missing and what to create. `ops::init` checks each
//! repo name (`owner/name`) before it passes it here, and each call checks it again before it
//! builds a path. Only `ops::init` calls this module (`tests/layering.rs`). The two writes that
//! `Record` also has get other names here (`make_label`, `new_issue`), because they read the
//! answer in another way; the caller rules of `Record` then still see every caller of its writes.

use super::api::{issues, users};
use super::{BackendError, Client, is_already_exists, optional};
use crate::backend::board::OwnerKind;
use crate::rules::text::url_encode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::api::issues::IssueSummary;
use super::api::users::User;

/// `repos/<owner>/<name>` for `owner/name`; another shape is an error, and no request is sent.
fn repo_path(repo: &str) -> Result<String, BackendError> {
    match repo.split_once('/') {
        Some((o, n)) if !o.is_empty() && !n.is_empty() && !n.contains('/') => {
            Ok(format!("repos/{o}/{n}"))
        }
        _ => Err(BackendError::Shape(format!("'{repo}' is not owner/repo"))),
    }
}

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
pub(crate) fn repo(client: &Client, repo: &str) -> Result<RepoFacts, BackendError> {
    Ok(repo_facts(&client.get(&repo_path(repo)?)?.body))
}

/// Was a label made by this call, or was it there?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    Created,
    Existed,
}

/// Create the label `name` in `repo`. One that exists is left as it is.
pub(crate) fn make_label(
    client: &Client,
    repo: &str,
    name: &str,
    color: &str,
    description: &str,
) -> Result<Made, BackendError> {
    match client.post(
        &format!("{}/labels", repo_path(repo)?),
        &json!({"name": name, "color": color, "description": description}),
    ) {
        Ok(_) => Ok(Made::Created),
        Err(e) if is_already_exists(&e) => Ok(Made::Existed),
        Err(e) => Err(e),
    }
}

/// Issue `number` of `repo`.
pub(crate) fn issue(
    client: &Client,
    repo: &str,
    number: u64,
) -> Result<IssueSummary, BackendError> {
    issues::get(client, repo, number)
}

/// Create an issue. Returns its number and its node id; a field that the answer does not have
/// is 0 or empty.
pub(crate) fn new_issue(
    client: &Client,
    repo: &str,
    title: &str,
    body: &str,
    labels: &[&str],
) -> Result<(u64, String), BackendError> {
    let r = client.post(
        &format!("{}/issues", repo_path(repo)?),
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
pub(crate) fn lock_issue(client: &Client, repo: &str, number: u64) -> Result<(), BackendError> {
    client.send(
        "PUT",
        &format!("{}/issues/{number}/lock", repo_path(repo)?),
        Some(&json!({})),
    )?;
    Ok(())
}

/// The numbers of the pinned issues of the repo `owner`/`name`.
pub(crate) fn pinned_issues(
    client: &Client,
    owner: &str,
    name: &str,
) -> Result<Vec<u64>, BackendError> {
    let pinned = client.graphql(
        "query($o:String!,$n:String!){repository(owner:$o,name:$n){pinnedIssues(first:5){nodes{issue{number}}}}}",
        json!({"o": owner, "n": name}),
    )?;
    Ok(pinned
        .pointer("/repository/pinnedIssues/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| BackendError::Shape("no pinnedIssues".into()))?
        .iter()
        .filter_map(|p| p.pointer("/issue/number").and_then(Value::as_u64))
        .collect())
}

/// Pin the issue with the node id `node_id`.
pub(crate) fn pin_issue(client: &Client, node_id: &str) -> Result<(), BackendError> {
    client.graphql(
        "mutation($i:ID!){pinIssue(input:{issueId:$i}){issue{number}}}",
        json!({"i": node_id}),
    )?;
    Ok(())
}

/// Unpin the issue with the node id `node_id`.
pub(crate) fn unpin_issue(client: &Client, node_id: &str) -> Result<(), BackendError> {
    client.graphql(
        "mutation($i:ID!){unpinIssue(input:{issueId:$i}){issue{number}}}",
        json!({"i": node_id}),
    )?;
    Ok(())
}

/// The account `login`; `None`: there is no such account.
pub(crate) fn account(client: &Client, login: &str) -> Result<Option<User>, BackendError> {
    optional(users::get(client, login))
}

/// The permission of `login` on `repo` (`write`, `admin`, ...); `none` when the answer names
/// no permission.
pub(crate) fn permission(client: &Client, repo: &str, login: &str) -> Result<String, BackendError> {
    let p = client.get(&format!(
        "{}/collaborators/{login}/permission",
        repo_path(repo)?
    ))?;
    Ok(p.body
        .get("permission")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_string())
}

/// The REST root of the owner of a project: `orgs/<login>` or `users/<login>`. Both the field
/// list and the view creation take the LOGIN. GitHub's docs name the user form
/// `POST /users/{user_id}/projectsV2/{n}/views`, but the numeric id answers 404 and the login
/// works (verified live on 2026-10-16 against a user-owned project).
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
) -> Result<Vec<Value>, BackendError> {
    super::projects::rest_fields(client, &owner_base(kind, owner), number)
}

/// Create a view of project `number` of the owner.
pub(crate) fn create_project_view(
    client: &Client,
    kind: &OwnerKind,
    owner: &str,
    number: u64,
    body: &Value,
) -> Result<(), BackendError> {
    super::projects::create_view(client, &owner_base(kind, owner), number, body)?;
    Ok(())
}

/// The commit at the head of `branch`. A repo without a commit answers with HTTP 409 or 404.
/// The branch name is encoded (a `/` stays): the default branch is a name from the server.
pub(crate) fn branch_head(
    client: &Client,
    repo: &str,
    branch: &str,
) -> Result<String, BackendError> {
    let head = client.get(&format!(
        "{}/git/ref/heads/{}",
        repo_path(repo)?,
        url_encode(branch, true)
    ))?;
    Ok(head
        .body
        .pointer("/object/sha")
        .and_then(Value::as_str)
        .ok_or_else(|| BackendError::Shape("default branch ref has no sha".into()))?
        .to_string())
}

/// Is there a branch `branch`? The branch name is encoded (a `/` stays).
pub(crate) fn branch_exists(
    client: &Client,
    repo: &str,
    branch: &str,
) -> Result<bool, BackendError> {
    Ok(optional(client.get(&format!(
        "{}/git/ref/heads/{}",
        repo_path(repo)?,
        url_encode(branch, true)
    )))?
    .is_some())
}

/// Create the branch `branch` at the commit `sha`.
pub(crate) fn create_branch(
    client: &Client,
    repo: &str,
    branch: &str,
    sha: &str,
) -> Result<(), BackendError> {
    client.post(
        &format!("{}/git/refs", repo_path(repo)?),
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
pub(crate) fn put_file(client: &Client, repo: &str, w: &FileWrite<'_>) -> Result<(), BackendError> {
    client.send(
        "PUT",
        &format!("{}/contents/{}", repo_path(repo)?, w.path),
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
) -> Result<Option<String>, BackendError> {
    let open = client.get(&format!(
        "{}/pulls?state=open&head={head_owner}:{branch}",
        repo_path(repo)?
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
) -> Result<String, BackendError> {
    let pr = client.post(
        &format!("{}/pulls", repo_path(repo)?),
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
    fn a_repo_name_of_another_shape_builds_no_path() {
        assert_eq!(repo_path("o/r").unwrap(), "repos/o/r");
        for bad in ["o", "/r", "o/", "o/r/x", "../orgs/x"] {
            assert!(
                matches!(repo_path(bad), Err(BackendError::Shape(_))),
                "{bad}"
            );
        }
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
