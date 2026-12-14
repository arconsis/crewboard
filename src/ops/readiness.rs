//! `doctor --readiness` (docs/guides/owner.md#readiness): how ready the main repo is to run as a
//! software factory with crewboard. Read only: it writes nothing to GitHub, the board or the
//! config. Its exit is 0 for any finding; a config or token error still fails.
//!
//! Each criterion is ok or missing, with the fix in one line. The criteria are what the docs
//! name as preconditions of unattended work: AUTHORITY.md, named checks, protected paths, the
//! branch rule, required CI, the round limit and the daily digest. One more line gives the share
//! of open tickets whose Gate field is typed (`ci` or `checks: a, b`). The last line counts the
//! criteria met; there is no score beyond that.
//!
//! Requests: AUTHORITY.md (1), the default branch, its protection and its rules (3), and the
//! board: the owner and the project (2), the item list and the items (1 each per 100 items).

use super::doctor::unprotected_check_files;
use super::{Global, new_client, resolve_board_config};
use crate::authority::Authority;
use crate::board::Board;
use crate::config::BoardConfig;
use crate::ctx::fetch_authority_text;
use crate::domain::branch_guard::{Guard, ReadError, rules_require_pr};
use crate::domain::ci::triggers::RequiredChecks;
use crate::error::CbResult;
use crate::github::Client;
use crate::headless::Gate;
use crate::items::ItemSnapshot;
use crate::rules::fields::Field;
use crate::rules::guard::printable;
use crate::rules::protected::{Protect, protected_hits};
use crate::rules::status::Status;
use serde_json::Value;
use std::fmt::Write as _;

/// One criterion: its name, whether it is met, and what is there or the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Criterion {
    pub name: &'static str,
    pub ok: bool,
    pub text: String,
}

fn met(name: &'static str, text: impl Into<String>) -> Criterion {
    Criterion {
        name,
        ok: true,
        text: text.into(),
    }
}

fn missing(name: &'static str, text: impl Into<String>) -> Criterion {
    Criterion {
        name,
        ok: false,
        text: text.into(),
    }
}

/// The text of every criterion that needs AUTHORITY.md when the file is not usable.
const NO_AUTHORITY: &str = "AUTHORITY.md is not usable (see above)";

/// AUTHORITY.md on the default branch: found, with front matter that parses. `read` is the
/// text (`None`: no file) or the error of the read. The authority goes on to the next judges.
pub fn judge_authority(
    path: &str,
    read: Result<Option<&str>, String>,
) -> (Criterion, Option<Authority>) {
    const NAME: &str = "authority";
    let fix =
        "Fix: run `crewboard init`, or write the front matter (docs/guides/owner.md#authoritymd)";
    match read {
        Err(e) => (missing(NAME, format!("{path} cannot be read ({e})")), None),
        Ok(None) => (
            missing(NAME, format!("no {path} on the default branch. {fix}")),
            None,
        ),
        Ok(Some(text)) => match crate::authority::parse(text) {
            Ok(Some(a)) => (
                met(NAME, format!("{path} found, its front matter is valid")),
                Some(a),
            ),
            Ok(None) => (
                missing(NAME, format!("{path} has no front matter. {fix}")),
                None,
            ),
            Err(r) => (
                missing(
                    NAME,
                    format!(
                        "the front matter of {path} is refused ({}). {fix}",
                        r.message
                    ),
                ),
                None,
            ),
        },
    }
}

/// `checks` of AUTHORITY.md: named commands that `crewboard check` and `verify --run-check` run.
pub fn judge_checks(a: Option<&Authority>) -> Criterion {
    const NAME: &str = "checks";
    let Some(a) = a else {
        return missing(NAME, NO_AUTHORITY);
    };
    if a.checks.is_empty() {
        return missing(
            NAME,
            "AUTHORITY.md names no checks. Fix: add `checks:` with your test commands, so a ticket can have `Gate: checks: <name>` (docs/design/spec/ci.md#checks-that-the-tool-runs)",
        );
    }
    let names: Vec<&str> = a.checks.iter().map(|c| c.name.as_str()).collect();
    met(NAME, names.join(", "))
}

