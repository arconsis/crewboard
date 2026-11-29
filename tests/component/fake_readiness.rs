//! `doctor --readiness`: how ready the main repo is for unattended work, against the fake
//! GitHub. One line per criterion (ok, or missing with the fix), the share of open tickets with
//! a typed Gate, and the count of the criteria met. Read only, exit 0 whatever it finds.

use crate::support::authority::authority_with;
use crate::support::board::{FakeBoard, Out, REPO};
use crate::support::cli::{crew, run_ok, writes};
use serde_json::json;

fn readiness(fake: &FakeBoard) -> Out {
    let dir = fake.owner_dir();
    let o = fake.run(dir.path(), &["doctor", "--readiness"]);
    assert_eq!(o.code, 0, "{}", o.all());
    o
}

fn line<'a>(o: &'a Out, start: &str) -> &'a str {
    o.stdout
        .lines()
        .find(|l| l.starts_with(start))
        .unwrap_or_else(|| panic!("no line {start:?}: {}", o.all()))
}

#[test]
fn a_bare_repo_misses_every_criterion_and_says_how_to_fix_each() {
    let (fake, _c, _b) = crew();
    let before = writes(&fake);
    let o = readiness(&fake);
    assert_eq!(
        line(&o, "readiness of"),
        format!("readiness of {REPO} (read only)")
    );
    for name in [
        "authority",
        "checks",
        "protected paths",
        "branch rule",
        "required CI",
        "round limit",
        "daily digest",
    ] {
        let l = line(&o, &format!("missing  {name}: "));
        assert!(
            l.contains("Fix: ") || l.contains("AUTHORITY.md is not usable"),
            "{l}"
        );
    }
    assert_eq!(
        line(&o, "typed Gates:"),
        "typed Gates: 0 of 0 open tickets (Gate `ci` or `checks: a, b`; `ticket new --gate-ci` writes one)"
    );
    assert_eq!(line(&o, "readiness:"), "readiness: 0 of 7 criteria met");
    // read only: nothing was written, no request went unanswered
    assert_eq!(writes(&fake), before);
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}

#[test]
fn a_ready_repo_meets_every_criterion_and_counts_the_typed_gates() {
    let (fake, c, b) = crew();
    fake.file(
        "AUTHORITY.md",
        &authority_with(
            "fake-owner",
            "release",
            "checks:\n  - tests: scripts/test.sh\nprotected_paths: [scripts/, Cargo.toml]\nmax_rounds: 3\ndaily_digest: true\n",
        ),
    );
    // a rule on the branch that requires the check `ci`
    fake.set_branch_answer(json!({"name": "main", "protected": true,
        "protection": {"enabled": true, "required_status_checks":
            {"enforcement_level": "everyone", "contexts": ["ci"], "checks": []}}}));
    // the ruleset that `init` creates: it requires a pull request
    fake.set_rules_answer(200, json!([{"type": "deletion"}, {"type": "pull_request"}]));
    // three tickets on the board: two typed Gates and one in prose; one more is not assigned
    // and so not on the board
    let gates = [
        "ci",
        "checks: tests",
        "the page loads in under a second",
        "ci",
    ];
    for (i, gate) in gates.iter().enumerate() {
        let n = fake.ticket_issue(
            &format!("IT readiness {i}"),
            &format!("Goal: readiness test.\n\nGate: {gate}\n"),
            &["crew:work"],
        );
        if i < 3 {
            run_ok(&fake, &c, &["assign", &n.to_string(), "--to", &b.name]);
        }
    }
    let before = writes(&fake);
    let o = readiness(&fake);
    for (name, text) in [
        ("authority", "AUTHORITY.md found, its front matter is valid"),
        ("checks", "tests"),
        ("protected paths", "scripts/, Cargo.toml"),
        (
            "branch rule",
            "a ruleset requires a pull request on main of fake-owner/fake-repo",
        ),
        ("required CI", "main requires the status checks ci"),
        ("round limit", "max_rounds: 3"),
        ("daily digest", "daily_digest: true"),
    ] {
        assert_eq!(
            line(&o, &format!("ok       {name}: ")),
            format!("ok       {name}: {text}"),
            "{}",
            o.all()
        );
    }
    assert!(
        line(&o, "typed Gates:").starts_with("typed Gates: 2 of 3 open tickets"),
        "{}",
        o.all()
    );
    assert_eq!(line(&o, "readiness:"), "readiness: 7 of 7 criteria met");
    assert_eq!(writes(&fake), before, "the check wrote");
}

#[test]
fn a_check_that_runs_an_unprotected_file_misses_the_protected_paths_criterion() {
    let (fake, _c, _b) = crew();
    fake.file(
        "AUTHORITY.md",
        &authority_with(
            "fake-owner",
            "release",
            "checks:\n  - tests: scripts/test.sh\nprotected_paths: [Cargo.toml]\n",
        ),
    );
    let o = readiness(&fake);
    assert_eq!(
        line(&o, "missing  protected paths: "),
        "missing  protected paths: checks run files that no protected path covers: scripts/test.sh. Fix: add them to protected_paths"
    );
    assert_eq!(line(&o, "ok       checks: "), "ok       checks: tests");
}

#[test]
fn a_protected_branch_without_a_pull_request_rule_is_not_confirmed() {
    let (fake, _c, _b) = crew();
    // a classic rule only, and a readable rules list without `pull_request`
    fake.set_branch_answer(json!({"name": "main", "protected": true,
        "protection": {"enabled": true, "required_status_checks":
            {"enforcement_level": "off", "contexts": [], "checks": []}}}));
    fake.set_rules_answer(200, json!([{"type": "non_fast_forward"}]));
    let o = readiness(&fake);
    assert!(
        line(&o, "missing  branch rule: ").starts_with(
            "missing  branch rule: not confirmed: no rule found that requires a pull request (a classic rule may still require one)"
        ),
        "{}",
        o.all()
    );
    assert!(line(&o, "missing  required CI: ").contains("requires no status check"));
}
