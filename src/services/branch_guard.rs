//! The reads behind the branch protection warning (`domain::branch_guard`): two requests, the
//! default branch of the repo and that branch. The answer is kept for the rest of the run, so
//! `start` and `doctor` ask once. It never fails: a read that fails is `unknown`.

use crate::base::GhError;
use crate::domain::branch_guard::{Guard, ReadError, judge, judge_rules};
use crate::github::Client;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// The default branch and its guard, per repo, for this process.
type Cache = Mutex<BTreeMap<String, (String, Guard)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn to_read_error(e: GhError) -> ReadError {
    match e {
        GhError::Http {
            status, message, ..
        } => (status, message),
        other => (0, other.to_string()),
    }
}

/// The name of the default branch of `repo` (one request). `Err`: the guard that says why it
/// is unknown.
fn default_branch_name(client: &Client, repo: &str) -> Result<String, Guard> {
    match client.get(&format!("repos/{repo}")) {
        Ok(r) => r
            .body
            .get("default_branch")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| Guard::Unknown("the repo answer has no default_branch".into())),
        Err(e) => {
            let (s, m) = to_read_error(e);
            Err(Guard::Unknown(format!(
                "the repo cannot be read (HTTP {s}: {m})"
            )))
        }
    }
}

/// `GET repos/{repo}/{what}/{branch}`: the branch (`branches`) or its rules (`rules/branches`).
fn branch_read(
    client: &Client,
    repo: &str,
    what: &str,
    branch: &str,
) -> Result<serde_json::Value, ReadError> {
    client
        .get(&format!(
            "repos/{repo}/{what}/{}",
            crate::rules::text::url_encode(branch, true)
        ))
        .map(|r| r.body)
        .map_err(to_read_error)
}

/// Read the guard of the default branch of `repo`; `(branch, guard)`. The branch is `?` when
/// the repo answer has none.
fn read(client: &Client, repo: &str) -> (String, Guard) {
    let branch = match default_branch_name(client, repo) {
        Ok(b) => b,
        Err(g) => return ("?".into(), g),
    };
    let info = branch_read(client, repo, "branches", &branch);
    let g = judge(&branch, info.as_ref());
    // a ruleset can apply while `protected` says false: ask the rules of the branch too
    if g == Guard::Open {
        let rules = branch_read(client, repo, "rules/branches", &branch);
        return (branch.clone(), judge_rules(g, &branch, rules.as_ref()));
    }
    (branch, g)
}

/// What `doctor --readiness` reads about the default branch of a repo: its name, its guard, and
/// the two answers (the branch, its rules) for the judgments of readiness.
pub struct BranchFacts {
    pub branch: String,
    pub guard: Guard,
    /// The answer of `GET repos/{r}/branches/{b}`.
    pub info: Result<serde_json::Value, ReadError>,
    /// The answer of `GET repos/{r}/rules/branches/{b}`.
    pub rules: Result<serde_json::Value, ReadError>,
}

/// The default branch of `repo` for `doctor --readiness`. Three requests (the repo, the branch,
/// its rules), not cached: the rules are read also for a protected branch, as a ruleset holds
/// the pull request rule and the required checks.
pub fn default_branch_facts(client: &Client, repo: &str) -> BranchFacts {
    let branch = match default_branch_name(client, repo) {
        Ok(b) => b,
        Err(g) => {
            let why = match &g {
                Guard::Unknown(w) => w.clone(),
                _ => String::new(),
            };
            return BranchFacts {
                branch: "?".into(),
                guard: g,
                info: Err((0, why.clone())),
                rules: Err((0, why)),
            };
        }
    };
    let info = branch_read(client, repo, "branches", &branch);
    let rules = branch_read(client, repo, "rules/branches", &branch);
    let guard = judge_rules(judge(&branch, info.as_ref()), &branch, rules.as_ref());
    BranchFacts {
        branch,
        guard,
        info,
        rules,
    }
}

/// The guard of the default branch of `repo`, read once per run.
pub fn default_branch_guard(client: &Client, repo: &str) -> (String, Guard) {
    if let Ok(c) = cache().lock()
        && let Some(hit) = c.get(repo)
    {
        return hit.clone();
    }
    let got = read(client, repo);
    if let Ok(mut c) = cache().lock() {
        c.insert(repo.to_string(), got.clone());
    }
    got
}

/// The line that `start` and `doctor --board` print for `repo`.
pub fn guard_line(client: &Client, repo: &str) -> String {
    let (branch, g) = default_branch_guard(client, repo);
    crate::domain::branch_guard::line(repo, &branch, &g).0
}