/// The repo file that a check runs: the program when it is a path in the repo (`./gradlew`,
/// a `.sh` file under `scripts/`), else the first argument when it names a script (`bash` and a
/// script file).
/// `None`: the program is a tool of the host (`cargo`, `make`, `npm`, `python -m ...`), whose
/// inputs (the build and test files) crewboard cannot name. Pure.
pub fn check_entry_file(argv: &[String]) -> Option<String> {
    let rel = |w: &str| w.replace('\\', "/");
    let program = rel(argv.first()?);
    if !program.starts_with('/') && (program.starts_with("./") || program.contains('/')) {
        return Some(program.trim_start_matches("./").to_string());
    }
    let first = rel(argv.get(1)?);
    let script = [".sh", ".py", ".js", ".rb", ".ps1"]
        .iter()
        .any(|e| first.ends_with(e));
    (script && !first.starts_with('-') && !first.starts_with('/'))
        .then(|| first.trim_start_matches("./").to_string())
}

/// `protected_paths` is set, every check runs a script of the repo, and each file that a check
/// runs is protected (the matcher of [`crate::rules::protected`]). A check whose program is a
/// tool of the host (`cargo test`, `make test`) is "not confirmed": its inputs are not known, so
/// the criterion is not met. The check definitions themselves live in AUTHORITY.md, which is
/// always protected.
pub fn judge_protected(authority_file: &str, a: Option<&Authority>) -> Criterion {
    const NAME: &str = "protected paths";
    let Some(a) = a else {
        return missing(NAME, NO_AUTHORITY);
    };
    if a.protected_paths.is_empty() {
        return missing(
            NAME,
            "protected_paths is empty: a PR can change the CI and test files without your review. Fix: list them in protected_paths (docs/guides/owner.md#protected-paths)",
        );
    }
    let guard = Protect::new(authority_file, &a.protected_paths);
    let mut open = unprotected_check_files(authority_file, a);
    let mut unconfirmed: Vec<&str> = Vec::new();
    for c in &a.checks {
        match check_entry_file(&c.argv) {
            Some(f) => {
                if protected_hits(std::slice::from_ref(&f), guard).is_empty() && !open.contains(&f)
                {
                    open.push(f);
                }
            }
            None => unconfirmed.push(&c.name),
        }
    }
    if !open.is_empty() {
        return missing(
            NAME,
            format!(
                "checks run files that no protected path covers: {}. Fix: add them to protected_paths",
                open.join(", ")
            ),
        );
    }
    if !unconfirmed.is_empty() {
        return missing(
            NAME,
            format!(
                "not confirmed: the inputs of check {} (for example the build and test files) are not verified; list them in protected_paths",
                unconfirmed.join(", check ")
            ),
        );
    }
    met(NAME, a.protected_paths.join(", "))
}

/// The rule that `init` creates on the default branch: a ruleset rule `pull_request`. `pr_rule`
/// is [`rules_require_pr`] of the rules answer (`None`: not readable). The token of a reader
/// sees the rulesets, not whether a classic rule requires a pull request: a protected branch
/// whose readable rules have no `pull_request` rule is "not confirmed", and not met.
pub fn judge_branch_rule(repo: &str, branch: &str, g: &Guard, pr_rule: Option<bool>) -> Criterion {
    const NAME: &str = "branch rule";
    match (g, pr_rule) {
        (_, Some(true)) => met(
            NAME,
            format!("a ruleset requires a pull request on {branch} of {repo}"),
        ),
        (Guard::Protected, Some(false)) => missing(
            NAME,
            format!(
                "not confirmed: no rule found that requires a pull request (a classic rule may still require one). Fix: run `crewboard init` again as a repo admin, or check the rule of {branch} (docs/guides/branch-rule.md)"
            ),
        ),
        (Guard::Protected, None) => met(NAME, format!("a rule protects {branch} of {repo}")),
        (Guard::Open, _) => missing(
            NAME,
            format!(
                "nothing protects {branch} of {repo}: an agent can push AUTHORITY.md without a pull request. Fix: run `crewboard init` again as a repo admin (docs/guides/branch-rule.md)"
            ),
        ),
        (Guard::Unknown(why), _) => missing(
            NAME,
            format!(
                "not confirmed ({why}). Fix: check the rule of the default branch (docs/guides/branch-rule.md)"
            ),
        ),
    }
}

