//! Tests on the memory backend of the code that takes `Hosting`, `Checks` and `Identity`: the
//! token checks of an agent and of the root owner, the guard of the default branch, the merge at
//! a verified head, how far a head is behind, the PR line of `status`, and the CI judgement.
//! The memory backend logs every call, so "nothing was read" and "nothing was merged" are facts
//! of the test.

use super::checks::{CheckRun, Run};
use super::hosting::{BranchDelete, Hosting, Order, Pull};
use super::memory::{CiSeed, MemoryBackend};
use crate::base::BackendError;
use crate::config::{BoardConfig, MaintainerList};
use crate::ctx::{require_agent, require_root_owner};
use crate::error::{CbError, CbResult};
use crate::rules::evidence::CiFacts;
use crate::services::ci_evidence::{CiQuery, fetch_ci};
use serde_json::json;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const T: i64 = 1_800_000_000;

/// A crew board of the root owner `owner-login`.
fn board() -> BoardConfig {
    BoardConfig::parse(
        "initiative=\"demo\"\nproject_owner=\"owner-login\"\nproject_number=1\nrepos=[\"owner-login/app\"]\nowner_login=\"owner-login\"\nregistry_issue=2\n",
    )
    .unwrap()
}

/// `b` with the root owner pinned to the user id 7, and the maintainer `maint-a` (id 501).
fn with_group(b: BoardConfig) -> BoardConfig {
    let mut b = b;
    b.owner_id = Some(7);
    let mut l = MaintainerList::default();
    l.add("maint-a", 501, T, None).unwrap();
    b.maintainer_list.set(l);
    b
}

fn rule_of(r: CbResult<()>) -> String {
    match r {
        Ok(()) => "ok".into(),
        Err(CbError::Refused(r)) => r.rule.as_str().to_string(),
        Err(other) => format!("error: {other}"),
    }
}

/// The token `login` with the user id `id`.
fn token(login: &str, id: Option<u64>) -> MemoryBackend {
    let m = MemoryBackend::new("unset", 0);
    m.set_identity(login, id);
    m
}

#[test]
fn an_agent_token_is_refused_by_login_and_by_user_id_and_fails_closed() {
    let b = with_group(board());
    for (login, id, want) in [
        // control: an agent account passes
        ("dev-a", Some(9), "ok"),
        // the login of the root owner, and of a maintainer
        ("owner-login", Some(7), "agent-uses-owner-token"),
        ("maint-a", Some(501), "agent-uses-owner-token"),
        // a renamed root owner and a renamed maintainer keep their pinned ids
        ("renamed-root", Some(7), "agent-uses-owner-token"),
        ("renamed-maint", Some(501), "agent-uses-owner-token"),
        // no user id on a board with maintainers: refused, never passed
        ("dev-a", None, "agent-uses-owner-token"),
    ] {
        let m = token(login, id);
        assert_eq!(rule_of(require_agent(&m, &b)), want, "{login} {id:?}");
        assert_eq!(
            m.calls(),
            ["me -", "my_id -"],
            "{login}: one read of the token"
        );
    }
    // without a group a missing id passes, as before
    assert_eq!(
        rule_of(require_agent(&token("dev-a", None), &board())),
        "ok"
    );
    // a board that pins only the root owner (no maintainers): the pinned id is refused under a
    // new login, another account passes
    let mut pinned = board();
    pinned.owner_id = Some(7);
    assert_eq!(
        rule_of(require_agent(&token("renamed-root", Some(7)), &pinned)),
        "agent-uses-owner-token"
    );
    assert_eq!(
        rule_of(require_agent(&token("dev-a", Some(9)), &pinned)),
        "ok"
    );
    // the trial: every token passes, and the token is not read
    let mut trial = with_group(board());
    trial.insecure_one_account = true;
    let m = token("owner-login", None);
    assert_eq!(rule_of(require_agent(&m, &trial)), "ok");
    assert!(m.calls().is_empty(), "{:?}", m.calls());
    // a read of the token that fails is an error, never a pass
    let m = token("dev-a", Some(9));
    m.fail_on("my_id", BackendError::Network("connection reset".into()));
    assert!(rule_of(require_agent(&m, &b)).starts_with("error: "));
}

#[test]
fn only_the_root_owner_changes_the_group_by_the_pinned_id() {
    let b = with_group(board());
    let act = "adds a maintainer";
    for (login, id, want) in [
        // control: the root owner, also under a new login
        ("owner-login", Some(7), "ok"),
        ("renamed-root", Some(7), "ok"),
        // another account with the login of the root owner
        ("owner-login", Some(8), "owner-id-mismatch"),
        // no id: it cannot be told from the root owner
        ("owner-login", None, "owner-id-unreadable"),
        ("mallory", None, "owner-id-unreadable"),
        // a maintainer is not the root owner
        ("maint-a", Some(501), "maintainer-needs-root-owner"),
    ] {
        let m = token(login, id);
        assert_eq!(
            rule_of(require_root_owner(&m, &b, act)),
            want,
            "{login} {id:?}"
        );
    }
    // a board that pins no id: the login decides
    let plain = board();
    assert_eq!(
        rule_of(require_root_owner(&token("owner-login", None), &plain, act)),
        "ok"
    );
    assert_eq!(
        rule_of(require_root_owner(&token("mallory", Some(9)), &plain, act)),
        "maintainer-needs-root-owner"
    );
}

