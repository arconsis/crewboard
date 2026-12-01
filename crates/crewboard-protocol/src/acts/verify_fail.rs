//! The failures of a verify result: the `failed:` lines that `verify` writes, and the class of
//! each line.
//!
//! `verify` builds every `failed:` line from a [`VerifyFailure`], and `retro` reads the class of
//! a line back with [`fail_class_of`]. Both use the texts of this file, so the writer and the
//! reader cannot drift apart. A new failure is a new variant: [`VerifyFailure::class`] has no
//! catch-all arm, so it does not compile until the variant has a class, and the test
//! `every_failure_text_reads_back_as_its_class` fails when the text of the variant does not read
//! back as that class.

use std::fmt;

/// The class of one failure of a verify result. The classes other than `Review` and `Other` are
/// machine classes: the CLI found the failure. `Review` is the judgment of the coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FailClass {
    /// The PR head is not the commit of the evidence any more.
    HeadMoved,
    /// The PR is closed without a merge.
    PrClosed,
    /// The PR is not in a repo of the initiative.
    PrRepo,
    /// The evidence says `ci: none`, the ticket does not.
    CiNoneUndeclared,
    /// A local gate without its line, or on a board that needs CI.
    LocalGate,
    /// A finding about a named CI run of the evidence.
    CiEvidence,
    /// No CI run counts for the commit.
    CiMissing,
    /// CI is not green.
    CiRed,
    /// CI cannot be read.
    CiUnreadable,
    /// The Gate check of the coordinator failed (`verify --fail`): free text.
    Review,
    /// A text that no class of this build knows (an older or a newer build wrote it).
    Other,
}

impl FailClass {
    /// Every class, in the order of a report.
    pub const ALL: [FailClass; 11] = [
        FailClass::Review,
        FailClass::HeadMoved,
        FailClass::CiRed,
        FailClass::CiMissing,
        FailClass::CiEvidence,
        FailClass::CiUnreadable,
        FailClass::CiNoneUndeclared,
        FailClass::LocalGate,
        FailClass::PrClosed,
        FailClass::PrRepo,
        FailClass::Other,
    ];

    /// The word of the class in a report.
    pub fn word(self) -> &'static str {
        match self {
            FailClass::HeadMoved => "head-moved",
            FailClass::PrClosed => "pr-closed",
            FailClass::PrRepo => "pr-repo",
            FailClass::CiNoneUndeclared => "ci-none-undeclared",
            FailClass::LocalGate => "local-gate",
            FailClass::CiEvidence => "ci-evidence",
            FailClass::CiMissing => "ci-missing",
            FailClass::CiRed => "ci-red",
            FailClass::CiUnreadable => "ci-unreadable",
            FailClass::Review => "review",
            FailClass::Other => "other",
        }
    }
}

const PR_REPO_SUFFIX: &str = " is not in a repo of the initiative";
const PR_CLOSED: &str = "the PR is closed without a merge";
const HEAD_MOVED_PREFIX: &str = "PR head moved: ";
const CI_NONE_UNDECLARED: &str =
    "the evidence says 'ci: none' but the ticket body does not declare 'CI: none'";
const LOCAL_GATE_MISSING: &str = "the done message has no local-gate line [local-gate-missing]";
const LOCAL_GATE_NOT_ENABLED: &str = "the evidence is a local gate, but AUTHORITY.md ci_mode is ci: it needs CI. The dev agent runs `crewboard done` again with a CI run of the head [local-gate-not-enabled]";
const NO_COUNTED_RUN_PREFIX: &str = "no counted CI run for ";
const NO_RUN_PREFIX: &str = "no CI run for ";
const CI_OF_PREFIX: &str = "CI of ";
const NOT_GREEN_INFIX: &str = " is not green: ";
/// The start of the text in every build. This build goes on with ` (<why>) and ...`; builds
/// before it wrote `CI cannot be read: <why>`, and their signed results are still on boards.
const CI_UNREADABLE_PREFIX: &str = "CI cannot be read";
const GATE_CHECK_PREFIX: &str = "Gate check by the coordinator: ";