/// Is a CI check required on `branch`, as readiness counts it? Only a classic rule with an
/// explicit enforcement level that is not `off` and at least one check name, and a ruleset rule
/// `required_status_checks` or `workflows`, count. (The judgment of `done`,
/// [`crate::domain::ci::triggers::required_checks`], counts more: every rule that makes GitHub
/// wait.) `info` and `rules` are the answers of the branch and of its rules. Pure.
pub fn ci_required(
    branch: &str,
    info: Result<&Value, &ReadError>,
    rules: Result<&Value, &ReadError>,
) -> RequiredChecks {
    let mut unknown: Option<String> = None;
    match info {
        Ok(v) => match v.get("protected").and_then(Value::as_bool) {
            Some(true) => match v.pointer("/protection/required_status_checks") {
                Some(rsc) => {
                    let level = rsc.get("enforcement_level").and_then(Value::as_str);
                    let mut names: Vec<String> = Vec::new();
                    for key in ["contexts", "checks"] {
                        for c in rsc.get(key).and_then(Value::as_array).into_iter().flatten() {
                            let n = c
                                .as_str()
                                .or_else(|| c.get("context").and_then(Value::as_str))
                                .unwrap_or("?")
                                .to_string();
                            if !names.contains(&n) {
                                names.push(n);
                            }
                        }
                    }
                    if level.is_some_and(|l| l != "off") && !names.is_empty() {
                        return RequiredChecks::Required(format!(
                            "{branch} requires the status checks {}",
                            names.join(", ")
                        ));
                    }
                }
                None => {
                    unknown = Some(format!(
                        "branch {branch} is protected and its required status checks cannot be read"
                    ))
                }
            },
            Some(false) => {}
            None => unknown = Some(format!("the answer for branch {branch} has no `protected`")),
        },
        Err((s, m)) => unknown = Some(format!("branch {branch} cannot be read (HTTP {s}: {m})")),
    }
    match rules {
        Ok(v) => match v.as_array() {
            Some(a) => {
                if let Some(t) = a.iter().find_map(|r| {
                    r.get("type")
                        .and_then(Value::as_str)
                        .filter(|t| ["required_status_checks", "workflows"].contains(t))
                }) {
                    return RequiredChecks::Required(format!(
                        "a ruleset of {branch} has the rule {t}"
                    ));
                }
            }
            None => {
                unknown.get_or_insert(format!(
                    "the rules answer for branch {branch} is not a list"
                ));
            }
        },
        // the plan of the repo has no rulesets: none applies (the match of `judge_rules`)
        Err((403, m))
            if m.contains("Upgrade to GitHub") || m.contains("make this repository public") => {}
        Err((s, m)) => {
            unknown.get_or_insert(format!(
                "the rules of branch {branch} cannot be read (HTTP {s}: {m})"
            ));
        }
    }
    match unknown {
        Some(why) => RequiredChecks::Unknown(why),
        None => RequiredChecks::None,
    }
}

/// CI is a required check of the default branch, so a red or missing run stops a merge. With
/// `ci_mode: local` a local gate replaces CI, and the criterion holds.
pub fn judge_required_ci(a: Option<&Authority>, branch: &str, r: &RequiredChecks) -> Criterion {
    const NAME: &str = "required CI";
    if a.is_some_and(|a| a.ci_mode.is_local()) {
        return met(NAME, "ci_mode: local (a local gate replaces CI)");
    }
    match r {
        RequiredChecks::Required(why) => met(NAME, why.clone()),
        RequiredChecks::None => missing(
            NAME,
            format!(
                "{branch} requires no status check. Fix: require the CI checks in the branch protection or a ruleset (docs/guides/headless-setup.md#a-gate-ci-merge-has-no-human-review)"
            ),
        ),
        RequiredChecks::Unknown(why) => missing(
            NAME,
            format!("not confirmed ({why}). Fix: check the required checks of {branch}"),
        ),
    }
}

/// `max_rounds`: after that many failed verifies a ticket goes to the owner.
pub fn judge_round_limit(a: Option<&Authority>) -> Criterion {
    const NAME: &str = "round limit";
    match a {
        None => missing(NAME, NO_AUTHORITY),
        Some(Authority {
            max_rounds: Some(n),
            ..
        }) => met(NAME, format!("max_rounds: {n}")),
        Some(_) => missing(
            NAME,
            "no max_rounds: a ticket can fail verify without end. Fix: set max_rounds, for example 3 (docs/design/spec/tickets.md#round-limit)",
        ),
    }
}

