//! Reads the workflow files of a repo and judges them for crew branches
//! (spec/ci#ci-must-run-for-crew-branches). The reader and the judgement are in
//! `domain::ci::triggers`; this module asks the backend ([`Checks`]) for the files, the branch
//! and its rules.

use crate::backend::checks::{Checks, RulesRead};
use crate::domain::ci::triggers::{
    MAX_JUDGED_FILES, MAX_SHOWN_PATTERNS, check_no_required_checks, judge, judge_ignored,
    judge_paths, paths_warning, warning,
};

/// `done` and `verify` without a CI run for the head (spec/ci#files-that-every-workflow-ignores):
/// is that because every workflow ignores the files of the PR? `Ok`: the evidence text
/// `none (all files paths-ignored: <patterns>)`. `Err`: the reason, for the old refusal.
///
/// `changed` holds the files of the PR (the caller read them), `unreadable` the CI sources
/// that could not be read. Reads, in order, each only if the step before passed: the workflow
/// directory at the head SHA and each workflow file (1 + W, W at most 40), then the base branch
/// and its rules (2). An unreadable CI source or more than [`MAX_JUDGED_FILES`] files refuse
/// before any read.
pub fn judge_no_run(
    checks: &dyn Checks,
    repo: &str,
    head_sha: &str,
    head_ref: &str,
    base: &str,
    changed: &[String],
    unreadable: &[String],
) -> Result<String, String> {
    if !unreadable.is_empty() {
        return Err(format!(
            "the CI source(s) {} cannot be read, so a run there cannot be ruled out",
            unreadable.join(", ")
        ));
    }
    if changed.len() > MAX_JUDGED_FILES {
        return Err(format!(
            "the PR has {} or more files; GitHub judges paths filters on at most {MAX_JUDGED_FILES}",
            changed.len()
        ));
    }
    let workflows = checks
        .definitions(repo, Some(head_sha), true)
        .map_err(|e| format!("the workflows of {repo} cannot be read ({e})"))?;
    let patterns = judge_ignored(&workflows, changed, head_ref, base)?;
    let branch = checks
        .branch(repo, base)
        .map_err(|e| format!("branch {base} cannot be read ({e})"))?;
    let rules = match checks.branch_rules(repo, base) {
        Ok(RulesRead::Body(b)) => Ok(b),
        Ok(RulesRead::Refused { status, message }) => Err((status, message)),
        Err(e) => return Err(format!("the rules of branch {base} cannot be read ({e})")),
    };
    check_no_required_checks(
        base,
        &branch,
        rules.as_ref().map_err(|(s, m)| (*s, m.clone())),
    )?;
    let shown: Vec<&str> = patterns
        .iter()
        .take(MAX_SHOWN_PATTERNS)
        .map(String::as_str)
        .collect();
    let more = patterns.len().saturating_sub(shown.len());
    Ok(format!(
        "none (all files paths-ignored: {}{})",
        shown.join(", "),
        if more > 0 {
            format!(", and {more} more")
        } else {
            String::new()
        }
    ))
}