/// The guard line of `repo` on `m` (the guard is kept per repo for the process: each test uses
/// its own repo names).
fn guard(m: &MemoryBackend, repo: &str) -> String {
    crate::services::branch_guard::guard_line(m, repo)
}

#[test]
fn the_guard_of_the_default_branch_warns_only_for_an_open_branch() {
    let m = MemoryBackend::new("dev-a", 9);
    for (repo, protected, rules) in [
        ("guard/open", false, json!([])),
        ("guard/protected", true, json!([])),
        ("guard/ruleset", false, json!([{"type": "pull_request"}])),
    ] {
        m.set_default_branch(repo, "main");
        m.set_branch_info(
            repo,
            "main",
            json!({"name": "main", "protected": protected}),
        );
        m.set_branch_rules(repo, "main", rules);
    }
    assert!(
        guard(&m, "guard/open")
            .starts_with("warning: the default branch main of guard/open is not protected"),
        "{}",
        guard(&m, "guard/open")
    );
    assert!(guard(&m, "guard/protected").contains("guard/protected is protected"));
    assert!(guard(&m, "guard/ruleset").contains("guard/ruleset is protected"));
    // a protected branch needs no read of its rules
    assert!(
        !m.calls()
            .contains(&"branch_rule_list guard/protected main".to_string())
    );
    // the answer is kept: a second line reads nothing
    let n = m.calls().len();
    guard(&m, "guard/open");
    assert_eq!(m.calls().len(), n);
}

#[test]
fn what_the_guard_cannot_read_is_unknown_and_never_open() {
    let m = MemoryBackend::new("dev-a", 9);
    // no repo: the read of the default branch fails
    let line = guard(&m, "guard/none");
    assert!(
        line.contains("protection of guard/none unknown (the repo cannot be read (HTTP 404"),
        "{line}"
    );
    // the rules of an open branch cannot be read: unknown, not open
    m.set_default_branch("guard/rules", "main");
    m.set_branch_info(
        "guard/rules",
        "main",
        json!({"name": "main", "protected": false}),
    );
    m.fail_on(
        "branch_rule_list guard/rules",
        BackendError::Http {
            status: 500,
            message: "boom".into(),
            accepted_permissions: None,
        },
    );
    let line = guard(&m, "guard/rules");
    assert!(line.contains("unknown"), "{line}");
    assert!(!line.starts_with("warning"), "{line}");
    // the plan without rules (403 "Upgrade to GitHub Pro"): open, so the warning shows
    m.set_default_branch("guard/free", "main");
    m.set_branch_info(
        "guard/free",
        "main",
        json!({"name": "main", "protected": false}),
    );
    m.fail_on(
        "branch_rule_list guard/free",
        BackendError::Http {
            status: 403,
            message: "Upgrade to GitHub Pro or make this repository public".into(),
            accepted_permissions: None,
        },
    );
    assert!(guard(&m, "guard/free").starts_with("warning: "));
}

fn open_pull(head: &str) -> Pull {
    Pull {
        state: Some("open".into()),
        head_ref: Some("dev-a/7-fix".into()),
        head_sha: Some(head.into()),
        base_ref: Some("main".into()),
        mergeable_state: Some("clean".into()),
        ..Pull::default()
    }
}

#[test]
fn a_merge_is_refused_when_the_head_moved_and_merges_nothing() {
    let m = MemoryBackend::new("coord-a", 3);
    m.pull_seed("o/r", 5, open_pull(SHA));
    m.move_head("o/r", 5, "ffff");
    let e = m.merge_pull("o/r", 5, SHA, "squash").unwrap_err();
    assert!(matches!(e, BackendError::Http { status: 409, .. }), "{e:?}");
    assert!(!m.pull("o/r", 5).unwrap().merged);
    // at the head that is there: merged, and the PR is closed
    let commit = m.merge_pull("o/r", 5, "ffff", "squash").unwrap();
    let p = m.pull("o/r", 5).unwrap();
    assert!(p.merged && p.state.as_deref() == Some("closed"));
    assert_eq!(p.merge_commit_sha, commit);
    // a merged PR is not merged again
    assert!(matches!(
        m.merge_pull("o/r", 5, "ffff", "squash").unwrap_err(),
        BackendError::Http { status: 405, .. }
    ));
    // the head branch: deleted once; a name with a dot segment sends nothing
    assert_eq!(
        m.delete_branch("o/r", "dev-a/7-fix").unwrap(),
        BranchDelete::Deleted
    );
    assert!(m.delete_branch("o/r", "dev-a/7-fix").is_err());
    let n = m.calls().len();
    assert!(matches!(
        m.delete_branch("o/r", "dev-a/../main").unwrap(),
        BranchDelete::NotSent(_)
    ));
    assert_eq!(m.calls().len(), n, "no request");
}