/// One failure of a verify result. [`fmt::Display`] gives the text of its `failed:` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyFailure {
    /// The PR `repo#number` is not in a repo of the initiative.
    PrOutsideInitiative { repo: String, number: u64 },
    /// The PR is closed without a merge.
    PrClosed,
    /// The evidence names `evidence_sha`, the PR head is `head_now`.
    HeadMoved {
        evidence_sha: String,
        head_now: String,
    },
    /// The evidence says `ci: none`, the ticket body does not declare it.
    CiNoneUndeclared,
    /// The `done` of a local gate has no `local-gate:` line.
    LocalGateMissing,
    /// The evidence is a local gate, the board needs CI.
    LocalGateNotEnabled,
    /// A finding about a CI run that the evidence names: the message and the rule id.
    CiFinding { message: String, rule: String },
    /// Only runs that are information exist for `sha`. `cause` is the hint for the dev agent.
    NoCountedCiRun {
        sha: String,
        info: Vec<String>,
        cause: String,
    },
    /// No CI run exists for `sha`. `not_accepted`: why the head is not accepted as paths-ignored.
    NoCiRun {
        sha: String,
        not_accepted: Option<String>,
        cause: String,
    },
    /// The CI of `sha` is not green: the runs that are red.
    CiNotGreen { sha: String, red: Vec<String> },
    /// CI cannot be read, and the ticket does not declare `CI: none`.
    CiUnreadable { why: String },
    /// The Gate check of the coordinator failed: the note of `verify --fail`.
    GateCheck { note: String },
}

impl VerifyFailure {
    /// The class of this failure. No catch-all arm: a new variant needs a class.
    pub fn class(&self) -> FailClass {
        match self {
            VerifyFailure::PrOutsideInitiative { .. } => FailClass::PrRepo,
            VerifyFailure::PrClosed => FailClass::PrClosed,
            VerifyFailure::HeadMoved { .. } => FailClass::HeadMoved,
            VerifyFailure::CiNoneUndeclared => FailClass::CiNoneUndeclared,
            VerifyFailure::LocalGateMissing | VerifyFailure::LocalGateNotEnabled => {
                FailClass::LocalGate
            }
            VerifyFailure::CiFinding { .. } => FailClass::CiEvidence,
            VerifyFailure::NoCountedCiRun { .. } | VerifyFailure::NoCiRun { .. } => {
                FailClass::CiMissing
            }
            VerifyFailure::CiNotGreen { .. } => FailClass::CiRed,
            VerifyFailure::CiUnreadable { .. } => FailClass::CiUnreadable,
            VerifyFailure::GateCheck { .. } => FailClass::Review,
        }
    }
}

impl fmt::Display for VerifyFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VerifyFailure::PrOutsideInitiative { repo, number } => {
                write!(f, "PR {repo}#{number}{PR_REPO_SUFFIX}")
            }
            VerifyFailure::PrClosed => f.write_str(PR_CLOSED),
            VerifyFailure::HeadMoved {
                evidence_sha,
                head_now,
            } => write!(
                f,
                "{HEAD_MOVED_PREFIX}the evidence says {evidence_sha}, the PR head is {head_now} now"
            ),
            VerifyFailure::CiNoneUndeclared => f.write_str(CI_NONE_UNDECLARED),
            VerifyFailure::LocalGateMissing => f.write_str(LOCAL_GATE_MISSING),
            VerifyFailure::LocalGateNotEnabled => f.write_str(LOCAL_GATE_NOT_ENABLED),
            VerifyFailure::CiFinding { message, rule } => write!(f, "{message} [{rule}]"),
            VerifyFailure::NoCountedCiRun { sha, info, cause } => write!(
                f,
                "{NO_COUNTED_RUN_PREFIX}{sha}: only runs that are information (not push or pull_request): {}. Name a run that is part of the Gate with `--run <id>`. {cause}",
                info.join(", ")
            ),
            VerifyFailure::NoCiRun {
                sha,
                not_accepted,
                cause,
            } => write!(
                f,
                "{NO_RUN_PREFIX}{sha}.{} {cause}",
                match not_accepted {
                    Some(why) => format!(" Not accepted as paths-ignored: {why}."),
                    None => String::new(),
                }
            ),
            VerifyFailure::CiNotGreen { sha, red } => {
                write!(f, "{CI_OF_PREFIX}{sha}{NOT_GREEN_INFIX}{}", red.join("; "))
            }
            VerifyFailure::CiUnreadable { why } => write!(
                f,
                "{CI_UNREADABLE_PREFIX} ({why}) and the ticket does not declare 'CI: none' [evidence-ci-unreadable]"
            ),
            VerifyFailure::GateCheck { note } => write!(f, "{GATE_CHECK_PREFIX}{note}"),
        }
    }
}

