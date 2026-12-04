//! The branch rule of `init` (spec/board#authority, docs/guides/owner.md#branch-rule).
//!
//! The agent account has Write on the main repo, and AUTHORITY.md and `.crewboard.toml` are read
//! from the default branch. `init` runs with the owner token, which is admin on the repo, so it
//! can close the gap: a repository ruleset on the default branch that requires a pull request
//! and forbids force push and deletion. It asks for no approval (GitHub does not let an author
//! approve their own pull request) and for no status check (crewboard does not know the CI
//! job names). Repository admins bypass it through a pull request, so the owner can still merge.
//!
//! A ruleset, not classic branch protection: `~DEFAULT_BRANCH` follows a renamed default
//! branch, and one request sets all rules. Both kinds need the same plan on a private repo.
//!
//! The step never fails `init`. An existing rule is left alone. A refused creation gives one
//! line with the reason and the manual fix; the warning of `start` and `doctor --board` stays.

use crate::backend::hosting::Hosting;
use crate::base::BackendError;
use crate::github::Client;

/// The name of the ruleset. A rerun finds the ruleset by this name.
pub const RULE_NAME: &str = "crewboard: default branch";

/// The manual fix, as a sentence.
const MANUAL: &str = "in the repo settings, add a ruleset (or branch protection) for the default branch that requires a pull request (docs/guides/owner.md#branch-rule)";

fn reason(e: &BackendError) -> String {
    match e {
        BackendError::Http {
            status, message, ..
        } => format!("HTTP {status}: {message}"),
        other => other.to_string(),
    }
}

/// Does a rule protect `branch` of `repo` already? `Some(why)` for yes. A read that fails is
/// not a yes: the creation then decides.
fn protected_already(client: &Client, repo: &str, branch: &str) -> Option<String> {
    if client.branch_protected(repo, branch) == Some(true) {
        return Some(format!("{branch} of {repo} is protected already"));
    }
    if client.branch_has_rules(repo, branch) == Some(true) {
        return Some(format!("a ruleset applies to {branch} of {repo} already"));
    }
    client
        .rule_state(repo, RULE_NAME)
        .map(|state| format!("the ruleset \"{RULE_NAME}\" of {repo} exists (enforcement: {state})"))
}

/// Make sure a rule protects the default branch `branch` of `repo`; the report line.
pub fn ensure(client: &Client, repo: &str, branch: &str) -> String {
    if let Some(why) = protected_already(client, repo, branch) {
        return format!("branch rule: {why}, left as it is");
    }
    match client.require_pull_request_on_default_branch(repo, RULE_NAME) {
        Ok(_) => format!(
            "branch rule: created ruleset \"{RULE_NAME}\" on the default branch of {repo}: pull request required, no force push, no deletion, 0 approvals; repo admins can bypass through a pull request"
        ),
        Err(e) => format!(
            "branch rule: not created for {repo} ({}). Fix: {MANUAL}, or run `crewboard init` again as a repo admin",
            reason(&e)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_reads_as_one_line_with_status_and_message() {
        let e = BackendError::Http {
            status: 403,
            message: "Upgrade to GitHub Pro".into(),
            accepted_permissions: None,
        };
        assert_eq!(reason(&e), "HTTP 403: Upgrade to GitHub Pro");
    }
}