/// The warning lines for every repo of the initiative (empty if all are covered). A read
/// error is a warning, never a failure: the check must not stop `init` or `start`.
pub fn check_repos(checks: &dyn Checks, repos: &[String], prefix: &str) -> String {
    let mut out = String::new();
    for repo in repos {
        let base = checks
            .default_branch(repo)
            .unwrap_or_else(|| "main".to_string());
        match checks.definitions(repo, None, false) {
            Ok(files) => {
                if let Some(w) = warning(repo, &judge(&files, prefix, &base), prefix) {
                    out.push_str(&w);
                }
                if let Some(w) = paths_warning(repo, &judge_paths(&files, &base)) {
                    out.push_str(&w);
                }
            }
            Err(e) => out.push_str(&format!(
                "warning: cannot read the workflows of {repo} ({e}); check by hand that CI runs for {prefix}** and pull_request\n"
            )),
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::BackendError;
    use crate::github::Rest;
    use crate::github::checks::OverGet;
    use serde_json::Value;

    const CREW_PUSH: &str =
        "on:\n  push:\n    branches: [main, 'crew/**']\n    paths-ignore: ['docs/**', README.md]\n";

    /// `judge_no_run` over recorded answers: the reads, their order, and the text.
    #[test]
    fn judge_no_run_reads_only_what_it_needs() {
        use base64::Engine;
        use std::cell::RefCell;
        let log: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let ok = |v: Value| -> Result<Rest, BackendError> {
            Ok(Rest {
                etag: None,
                link_next: None,
                body: v,
            })
        };
        let get = |p: &str| -> Result<Rest, BackendError> {
            log.borrow_mut().push(p.to_string());
            let path = p.split('?').next().unwrap_or("");
            match path {
                "repos/o/r/contents/.github/workflows" => ok(serde_json::json!([
                    {"name": "ci.yml", "path": ".github/workflows/ci.yml", "type": "file"},
                    {"name": "README.md", "path": ".github/workflows/README.md", "type": "file"}
                ])),
                "repos/o/r/contents/.github/workflows/ci.yml" => ok(serde_json::json!({
                    "content": base64::engine::general_purpose::STANDARD.encode(CREW_PUSH)
                })),
                "repos/o/r/branches/main" => ok(serde_json::json!({"protected": false})),
                "repos/o/r/rules/branches/main" => ok(serde_json::json!([])),
                _ => Err(BackendError::Http {
                    status: 404,
                    message: "Not Found".into(),
                    accepted_permissions: None,
                }),
            }
        };
        let files = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        let r = judge_no_run(
            &OverGet(&get),
            "o/r",
            "abc",
            "crew/a/1-x",
            "main",
            &files(&["docs/a.md"]),
            &[],
        );
        assert_eq!(r, Ok("none (all files paths-ignored: docs/**)".to_string()));
        assert_eq!(
            *log.borrow(),
            vec![
                "repos/o/r/contents/.github/workflows?ref=abc",
                "repos/o/r/contents/.github/workflows/ci.yml?ref=abc",
                "repos/o/r/branches/main",
                "repos/o/r/rules/branches/main?per_page=100",
            ]
        );
        // a refusal of the workflows stops before the branch reads
        log.borrow_mut().clear();
        let r = judge_no_run(
            &OverGet(&get),
            "o/r",
            "abc",
            "crew/a/1-x",
            "main",
            &files(&["src/a.rs"]),
            &[],
        );
        assert!(r.unwrap_err().contains("src/a.rs"));
        assert_eq!(log.borrow().len(), 2);
        // an unreadable CI source and too many files refuse before any read
        log.borrow_mut().clear();
        let r = judge_no_run(
            &OverGet(&get),
            "o/r",
            "abc",
            "crew/a/1-x",
            "main",
            &files(&["docs/a.md"]),
            &["check-runs".into()],
        );
        assert!(r.unwrap_err().contains("check-runs cannot be read"));
        let many: Vec<String> = (0..301).map(|i| format!("docs/{i}.md")).collect();
        let r = judge_no_run(
            &OverGet(&get),
            "o/r",
            "abc",
            "crew/a/1-x",
            "main",
            &many,
            &[],
        );
        assert!(r.unwrap_err().contains("301 or more files"));
        assert!(log.borrow().is_empty(), "{:?}", log.borrow());
        // control: 300 files are judged
        let three_hundred: Vec<String> = (0..300).map(|i| format!("docs/{i}.md")).collect();
        assert!(
            judge_no_run(
                &OverGet(&get),
                "o/r",
                "abc",
                "crew/a/1-x",
                "main",
                &three_hundred,
                &[]
            )
            .is_ok()
        );
    }

    /// A workflow file over 1 MB next to one that covers crew branches: the judge refuses and
    /// the check warns, both with the reason, never with the file read as empty.
    #[test]
    fn a_workflow_file_without_text_refuses_the_judge_and_warns_with_its_reason() {
        use base64::Engine;
        let get = |p: &str| -> Result<Rest, BackendError> {
            let path = p.split('?').next().unwrap_or("");
            let body = match path {
                "repos/o/r/contents/.github/workflows" => serde_json::json!([
                    {"name": "big.yml", "path": ".github/workflows/big.yml", "type": "file"},
                    {"name": "ci.yml", "path": ".github/workflows/ci.yml", "type": "file"}
                ]),
                "repos/o/r/contents/.github/workflows/big.yml" => {
                    serde_json::json!({"encoding": "none", "content": "", "size": 2_000_000})
                }
                "repos/o/r/contents/.github/workflows/ci.yml" => serde_json::json!({
                    "content": base64::engine::general_purpose::STANDARD.encode(CREW_PUSH)
                }),
                "repos/o/r" => serde_json::json!({"default_branch": "main"}),
                "repos/o/r/branches/main" => serde_json::json!({"protected": false}),
                "repos/o/r/rules/branches/main" => serde_json::json!([]),
                _ => panic!("unexpected read {p}"),
            };
            Ok(Rest {
                etag: None,
                link_next: None,
                body,
            })
        };
        let why = "workflow big.yml has no content (a directory, a submodule, a symlink that is not to a file, or a file over the 1 MB limit of the contents API)";
        let r = judge_no_run(
            &OverGet(&get),
            "o/r",
            "abc",
            "crew/a/1-x",
            "main",
            &["docs/a.md".to_string()],
            &[],
        );
        assert_eq!(
            r,
            Err(format!(
                "the workflows of o/r cannot be read (unexpected GitHub answer: {why})"
            ))
        );
        let w = check_repos(&OverGet(&get), &["o/r".to_string()], "crew/");
        assert_eq!(
            w,
            format!(
                "warning: cannot read the workflows of o/r (unexpected GitHub answer: {why}); check by hand that CI runs for crew/** and pull_request\n"
            )
        );
    }
}