/// The class of the text of one `failed:` line (without the key). The fixed texts decide first;
/// a text that only ends with a rule id in brackets is a CI finding; any other text is
/// [`FailClass::Other`].
pub fn fail_class_of(text: &str) -> FailClass {
    let t = text.trim();
    if t.starts_with(GATE_CHECK_PREFIX.trim_end()) {
        FailClass::Review
    } else if t.starts_with(HEAD_MOVED_PREFIX.trim_end()) {
        FailClass::HeadMoved
    } else if t == PR_CLOSED {
        FailClass::PrClosed
    } else if t.starts_with("PR ") && t.ends_with(PR_REPO_SUFFIX) {
        FailClass::PrRepo
    } else if t == CI_NONE_UNDECLARED {
        FailClass::CiNoneUndeclared
    } else if t == LOCAL_GATE_MISSING || t == LOCAL_GATE_NOT_ENABLED {
        FailClass::LocalGate
    } else if t.starts_with(NO_COUNTED_RUN_PREFIX) || t.starts_with(NO_RUN_PREFIX) {
        FailClass::CiMissing
    } else if t.starts_with(CI_OF_PREFIX) && t.contains(NOT_GREEN_INFIX) {
        FailClass::CiRed
    } else if t.starts_with(CI_UNREADABLE_PREFIX) {
        FailClass::CiUnreadable
    } else if ends_with_rule_id(t) {
        FailClass::CiEvidence
    } else {
        FailClass::Other
    }
}

/// Does the text end with ` [<rule id>]`, a rule id in kebab case?
fn ends_with_rule_id(t: &str) -> bool {
    t.strip_suffix(']')
        .and_then(|rest| rest.rsplit_once(" ["))
        .is_some_and(|(_, id)| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// The key of a failure line of a verify result.
const FAILED_KEY: &str = "failed";

/// The line `failed: <text>` of one failure, with its line end: the one writer of the line, for
/// the signed result and for the answer that `verify` prints.
///
/// A failure text is one line: its parts come from CI and from the PR (job names, messages of
/// the API), and a line break in one would start a line that reads as a key of the result
/// (`case:`, `verify:`). The note of a failed Gate check is the text of the coordinator; it keeps
/// its lines, and `verify` takes no note with a line of a key that the tool writes.
pub fn failed_line(f: &VerifyFailure) -> String {
    let text = f.to_string();
    let text = match f {
        VerifyFailure::GateCheck { .. } => text,
        _ => text.replace(['\r', '\n'], " "),
    };
    format!("{FAILED_KEY}: {text}\n")
}

/// The text of every `failed:` line of a verify result, in order.
pub fn failed_lines(body: &str) -> Vec<&str> {
    body.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k == FAILED_KEY).then(|| v.trim())
        })
        .collect()
}

/// The first words of the failure note that `tick` writes for a check of the tool that failed
/// (`verify --run-check` in an unattended run). The name of the check follows.
pub const TOOL_CHECK_NOTE: &str = "the tool ran the checks of the Gate: check ";

/// The tag of a review fail: what kind of fault it is, in one word. The coordinator starts the
/// note of `verify --fail` with it in brackets (`[formatter] cargo fmt was not run`): lower-case
/// letters, digits and `-`, at most 24. A failed check of the tool has the tag `check-<name>`;
/// a check that passed and then failed on the same commit has the tag [`FLAKY_TAG`].
/// `None`: the fail is no review fail, or its note has no tag. `retro` counts by this word.
pub fn review_tag(body: &str) -> Option<String> {
    let note = gate_check_note(body)?;
    if note.starts_with(TOOL_CHECK_NOTE) {
        return tool_check_failed(body).map(|f| {
            if f.flaky {
                FLAKY_TAG.to_string()
            } else {
                format!("check-{}", f.name)
            }
        });
    }
    let tag = note.strip_prefix('[')?.split_once(']')?.0;
    is_review_tag(tag).then(|| tag.to_string())
}

/// The longest tag of a review fail.
pub const MAX_REVIEW_TAG: usize = 24;