/// `daily_digest`: the headless tick posts one status update per day, so the owner sees the
/// unattended work.
pub fn judge_digest(a: Option<&Authority>) -> Criterion {
    const NAME: &str = "daily digest";
    match a {
        None => missing(NAME, NO_AUTHORITY),
        Some(a) if a.daily_digest => met(NAME, "daily_digest: true"),
        Some(_) => missing(
            NAME,
            "off: nobody gets a daily summary of the unattended work. Fix: set daily_digest: true (docs/guides/headless-setup.md#one-digest-per-day)",
        ),
    }
}

/// The open tickets of the board and how many of them have a typed Gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GateShare {
    pub typed: usize,
    pub open: usize,
    /// Listed items that could not be read (deleted since the listing): not counted.
    pub unreadable: usize,
}

/// Count the open tickets among `items` (issue items of project `project` whose issue is open
/// and whose Status has not ended) and those whose Gate field is typed ([`Gate::parse`]: `ci`
/// or `checks: a, b`). The field is the unsigned copy of the Gate, good enough for a share.
pub fn gate_share(items: &[ItemSnapshot], project: u64) -> GateShare {
    let mut s = GateShare::default();
    for it in items {
        let ended = it
            .get(Field::Status)
            .and_then(Status::parse_board)
            .is_some_and(Status::ended);
        if it.item_type != "ISSUE"
            || it.issue_closed()
            || ended
            || it.project_number.is_some_and(|n| n != project)
        {
            continue;
        }
        s.open += 1;
        if it
            .get(Field::Gate)
            .is_some_and(|g| !matches!(Gate::parse(g), Gate::Text(_)))
        {
            s.typed += 1;
        }
    }
    s
}

/// The report: one line per criterion, the Gate share, and the count.
pub fn render(repo: &str, criteria: &[Criterion], share: Result<GateShare, String>) -> String {
    // every value is printed with a control character as `?`: a front matter or an error text
    // cannot move the cursor or color the terminal
    let mut out = format!("readiness of {} (read only)\n", printable(repo));
    for c in criteria {
        let mark = if c.ok { "ok     " } else { "missing" };
        writeln!(out, "{mark}  {}: {}", printable(c.name), printable(&c.text)).ok(); // writing to a String cannot fail
    }
    match share {
        Ok(s) => {
            let lost = if s.unreadable > 0 {
                format!(" ({} not readable)", s.unreadable)
            } else {
                String::new()
            };
            writeln!(
                out,
                "typed Gates: {} of {} open tickets{lost} (Gate `ci` or `checks: a, b`; `ticket new --gate-ci` writes one)",
                s.typed, s.open
            )
        }
        Err(e) => writeln!(out, "typed Gates: not read ({})", printable(&e)),
    }
    .ok(); // writing to a String cannot fail
    let ok = criteria.iter().filter(|c| c.ok).count();
    writeln!(out, "readiness: {ok} of {} criteria met", criteria.len()).ok(); // writing to a String cannot fail
    out
}

/// Read the open tickets of the board and count their typed Gates.
fn read_share(client: &Client, cfg: &BoardConfig) -> CbResult<GateShare> {
    let board = Board::load(client, &cfg.project_owner, cfg.project_number)?;
    let ids = board.list_item_ids(client)?;
    let read = board.read_items_tolerant(client, &ids)?;
    let unreadable = read.iter().filter(|i| i.is_none()).count();
    let items: Vec<ItemSnapshot> = read.into_iter().flatten().collect();
    Ok(GateShare {
        unreadable,
        ..gate_share(&items, board.number)
    })
}

/// Read what the criteria need and give the report.
pub fn report(client: &Client, cfg: &BoardConfig) -> String {
    let repo = cfg.main_repo();
    let text = fetch_authority_text(client, repo, &cfg.authority).map_err(|e| e.to_string());
    let (first, a) = judge_authority(
        &cfg.authority,
        text.as_ref().map(Option::as_deref).map_err(Clone::clone),
    );
    let f = crate::services::branch_guard::default_branch_facts(client, repo);
    let pr_rule = f.rules.as_ref().ok().and_then(rules_require_pr);
    let required = ci_required(&f.branch, f.info.as_ref(), f.rules.as_ref());
    let criteria = vec![
        first,
        judge_checks(a.as_ref()),
        judge_protected(&cfg.authority, a.as_ref()),
        judge_branch_rule(repo, &f.branch, &f.guard, pr_rule),
        judge_required_ci(a.as_ref(), &f.branch, &required),
        judge_round_limit(a.as_ref()),
        judge_digest(a.as_ref()),
    ];
    let share = read_share(client, cfg).map_err(|e| e.to_string());
    render(repo, &criteria, share)
}

