//! The evidence of a `done` message and the verify result of the coordinator. A `done` carries no
//! act of its own: [`parse_evidence`] reads its lines.

use super::verify_fail::{VerifyFailure, failed_line};
use super::{VERIFY_PREFIX, kv};

/// The `ci:` value of evidence that holds a local gate instead of a CI run.
pub const LOCAL_GATE_CI: &str = "local-gate";

/// The first word of a local-run line that the tool wrote itself after it ran the checks
/// (`verify --run-check`). A typed `--local-run` text must not start with it.
pub const TOOL_RUN_PREFIX: &str = "tool-run ";

/// Does a passed verify carry a local-run line that the tool wrote (`verify --run-check`)?
pub fn is_tool_run_verify(body: &str) -> bool {
    super::kv(body, "coordinator-local-gate").is_some_and(|t| t.starts_with(TOOL_RUN_PREFIX))
}

/// What a local-run line of the tool says about its checks: every check of the line exited 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRun {
    /// The names of the checks, in the order of the line. Empty: the line names only the count
    /// of the checks (`40 checks rc=0`, the short form of a line that is too long).
    pub names: Vec<String>,
    /// The line has the clause `; red at <sha12>`: every check of the run failed on that commit
    /// first (`--must-fail-at`).
    pub red: bool,
    /// The tested commit (`clean checkout of <sha12>`), in lower case. `None`: the line has no
    /// such clause.
    pub sha: Option<String>,
    /// The clause `; isolation sandbox(<words>)`: the checks ran in a sandbox, and the words
    /// name it (`landlock 8, TCP off`). `None`: the line has no such clause (the level `none`, or
    /// a binary older than the clause).
    pub isolation: Option<String>,
}

/// Read a local-run line that the tool wrote: `tool-run <host>: <name> rc=0 <n>s, ...; red at
/// <sha12>; clean checkout of <sha12>; logs <dir>`. `None`: the text is no such line. A name
/// has the form of a check name of `AUTHORITY.md` (lower-case letters, digits and `-`). A line
/// with a name of another form is no such line: the tool never writes one.
pub fn parse_tool_run(text: &str) -> Option<ToolRun> {
    let (_host, rest) = text.strip_prefix(TOOL_RUN_PREFIX)?.split_once(": ")?;
    let mut parts = rest.split("; ");
    let results = parts.next()?;
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    let (mut red, mut sha, mut isolation) = (false, None, None);
    for p in parts {
        if let Some(w) = p
            .strip_prefix("isolation sandbox(")
            .and_then(|r| r.strip_suffix(')'))
            .filter(|w| !w.is_empty())
        {
            isolation.get_or_insert_with(|| w.to_string());
        }
        red |= p.strip_prefix("red at ").is_some_and(hex);
        if let Some(s) = p.strip_prefix("clean checkout of ").filter(|s| hex(s)) {
            sha.get_or_insert_with(|| s.to_ascii_lowercase());
        }
    }
    let name_of = |item: &str| {
        let (name, result) = item.split_once(" rc=")?;
        let ok = !name.is_empty()
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        (ok && result.starts_with(|c: char| c.is_ascii_digit())).then(|| name.to_string())
    };
    let items: Vec<&str> = results.split(", ").collect();
    let names: Option<Vec<String>> = items.iter().map(|i| name_of(i)).collect();
    match names {
        Some(names) => Some(ToolRun {
            names,
            red,
            sha,
            isolation,
        }),
        // the short form: `<n> checks rc=0`
        None => {
            let count = results.strip_suffix(" checks rc=0")?;
            (!count.is_empty() && count.bytes().all(|b| b.is_ascii_digit())).then_some(ToolRun {
                names: Vec::new(),
                red,
                sha,
                isolation,
            })
        }
    }
}

/// The evidence lines of a `done` message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceMsg {
    pub pr: String,
    pub sha: String,
    pub ci: String,
    /// `workflow-runs, statuses; unreadable: check-runs`: which CI sources were read.
    pub ci_sources: Option<String>,
    /// `counted: 9002 (push, success); information only: 9010 (schedule, failure)`: which CI
    /// runs counted (spec/ci#which-ci-runs-count).
    pub ci_runs: Option<String>,
    /// `host-a: make test rc=0, log /tmp/gate.log`: the local gate of the dev, when `ci` is
    /// [`LOCAL_GATE_CI`] (spec/ci#local-run-ci_mode-local).
    pub local_gate: Option<String>,
}

/// The line of a local-gate `done` that names the owner decision.
pub const LOCAL_GATE_OWNER_LINE: &str = "CI off by owner decision (AUTHORITY.md ci_mode: local)";

/// Is this evidence a local gate (no CI run)?
pub fn is_local_gate(e: &EvidenceMsg) -> bool {
    e.ci == LOCAL_GATE_CI
}

pub fn done_body(e: &EvidenceMsg, note: &str) -> String {
    let sources = e
        .ci_sources
        .as_ref()
        .map(|s| format!("ci-sources: {s}\n"))
        .unwrap_or_default();
    let runs = e
        .ci_runs
        .as_ref()
        .map(|s| format!("ci-runs: {s}\n"))
        .unwrap_or_default();
    let local = match (&e.local_gate, is_local_gate(e)) {
        (Some(t), true) => format!("local-gate: {t}\n{LOCAL_GATE_OWNER_LINE}\n"),
        _ => String::new(),
    };
    format!(
        "Done. Evidence follows.\npr: {}\nsha: {}\nci: {}\n{sources}{runs}{local}{}",
        e.pr, e.sha, e.ci, note
    )
}