/// Is `tag` a word that [`review_tag`] can give? Lower-case letters, digits and `-`, 1 to
/// [`MAX_REVIEW_TAG`] bytes. `rules:` of AUTHORITY.md names its tags with the same syntax.
pub fn is_review_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_REVIEW_TAG
        && tag
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The note of the first failed Gate check of a verify result, without its leading spaces.
fn gate_check_note(body: &str) -> Option<&str> {
    Some(
        failed_lines(body)
            .into_iter()
            .find_map(|l| l.strip_prefix(GATE_CHECK_PREFIX))?
            .trim_start(),
    )
}

/// The review-fail tag of a check of the tool that passed and then failed on the same commit
/// (`check_passes` of AUTHORITY.md, spec/ci#a-check-that-must-pass-more-than-once). It does not
/// start with `check-`, so no check name can make it.
pub const FLAKY_TAG: &str = "flaky-check";

/// The words in the failure text of a check of the tool that mark it as flaky: an earlier run on
/// the same commit passed. They follow the brackets after the commit, before `. Log: `.
pub const FLAKY_MARK: &str = ", flaky (";

/// The flaky clause of the failure text of a check: `passed` runs passed of `of` that must pass,
/// then the run `failed_at` failed. The one writer of [`FLAKY_MARK`].
pub fn flaky_clause(passed: u32, of: u32, failed_at: u32) -> String {
    format!("{FLAKY_MARK}passed {passed} of {of} runs, failed at run {failed_at})")
}

/// How a check of the tool ended on the tested commit, as the note of `tick` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckEnd {
    /// `exited <rc>`.
    Exited(i32),
    /// Any other text: the time limit stopped the check (`ran longer than its limit ...`).
    Stopped,
}

/// A check of the tool that did not pass, from the note that `tick` writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCheckFail {
    /// The name of the check: lower-case letters, digits and `-`.
    pub name: String,
    pub end: CheckEnd,
    /// The tested commit (`on a clean checkout of <sha>`), in lower case. `None`: the note has
    /// no such words.
    pub sha: Option<String>,
    /// An earlier run of the check on the same commit passed ([`FLAKY_MARK`] after the commit).
    /// A note of a tool before `check_passes` never has it.
    pub flaky: bool,
}

impl ToolCheckFail {
    /// The check failed on the commit: it exited by itself with a code that is not 0 and not
    /// the code of a signal or of a program that a shell could not run or find
    /// ([`exit_by_signal`], [`exit_not_started`]). A stop at the time limit, a signal and such a
    /// code show nothing about the commit.
    pub fn failed(&self) -> bool {
        matches!(self.end, CheckEnd::Exited(rc)
            if rc != 0 && !exit_by_signal(rc) && !exit_not_started(rc))
    }
}

/// Is the exit code the one of a child that a signal ended (128 + the number of the signal, as
/// the runner of the checks reports it)? A check that exits with such a code by itself reads the
/// same.
pub fn exit_by_signal(rc: i32) -> bool {
    (129..=192).contains(&rc)
}

/// Is the exit code the one of a shell that could not run (126) or find (127) a program?
pub fn exit_not_started(rc: i32) -> bool {
    rc == 126 || rc == 127
}

/// The check of the tool that did not pass, when the note of the failed Gate check is the one
/// that `tick` writes ([`TOOL_CHECK_NOTE`]). `None` for any other fail.
pub fn tool_check_failed(body: &str) -> Option<ToolCheckFail> {
    let rest = gate_check_note(body)?.strip_prefix(TOOL_CHECK_NOTE)?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    if name.is_empty() {
        return None;
    }
    let after = &rest[name.len()..];
    let end = after
        .strip_prefix(" exited ")
        .and_then(|t| {
            let code: String = t
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            code.parse().ok()
        })
        .map_or(CheckEnd::Stopped, CheckEnd::Exited);
    let at_sha = after.split_once(" on a clean checkout of ").map(|(_, t)| t);
    let sha = at_sha.and_then(|t| {
        let sha: String = t.chars().take_while(char::is_ascii_hexdigit).collect();
        (!sha.is_empty()).then(|| sha.to_ascii_lowercase())
    });
    // only the words between the commit and the log path: the path is no part of the result
    let flaky = sha.is_some()
        && at_sha.is_some_and(|t| {
            let t = t.trim_start_matches(|c: char| c.is_ascii_hexdigit());
            t.split(". Log: ").next().unwrap_or("").contains(FLAKY_MARK)
        });
    Some(ToolCheckFail {
        name,
        end,
        sha,
        flaky,
    })
}