/// `doctor --readiness`: the board config, a client, and the report.
pub fn run(g: &Global) -> CbResult<String> {
    let cfg = resolve_board_config(g)?;
    let client = new_client()?;
    Ok(report(&client, &cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn authority(front: &str) -> Authority {
        crate::authority::parse(&format!("---\n{front}---\n"))
            .unwrap()
            .unwrap()
    }

    fn item(kind: &str, state: Option<&str>, status: &str, gate: Option<&str>) -> ItemSnapshot {
        let mut fields = BTreeMap::new();
        fields.insert("Status".to_string(), status.to_string());
        if let Some(g) = gate {
            fields.insert("Gate".to_string(), g.to_string());
        }
        ItemSnapshot {
            archived: false,
            id: "PVTI_x".into(),
            updated_at: "2026-11-29T10:00:00Z".into(),
            item_type: kind.into(),
            project_number: Some(7),
            issue_state: state.map(str::to_string),
            fields,
        }
    }

    #[test]
    fn authority_is_met_only_with_valid_front_matter() {
        let (c, a) = judge_authority("AUTHORITY.md", Ok(Some("---\nmax_rounds: 3\n---\n")));
        assert!(c.ok, "{c:?}");
        assert_eq!(a.and_then(|a| a.max_rounds), Some(3));
        for read in [
            Ok(None),
            Ok(Some("no front matter")),
            Ok(Some("---\nmax_rounds: zero\n---\n")),
            Err("HTTP 500".to_string()),
        ] {
            let (c, a) = judge_authority("AUTHORITY.md", read.clone());
            assert!(!c.ok && a.is_none(), "{read:?}: {c:?}");
        }
    }

    #[test]
    fn checks_are_met_when_at_least_one_is_named() {
        let a = authority("checks:\n  - tests: cargo test\n");
        assert_eq!(judge_checks(Some(&a)), met("checks", "tests"));
        let c = judge_checks(Some(&authority("max_rounds: 2\n")));
        assert!(!c.ok && c.text.contains("Fix: add `checks:`"), "{c:?}");
        assert!(!judge_checks(None).ok);
    }

    #[test]
    fn protected_paths_must_be_set_and_cover_every_file_a_check_runs() {
        let a = authority("protected_paths: [scripts/]\nchecks:\n  - gate: scripts/gate.sh\n");
        assert!(judge_protected("AUTHORITY.md", Some(&a)).ok);
        // an interpreter that runs a protected script of the repo
        let a = authority("protected_paths: [scripts/]\nchecks:\n  - gate: bash scripts/gate.sh\n");
        assert!(judge_protected("AUTHORITY.md", Some(&a)).ok);
        // a check runs a script outside the protected paths
        let a = authority("protected_paths: [Cargo.toml]\nchecks:\n  - gate: scripts/gate.sh\n");
        let c = judge_protected("AUTHORITY.md", Some(&a));
        assert!(!c.ok && c.text.contains("scripts/gate.sh"), "{c:?}");
        // a program of the repo without a script ending counts too
        let a = authority("protected_paths: [Cargo.toml]\nchecks:\n  - unit: ./gradlew test\n");
        let c = judge_protected("AUTHORITY.md", Some(&a));
        assert!(!c.ok && c.text.contains("gradlew"), "{c:?}");
        // no protected paths at all
        let c = judge_protected("AUTHORITY.md", Some(&authority("max_rounds: 2\n")));
        assert!(
            !c.ok && c.text.contains("protected_paths is empty"),
            "{c:?}"
        );
        assert!(!judge_protected("AUTHORITY.md", None).ok);
    }

    #[test]
    fn a_check_that_runs_a_tool_of_the_host_is_not_confirmed() {
        for cmd in ["cargo test", "make test", "npm test", "python -m pytest"] {
            let a = authority(&format!(
                "checks:\n  - tests: {cmd}\n  - lint: scripts/lint.sh\nprotected_paths: [Cargo.toml, scripts/]\n"
            ));
            let c = judge_protected("AUTHORITY.md", Some(&a));
            assert_eq!(
                c,
                missing(
                    "protected paths",
                    "not confirmed: the inputs of check tests (for example the build and test files) are not verified; list them in protected_paths"
                ),
                "{cmd}"
            );
        }
        assert_eq!(check_entry_file(&["cargo".into(), "test".into()]), None);
        assert_eq!(
            check_entry_file(&["python".into(), "-m".into(), "pytest".into()]),
            None
        );
        assert_eq!(
            check_entry_file(&["./gradlew".into(), "test".into()]).as_deref(),
            Some("gradlew")
        );
    }

    #[test]
    fn the_branch_rule_is_met_by_a_pull_request_rule() {
        // a ruleset with a `pull_request` rule
        let c = judge_branch_rule("o/r", "main", &Guard::Protected, Some(true));
        assert!(c.ok && c.text.contains("requires a pull request"), "{c:?}");
        // protected, the rules are readable, and none requires a pull request
        let c = judge_branch_rule("o/r", "main", &Guard::Protected, Some(false));
        assert!(
            !c.ok
                && c.text.starts_with(
                    "not confirmed: no rule found that requires a pull request (a classic rule may still require one)"
                ),
            "{c:?}"
        );
        // protected, the rules are not readable: the protection counts as before
        assert!(judge_branch_rule("o/r", "main", &Guard::Protected, None).ok);
        let c = judge_branch_rule("o/r", "main", &Guard::Open, Some(false));
        assert!(!c.ok && c.text.contains("crewboard init"), "{c:?}");
        let c = judge_branch_rule("o/r", "main", &Guard::Unknown("HTTP 403".into()), None);
        assert!(
            !c.ok && c.text.contains("not confirmed (HTTP 403)"),
            "{c:?}"
        );
        // the rules answer that decides
        use serde_json::json;
        assert_eq!(
            rules_require_pr(&json!([{"type": "deletion"}, {"type": "pull_request"}])),
            Some(true)
        );
        assert_eq!(
            rules_require_pr(&json!([{"type": "deletion"}, {"type": "non_fast_forward"}])),
            Some(false)
        );
        assert_eq!(rules_require_pr(&json!({"message": "x"})), None);
    }

    #[test]
    fn readiness_counts_only_status_check_rules_as_required_ci() {
        use serde_json::json;
        let open = json!({"protected": false});
        let empty = json!([]);
        let req = |info: &Value, rules: &Value| ci_required("main", Ok(info), Ok(rules));
        for t in ["required_status_checks", "workflows"] {
            assert!(
                matches!(
                    req(&open, &json!([{"type": t}])),
                    RequiredChecks::Required(_)
                ),
                "{t}"
            );
        }
        // rules that make GitHub wait, but are no CI check
        for t in ["required_deployments", "code_scanning", "pull_request"] {
            assert_eq!(
                req(&open, &json!([{"type": t}])),
                RequiredChecks::None,
                "{t}"
            );
        }
        // classic: an explicit level that is not `off`, with a name
        let classic = |level: Option<&str>, contexts: Value| {
            let mut rsc = json!({"contexts": contexts, "checks": []});
            if let Some(l) = level {
                rsc["enforcement_level"] = json!(l);
            }
            json!({"protected": true, "protection": {"required_status_checks": rsc}})
        };
        assert!(matches!(
            req(&classic(Some("everyone"), json!(["ci"])), &empty),
            RequiredChecks::Required(_)
        ));
        for (level, contexts) in [
            (Some("off"), json!(["ci"])),
            (None, json!(["ci"])),
            (Some("everyone"), json!([])),
        ] {
            assert_eq!(
                req(&classic(level, contexts.clone()), &empty),
                RequiredChecks::None,
                "{level:?} {contexts}"
            );
        }
        // the plan has no rulesets: none applies
        let upgrade: ReadError = (
            403,
            "Upgrade to GitHub Pro or make this repository public to enable this feature.".into(),
        );
        assert_eq!(
            ci_required("main", Ok(&open), Err(&upgrade)),
            RequiredChecks::None
        );
        // answers that cannot tell
        let boom: ReadError = (500, "boom".into());
        assert!(matches!(
            ci_required("main", Ok(&open), Err(&boom)),
            RequiredChecks::Unknown(_)
        ));
        assert!(matches!(
            ci_required("main", Err(&boom), Ok(&empty)),
            RequiredChecks::Unknown(_)
        ));
        assert!(matches!(
            req(&json!({"protected": true}), &empty),
            RequiredChecks::Unknown(_)
        ));
    }

    #[test]
    fn required_ci_is_met_by_a_required_check_or_a_local_gate() {
        let a = authority("max_rounds: 2\n");
        let req = RequiredChecks::Required("ci".into());
        assert!(judge_required_ci(Some(&a), "main", &req).ok);
        assert!(!judge_required_ci(Some(&a), "main", &RequiredChecks::None).ok);
        let c = judge_required_ci(
            Some(&a),
            "main",
            &RequiredChecks::Unknown("HTTP 500".into()),
        );
        assert!(!c.ok && c.text.contains("HTTP 500"), "{c:?}");
        let local = authority("ci_mode: local\n");
        assert!(judge_required_ci(Some(&local), "main", &RequiredChecks::None).ok);
    }

    #[test]
    fn the_round_limit_and_the_digest_are_met_by_their_keys() {
        let on = authority("max_rounds: 3\ndaily_digest: true\n");
        let off = authority("daily_digest: false\n");
        assert_eq!(
            judge_round_limit(Some(&on)),
            met("round limit", "max_rounds: 3")
        );
        assert!(!judge_round_limit(Some(&off)).ok);
        assert!(!judge_round_limit(None).ok);
        assert!(judge_digest(Some(&on)).ok);
        assert!(!judge_digest(Some(&off)).ok);
        assert!(!judge_digest(None).ok);
    }

    #[test]
    fn the_share_counts_open_tickets_and_their_typed_gates() {
        let items = vec![
            item("ISSUE", Some("OPEN"), "Ready", Some("ci")),
            item("ISSUE", Some("OPEN"), "Review", Some("checks: tests, fmt")),
            item("ISSUE", Some("OPEN"), "Backlog", Some("the page loads")),
            item("ISSUE", Some("OPEN"), "In Progress", None),
            // not open: ended, closed, an agent item
            item("ISSUE", Some("OPEN"), "Done", Some("ci")),
            item("ISSUE", Some("OPEN"), "Dropped", Some("ci")),
            item("ISSUE", Some("CLOSED"), "Review", Some("ci")),
            item("DRAFT_ISSUE", None, "", None),
        ];
        assert_eq!(
            gate_share(&items, 7),
            GateShare {
                typed: 2,
                open: 4,
                unreadable: 0
            }
        );
        // an item of another project does not count
        assert_eq!(gate_share(&items, 8), GateShare::default());
    }

    #[test]
    fn the_report_counts_the_criteria_met() {
        let c = [met("a", "x"), missing("b", "y. Fix: z")];
        let share = GateShare {
            typed: 7,
            open: 10,
            unreadable: 0,
        };
        let out = render("o/r", &c, Ok(share));
        assert!(out.contains("ok       a: x\n"), "{out}");
        assert!(out.contains("missing  b: y. Fix: z\n"), "{out}");
        assert!(out.contains("typed Gates: 7 of 10 open tickets"), "{out}");
        assert!(out.ends_with("readiness: 1 of 2 criteria met\n"), "{out}");
        let out = render("o/r", &c, Err("HTTP 502".into()));
        assert!(out.contains("typed Gates: not read (HTTP 502)"), "{out}");
        let lost = GateShare {
            unreadable: 2,
            ..share
        };
        let out = render("o/r", &c, Ok(lost));
        assert!(
            out.contains("typed Gates: 7 of 10 open tickets (2 not readable) (Gate"),
            "{out}"
        );
    }

    #[test]
    fn a_control_character_in_a_value_prints_as_a_question_mark() {
        let a = authority("protected_paths: [\"a\u{1b}[31m/\"]\n");
        let c = judge_protected("AUTHORITY.md", Some(&a));
        let out = render("o/r", &[c], Err("bad\u{7}".into()));
        assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
        assert!(
            out.contains("ok       protected paths: a?[31m/\n"),
            "{out:?}"
        );
        assert!(out.contains("not read (bad?)"), "{out:?}");
    }
}
