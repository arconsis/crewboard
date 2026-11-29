//! `doctor --readiness` (docs/guides/owner.md#readiness): how ready the main repo is to run as a
//! software factory with crewboard. Read only: it writes nothing to GitHub, the board or the
//! config, and its exit is 0 whatever it finds.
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
use crate::domain::branch_guard::Guard;
use crate::domain::ci::triggers::RequiredChecks;
use crate::error::CbResult;
use crate::github::Client;
use crate::headless::Gate;
use crate::items::ItemSnapshot;
use crate::rules::fields::Field;
use crate::rules::status::Status;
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

/// `protected_paths` lists the files that define CI and tests, and each file that a check runs
/// is protected (the matcher of [`crate::rules::protected`]). The check definitions themselves
/// live in AUTHORITY.md, which is always protected.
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
    let open = unprotected_check_files(authority_file, a);
    if !open.is_empty() {
        return missing(
            NAME,
            format!(
                "checks run files that no protected path covers: {}. Fix: add them to protected_paths",
                open.join(", ")
            ),
        );
    }
    met(NAME, a.protected_paths.join(", "))
}

/// The rule that `init` creates on the default branch: something protects the branch from a
/// direct push. The token of a reader cannot see whether the rule requires a pull request, so a
/// protected branch counts; an answer that cannot tell does not.
pub fn judge_branch_rule(repo: &str, branch: &str, g: &Guard) -> Criterion {
    const NAME: &str = "branch rule";
    match g {
        Guard::Protected => met(NAME, format!("a rule protects {branch} of {repo}")),
        Guard::Open => missing(
            NAME,
            format!(
                "nothing protects {branch} of {repo}: an agent can push AUTHORITY.md without a pull request. Fix: run `crewboard init` again as a repo admin (docs/guides/branch-rule.md)"
            ),
        ),
        Guard::Unknown(why) => missing(
            NAME,
            format!(
                "not confirmed ({why}). Fix: check the rule of the default branch (docs/guides/branch-rule.md)"
            ),
        ),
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
        RequiredChecks::Required(_) => met(NAME, format!("{branch} requires a status check")),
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
    let mut out = format!("readiness of {repo} (read only)\n");
    for c in criteria {
        let mark = if c.ok { "ok     " } else { "missing" };
        writeln!(out, "{mark}  {}: {}", c.name, c.text).ok(); // writing to a String cannot fail
    }
    match share {
        Ok(s) => writeln!(
            out,
            "typed Gates: {} of {} open tickets (Gate `ci` or `checks: a, b`; `ticket new --gate-ci` writes one)",
            s.typed, s.open
        ),
        Err(e) => writeln!(out, "typed Gates: not read ({e})"),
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
    let items: Vec<ItemSnapshot> = board
        .read_items_tolerant(client, &ids)?
        .into_iter()
        .flatten()
        .collect();
    Ok(gate_share(&items, board.number))
}

/// Read what the criteria need and give the report.
pub fn report(client: &Client, cfg: &BoardConfig) -> String {
    let repo = cfg.main_repo();
    let text = fetch_authority_text(client, repo, &cfg.authority).map_err(|e| e.to_string());
    let (first, a) = judge_authority(
        &cfg.authority,
        text.as_ref().map(Option::as_deref).map_err(Clone::clone),
    );
    let (branch, guard, required) =
        crate::services::branch_guard::default_branch_facts(client, repo);
    let criteria = vec![
        first,
        judge_checks(a.as_ref()),
        judge_protected(&cfg.authority, a.as_ref()),
        judge_branch_rule(repo, &branch, &guard),
        judge_required_ci(a.as_ref(), &branch, &required),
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
        // a check runs a script outside the protected paths
        let a = authority("protected_paths: [Cargo.toml]\nchecks:\n  - gate: scripts/gate.sh\n");
        let c = judge_protected("AUTHORITY.md", Some(&a));
        assert!(!c.ok && c.text.contains("scripts/gate.sh"), "{c:?}");
        // no protected paths at all
        let c = judge_protected("AUTHORITY.md", Some(&authority("max_rounds: 2\n")));
        assert!(
            !c.ok && c.text.contains("protected_paths is empty"),
            "{c:?}"
        );
        assert!(!judge_protected("AUTHORITY.md", None).ok);
    }

    #[test]
    fn the_branch_rule_is_met_only_when_a_rule_shows() {
        assert!(judge_branch_rule("o/r", "main", &Guard::Protected).ok);
        let c = judge_branch_rule("o/r", "main", &Guard::Open);
        assert!(!c.ok && c.text.contains("crewboard init"), "{c:?}");
        let c = judge_branch_rule("o/r", "main", &Guard::Unknown("HTTP 403".into()));
        assert!(
            !c.ok && c.text.contains("not confirmed (HTTP 403)"),
            "{c:?}"
        );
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
        assert_eq!(gate_share(&items, 7), GateShare { typed: 2, open: 4 });
        // an item of another project does not count
        assert_eq!(gate_share(&items, 8), GateShare::default());
    }

    #[test]
    fn the_report_counts_the_criteria_met() {
        let c = [met("a", "x"), missing("b", "y. Fix: z")];
        let out = render("o/r", &c, Ok(GateShare { typed: 7, open: 10 }));
        assert!(out.contains("ok       a: x\n"), "{out}");
        assert!(out.contains("missing  b: y. Fix: z\n"), "{out}");
        assert!(out.contains("typed Gates: 7 of 10 open tickets"), "{out}");
        assert!(out.ends_with("readiness: 1 of 2 criteria met\n"), "{out}");
        let out = render("o/r", &c, Err("HTTP 502".into()));
        assert!(out.contains("typed Gates: not read (HTTP 502)"), "{out}");
    }
}