pub fn parse_evidence(body: &str) -> Option<EvidenceMsg> {
    Some(EvidenceMsg {
        pr: kv(body, "pr")?,
        sha: kv(body, "sha")?,
        ci: kv(body, "ci")?,
        ci_sources: kv(body, "ci-sources"),
        ci_runs: kv(body, "ci-runs"),
        local_gate: kv(body, "local-gate"),
    })
}

/// The first line of a verify result: `verify: pass` or `verify: fail`.
pub fn verify_head(pass: bool) -> String {
    format!("{VERIFY_PREFIX} {}", if pass { "pass" } else { "fail" })
}

/// The body of a verify result (`kind=report`, `re` = the `done` message).
pub fn verify_body(
    pass: bool,
    e: &EvidenceMsg,
    head_now: &str,
    failures: &[VerifyFailure],
    note: &str,
    case: Option<&str>,
    coordinator_local_gate: Option<&str>,
) -> String {
    let mut s = format!(
        "{}\npr: {}\nsha: {}\nhead_now: {}\nci: {}\n",
        verify_head(pass),
        e.pr,
        e.sha,
        head_now,
        e.ci
    );
    if let Some(src) = &e.ci_sources {
        s.push_str(&format!("ci-sources: {src}\n"));
    }
    if let Some(runs) = &e.ci_runs {
        s.push_str(&format!("ci-runs: {runs}\n"));
    }
    // spec/ci#local-run-ci_mode-local: the gate of the dev and the check of the coordinator.
    if let (true, Some(t)) = (is_local_gate(e), &e.local_gate) {
        s.push_str(&format!("local-gate: {t}\n"));
    }
    if let Some(t) = coordinator_local_gate {
        s.push_str(&format!("coordinator-local-gate: {t}\n"));
    }
    for f in failures {
        s.push_str(&failed_line(f));
    }
    if let Some(c) = case {
        s.push_str(&format!("case: {c}\n"));
    }
    if !note.trim().is_empty() {
        s.push_str(&format!("note: {}\n", note.trim()));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(names: &[&str], red: bool, sha: Option<&str>) -> Option<ToolRun> {
        Some(ToolRun {
            names: names.iter().map(|n| n.to_string()).collect(),
            red,
            sha: sha.map(str::to_string),
            isolation: None,
        })
    }

    #[test]
    fn a_tool_run_line_names_its_isolation_when_it_ran_in_a_sandbox() {
        let t = "tool-run host-a: tests rc=0 3s; isolation sandbox(landlock 8, TCP off); clean checkout of fedcba987654; logs /s/x";
        let r = parse_tool_run(t).unwrap();
        assert_eq!(r.isolation.as_deref(), Some("landlock 8, TCP off"));
        assert_eq!(r.sha.as_deref(), Some("fedcba987654"));
        let short = "tool-run host-a: 40 checks rc=0; isolation sandbox(landlock 8, TCP on); clean checkout of fedcba987654";
        assert_eq!(
            parse_tool_run(short).unwrap().isolation.as_deref(),
            Some("landlock 8, TCP on")
        );
        // no clause, or an empty one: no isolation
        for t in [
            "tool-run host-a: tests rc=0 3s; clean checkout of fedcba987654",
            "tool-run host-a: tests rc=0 3s; isolation sandbox(); clean checkout of fedcba987654",
            "tool-run host-a: tests rc=0 3s; isolation none; clean checkout of fedcba987654",
        ] {
            assert_eq!(parse_tool_run(t).unwrap().isolation, None, "{t}");
        }
    }

    #[test]
    fn a_tool_run_line_names_its_checks_its_red_proof_and_its_commit() {
        let p = parse_tool_run;
        let sha = Some("fedcba987654");
        assert_eq!(
            p(
                "tool-run host-a: tests rc=0 12s, lint-2 rc=0 3s; clean checkout of FEDCBA987654; logs /s/x"
            ),
            run(&["tests", "lint-2"], false, sha)
        );
        assert_eq!(
            p(
                "tool-run host-a: tests rc=0 12s; red at 0123456789ab; clean checkout of fedcba987654"
            ),
            run(&["tests"], true, sha)
        );
        // the short form names the count only
        assert_eq!(
            p(
                "tool-run host-a: 40 checks rc=0; red at 0123456789ab; clean checkout of fedcba987654"
            ),
            run(&[], true, sha)
        );
        assert_eq!(
            p("tool-run host-a: 40 checks rc=0; clean checkout of fedcba987654"),
            run(&[], false, sha)
        );
        // no clause of the commit
        assert_eq!(
            p("tool-run host-a: tests rc=0 1s"),
            run(&["tests"], false, None)
        );
        // no line of the tool: a typed text, the stand-in, a bad name
        for text in [
            "host-a: make test rc=0, log /tmp/x.log",
            "tool-run: the checks have not run yet",
            "tool-run host-a: Tests rc=0 1s; clean checkout of abc",
            "tool-run host-a: make test rc=0 1s; clean checkout of abc",
            "tool-run host-a: tests rc=0 1s, Lint rc=0 1s; clean checkout of abc",
            "tool-run host-a:  checks rc=0; clean checkout of abc",
        ] {
            assert_eq!(p(text), None, "{text}");
        }
        // a red clause without a sha is no red proof
        assert_eq!(
            p("tool-run host-a: tests rc=0 1s; red at ; clean checkout of abc"),
            run(&["tests"], false, Some("abc"))
        );
    }
}