/// The classes of a failed verify result, sorted and without duplicates. A result without a
/// `failed:` line carries only the free text of the coordinator: [`FailClass::Review`].
pub fn fail_classes(body: &str) -> Vec<FailClass> {
    let mut classes: Vec<FailClass> = failed_lines(body).into_iter().map(fail_class_of).collect();
    if classes.is_empty() {
        classes.push(FailClass::Review);
    }
    classes.sort();
    classes.dedup();
    classes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acts::{EvidenceMsg, verify_body};

    /// One failure of every variant. A new variant goes into `listed` (which does not compile
    /// without it) and into this list.
    fn samples() -> Vec<VerifyFailure> {
        let s = |t: &str| t.to_string();
        vec![
            VerifyFailure::PrOutsideInitiative {
                repo: s("a/c"),
                number: 7,
            },
            VerifyFailure::PrClosed,
            VerifyFailure::HeadMoved {
                evidence_sha: s("abc"),
                head_now: s("def"),
            },
            VerifyFailure::CiNoneUndeclared,
            VerifyFailure::LocalGateMissing,
            VerifyFailure::LocalGateNotEnabled,
            VerifyFailure::CiFinding {
                message: s("run 9 is gone"),
                rule: s("evidence-ci-missing"),
            },
            VerifyFailure::NoCountedCiRun {
                sha: s("abc"),
                info: vec![s("9 (schedule)")],
                cause: s("Likely cause: no workflow ran."),
            },
            VerifyFailure::NoCiRun {
                sha: s("abc"),
                not_accepted: Some(s("a workflow file changed")),
                cause: s("Likely cause: no workflow ran."),
            },
            VerifyFailure::CiNotGreen {
                sha: s("abc"),
                red: vec![s("build"), s("test")],
            },
            VerifyFailure::CiUnreadable { why: s("HTTP 403") },
            VerifyFailure::GateCheck {
                note: s("Gate part 2 is missing"),
            },
        ]
    }

    #[test]
    fn a_review_fail_has_the_tag_of_its_note_and_a_tool_check_has_the_name_of_the_check() {
        let body = |note: &str| {
            let e = EvidenceMsg {
                pr: "https://github.com/o/r/pull/1".into(),
                sha: "abc".into(),
                ci: "none".into(),
                ci_sources: None,
                ci_runs: None,
                local_gate: None,
            };
            let f = [VerifyFailure::GateCheck { note: note.into() }];
            verify_body(false, &e, "abc", &f, "", None, None)
        };
        let tag = |note: &str| review_tag(&body(note));
        assert_eq!(
            tag("[formatter] cargo fmt was not run").as_deref(),
            Some("formatter")
        );
        assert_eq!(tag("[scope-2]x").as_deref(), Some("scope-2"));
        assert_eq!(
            tag(
                "the tool ran the checks of the Gate: check unit-tests exited 1 on a clean checkout"
            )
            .as_deref(),
            Some("check-unit-tests")
        );
        for note in [
            "Gate part 2 is missing",
            "[Formatter] x",
            "[] x",
            "[a b] x",
            "see [formatter]",
        ] {
            assert_eq!(tag(note), None, "{note}");
        }
        // a fail of a machine class has no tag
        let e = EvidenceMsg {
            pr: "https://github.com/o/r/pull/1".into(),
            sha: "abc".into(),
            ci: "none".into(),
            ci_sources: None,
            ci_runs: None,
            local_gate: None,
        };
        let machine = verify_body(false, &e, "def", &[VerifyFailure::PrClosed], "", None, None);
        assert_eq!(review_tag(&machine), None);
        // the name of the failed check: only from the note that `tick` writes
        let failed = |note: &str| tool_check_failed(&body(note));
        let exited = failed(
            "the tool ran the checks of the Gate: check unit-tests exited 1 on a clean checkout of 0123456789ABCDEF (3s). Log: x",
        )
        .unwrap();
        assert_eq!(
            exited,
            ToolCheckFail {
                name: "unit-tests".into(),
                end: CheckEnd::Exited(1),
                sha: Some("0123456789abcdef".into()),
                flaky: false,
            }
        );
        assert!(exited.failed());
        let stopped = failed(
            "the tool ran the checks of the Gate: check unit-tests ran longer than its limit of 60s and was stopped on a clean checkout of abc (60s)",
        )
        .unwrap();
        assert_eq!(
            (stopped.end, stopped.sha.as_deref()),
            (CheckEnd::Stopped, Some("abc"))
        );
        assert!(!stopped.failed());
        // a signal and a program that a shell could not run or find show nothing about the commit
        for (rc, fails) in [
            (2, true),
            (125, true),
            (126, false),
            (127, false),
            (128, true),
        ]
        .into_iter()
        .chain([
            (129, false),
            (137, false),
            (143, false),
            (192, false),
            (193, true),
        ]) {
            let note = format!(
                "the tool ran the checks of the Gate: check t exited {rc} on a clean checkout of abc"
            );
            assert_eq!(failed(&note).unwrap().failed(), fails, "{rc}");
        }
        // a pass and then a fail on the same commit: flaky, with its own tag; an older note
        // without the clause reads as before
        let flaky_note = format!(
            "the tool ran the checks of the Gate: check unit-tests exited 1 on a clean checkout of abc (run 2 of 3, 4s){}. Log: x",
            flaky_clause(1, 3, 2)
        );
        let flaky = failed(&flaky_note).unwrap();
        assert_eq!(
            flaky,
            ToolCheckFail {
                name: "unit-tests".into(),
                end: CheckEnd::Exited(1),
                sha: Some("abc".into()),
                flaky: true,
            }
        );
        assert!(flaky.failed());
        assert_eq!(tag(&flaky_note).as_deref(), Some(FLAKY_TAG));
        assert!(
            flaky_note.contains(", flaky (passed 1 of 3 runs, failed at run 2). Log: x"),
            "{flaky_note}"
        );
        let first_run = failed(
            "the tool ran the checks of the Gate: check unit-tests exited 1 on a clean checkout of abc (run 1 of 3, 4s). Log: x",
        )
        .unwrap();
        assert!(!first_run.flaky);
        // the words in the log path are no clause of the result
        let in_path = format!(
            "the tool ran the checks of the Gate: check unit-tests exited 1 on a clean checkout of abc (4s). Log: /x{}y",
            flaky_clause(1, 3, 2)
        );
        assert!(!failed(&in_path).unwrap().flaky);
        assert_eq!(tag(&in_path).as_deref(), Some("check-unit-tests"));
        for note in [
            "[check-tests] the tests failed",
            "the tool ran the checks of the Gate: check ",
            "check tests exited 1",
        ] {
            assert_eq!(failed(note), None, "{note}");
        }
        assert_eq!(tool_check_failed(&machine), None);
    }

    /// The position of a variant in `samples`. No catch-all arm.
    fn listed(v: &VerifyFailure) -> usize {
        match v {
            VerifyFailure::PrOutsideInitiative { .. } => 0,
            VerifyFailure::PrClosed => 1,
            VerifyFailure::HeadMoved { .. } => 2,
            VerifyFailure::CiNoneUndeclared => 3,
            VerifyFailure::LocalGateMissing => 4,
            VerifyFailure::LocalGateNotEnabled => 5,
            VerifyFailure::CiFinding { .. } => 6,
            VerifyFailure::NoCountedCiRun { .. } => 7,
            VerifyFailure::NoCiRun { .. } => 8,
            VerifyFailure::CiNotGreen { .. } => 9,
            VerifyFailure::CiUnreadable { .. } => 10,
            VerifyFailure::GateCheck { .. } => 11,
        }
    }

    #[test]
    fn every_failure_text_reads_back_as_its_class() {
        let all = samples();
        for (at, v) in all.iter().enumerate() {
            assert_eq!(listed(v), at, "samples() is out of order at {v:?}");
            let text = v.to_string();
            assert_ne!(v.class(), FailClass::Other, "{v:?} has no class");
            assert_eq!(fail_class_of(&text), v.class(), "{text}");
            // through the body of a verify result, as `retro` reads it
            let e = EvidenceMsg {
                pr: "https://github.com/a/b/pull/7".into(),
                sha: "abc".into(),
                ci: "none".into(),
                ci_sources: None,
                ci_runs: None,
                local_gate: None,
            };
            let body = verify_body(false, &e, "def", std::slice::from_ref(v), "", None, None);
            assert_eq!(failed_lines(&body), [text.as_str()]);
            assert_eq!(fail_classes(&body), [v.class()]);
        }
    }

    #[test]
    fn a_failure_text_from_ci_is_one_line_and_a_gate_note_keeps_its_lines() {
        // a job name with a line break must not start a line that reads as a key of the result
        let red = VerifyFailure::CiNotGreen {
            sha: "abc".into(),
            red: vec!["build\ncase: round limit 9 of 9; x".into(), "t\r\nu".into()],
        };
        let line = failed_line(&red);
        assert_eq!(line.matches('\n').count(), 1, "{line:?}");
        assert!(line.ends_with('\n') && !line.contains('\r'));
        assert_eq!(fail_class_of(failed_lines(&line)[0]), FailClass::CiRed);
        let finding = VerifyFailure::CiFinding {
            message: "run 9\nverify: pass".into(),
            rule: "evidence-ci-missing".into(),
        };
        assert_eq!(failed_line(&finding).lines().count(), 1);
        // the note of the coordinator keeps its lines
        let note = VerifyFailure::GateCheck {
            note: "part 2 is missing\nsee the log".into(),
        };
        assert_eq!(failed_line(&note).lines().count(), 2);
    }

    #[test]
    fn every_class_has_its_own_word_and_is_in_the_report_order() {
        let mut words: Vec<&str> = FailClass::ALL.iter().map(|c| c.word()).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), FailClass::ALL.len());
        for v in samples() {
            assert!(FailClass::ALL.contains(&v.class()));
        }
    }

    #[test]
    fn the_texts_of_the_failures_are_pinned() {
        let texts: Vec<String> = samples().iter().map(ToString::to_string).collect();
        assert_eq!(texts[0], "PR a/c#7 is not in a repo of the initiative");
        assert_eq!(texts[1], "the PR is closed without a merge");
        assert_eq!(
            texts[2],
            "PR head moved: the evidence says abc, the PR head is def now"
        );
        assert_eq!(texts[6], "run 9 is gone [evidence-ci-missing]");
        assert_eq!(
            texts[8],
            "no CI run for abc. Not accepted as paths-ignored: a workflow file changed. Likely cause: no workflow ran."
        );
        assert_eq!(texts[9], "CI of abc is not green: build; test");
        assert_eq!(
            texts[10],
            "CI cannot be read (HTTP 403) and the ticket does not declare 'CI: none' [evidence-ci-unreadable]"
        );
        assert_eq!(
            texts[11],
            "Gate check by the coordinator: Gate part 2 is missing"
        );
    }

    #[test]
    fn the_unreadable_ci_text_of_an_older_build_has_the_same_class() {
        // builds of October wrote this text; their signed results are still on boards
        assert_eq!(
            fail_class_of("CI cannot be read: HTTP 403"),
            FailClass::CiUnreadable
        );
        assert_eq!(
            fail_classes("verify: fail\nfailed: CI cannot be read: HTTP 403\n"),
            [FailClass::CiUnreadable]
        );
        // the writer of the line and its reader agree
        let f = VerifyFailure::CiUnreadable {
            why: "HTTP 403".into(),
        };
        assert_eq!(failed_lines(&failed_line(&f)), [f.to_string().as_str()]);
    }

    #[test]
    fn a_free_text_an_unknown_text_and_a_result_without_a_line_have_a_class() {
        assert_eq!(
            fail_class_of("something a newer build says"),
            FailClass::Other
        );
        assert_eq!(
            fail_class_of("the run is too old [some-new-rule]"),
            FailClass::CiEvidence
        );
        // brackets that hold no rule id are plain text
        assert_eq!(fail_class_of("see the log [Build 7]"), FailClass::Other);
        // a Gate check that quotes a machine text stays a review
        assert_eq!(
            fail_class_of("Gate check by the coordinator: PR head moved: no"),
            FailClass::Review
        );
        // an empty note
        assert_eq!(
            fail_class_of("Gate check by the coordinator:"),
            FailClass::Review
        );
        assert_eq!(
            fail_classes("verify: fail\nnote: wrong\n"),
            [FailClass::Review]
        );
        // two lines of one class count once; the classes come sorted
        let body = "verify: fail\nfailed: CI of a is not green: x\nfailed: PR head moved: a\nfailed: CI of b is not green: y\n";
        assert_eq!(fail_classes(body), [FailClass::HeadMoved, FailClass::CiRed]);
        // only a line that starts with the key counts
        assert!(failed_lines("verify: fail\nnote: failed: no\n").is_empty());
    }
}