#[test]
fn behind_is_the_count_or_none() {
    let m = MemoryBackend::new("dev-a", 9);
    m.set_behind("o/r", "main", SHA, 3);
    assert_eq!(
        crate::ops::behind::behind_by(&m, "o/r", "main", SHA),
        Some(3)
    );
    // a comparison that cannot be read is no number, never 0
    assert_eq!(
        crate::ops::behind::behind_by(&m, "o/r", "main", "abc"),
        None
    );
}

/// A run of `SHA` that counts (a push run), with its conclusion.
fn push_run(id: u64, conclusion: &str) -> Run {
    Run {
        id,
        name: Some("ci".into()),
        event: Some("push".into()),
        status: Some("completed".into()),
        conclusion: Some(conclusion.into()),
        head_sha: Some(SHA.into()),
        check_suite_id: Some(id),
        html_url: Some(format!("https://memory/runs/{id}")),
        ..Run::default()
    }
}

fn check(name: &str, conclusion: &str, suite: u64) -> CheckRun {
    CheckRun {
        id: suite * 10,
        name: Some(name.into()),
        status: Some("completed".into()),
        conclusion: Some(conclusion.into()),
        head_sha: Some(SHA.into()),
        check_suite_id: Some(suite),
        ..CheckRun::default()
    }
}

fn facts(m: &MemoryBackend, declared: bool) -> CiFacts {
    let q = CiQuery {
        repo: "o/r",
        sha: SHA,
        base: "main",
        declared,
        ..CiQuery::default()
    };
    fetch_ci(m, &q).unwrap().0
}

#[test]
fn the_ci_of_a_commit_is_green_only_when_every_required_check_passed() {
    let m = MemoryBackend::new("coord-a", 3);
    m.set_required("o/r", "main", &["build"]);
    // control: the run and the required check passed
    m.set_checks(
        "o/r",
        SHA,
        CiSeed {
            runs: vec![push_run(1, "success")],
            check_runs: vec![check("build", "success", 1)],
            ..CiSeed::default()
        },
    );
    assert!(
        matches!(facts(&m, false), CiFacts::Green { .. }),
        "{:?}",
        facts(&m, false)
    );
    // the required check failed
    m.set_checks(
        "o/r",
        SHA,
        CiSeed {
            runs: vec![push_run(1, "failure")],
            check_runs: vec![check("build", "failure", 1)],
            ..CiSeed::default()
        },
    );
    assert!(matches!(facts(&m, false), CiFacts::NotGreen(_)));
    // the required check is missing: not green
    m.set_checks(
        "o/r",
        SHA,
        CiSeed {
            runs: vec![push_run(1, "success")],
            check_runs: vec![check("lint", "success", 1)],
            ..CiSeed::default()
        },
    );
    assert!(
        matches!(facts(&m, false), CiFacts::NotGreen(_)),
        "{:?}",
        facts(&m, false)
    );
    // no source can be read: not queried, never "no CI"
    m.set_checks(
        "o/r",
        SHA,
        CiSeed {
            unreadable: true,
            ..CiSeed::default()
        },
    );
    assert!(matches!(facts(&m, false), CiFacts::NotQueried(_)));
}

#[test]
fn the_pr_line_of_status_reads_the_head_and_its_ci() {
    let m = MemoryBackend::new("dev-a", 9);
    m.pull_seed("o/r", 5, open_pull(SHA));
    m.set_checks(
        "o/r",
        SHA,
        CiSeed {
            runs: vec![push_run(1, "success")],
            check_runs: vec![check("build", "success", 1)],
            ..CiSeed::default()
        },
    );
    let v = crate::ops::pr_state::read_pr(&m, &m, "o/r", 5);
    assert_eq!(v.pr, "o/r#5");
    assert_eq!(v.head.as_deref(), Some(SHA));
    assert_eq!(v.ci.as_deref(), Some("green"));
    assert_eq!(v.merge.as_deref(), Some("clean"));
    // a PR that cannot be read: a line without facts, never a green one
    let v = crate::ops::pr_state::read_pr(&m, &m, "o/r", 6);
    assert_eq!((v.head, v.ci, v.merge), (None, None, None));
}

#[test]
fn a_method_that_the_memory_backend_does_not_model_fails_loudly() {
    let m = MemoryBackend::new("dev-a", 9);
    let e = m.open_pulls("o/r", Order::Created).unwrap_err();
    assert!(
        e.to_string()
            .contains("memory backend: open_pulls is not modelled"),
        "{e}"
    );
}

#[test]
#[should_panic(expected = "memory backend: branch_protected is not modelled")]
fn a_method_without_an_error_type_panics_when_it_is_not_modelled() {
    MemoryBackend::new("dev-a", 9).branch_protected("o/r", "main");
}

#[test]
fn a_commit_without_seeded_checks_is_an_error_not_a_commit_without_ci() {
    let m = MemoryBackend::new("coord-a", 3);
    let q = CiQuery {
        repo: "o/r",
        sha: SHA,
        base: "main",
        ..CiQuery::default()
    };
    let e = fetch_ci(&m, &q).unwrap_err();
    assert!(e.to_string().contains("is not modelled"), "{e}");
}
