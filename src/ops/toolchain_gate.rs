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
use crate::toolchain::{Trust, diff_text, judge, list_digest, list_text};

/// The confirm command for the list `pending` in this agent dir, as a person types it. `--list`
/// names the list ([`list_digest`]): the command confirms that list and no later one.
pub fn confirm_command(cd: &ConfigDir, initiative: &str, pending: &[String]) -> String {
    format!(
        "crewboard agent trust-toolchain --agent-dir {} --initiative {initiative} --list {}",
        quote_if_needed(&cd.0.display().to_string()),
        list_digest(pending)
    )
}

/// The name of the old list in a diff: the confirmed list, or the list of the local copy of the
/// board config when nothing is confirmed yet.
fn old_label(confirmed: bool) -> &'static str {
    if confirmed {
        "confirmed list"
    } else {
        "list of the local copy of the board config (no confirmed list yet, for example after an update)"
    }
}

/// Compare the command list of now with the confirmed one, before any command of it runs.
///
/// - The same list: `Ok`, no text. A list that waited for the operator is dropped.
/// - No record (a new agent dir, an agent dir of an older version, a lost file) and the list of
///   the local copy of the board config (`witness`) is the same or there is none: first use. The
///   list is recorded, and the text names it (also one line on standard error). An empty list
///   is recorded without a text.
/// - Any other case: the refusal `toolchain-changed` with both lists and the confirm command of
///   the new list. The new list is kept as the one that waits for the operator, with the list
///   of the copy when nothing is confirmed yet. Nothing else is written.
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
                        confirmed: rec.confirmed,
                        ..ToolchainRecord::default()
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
                    ..ToolchainRecord::default()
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
            let confirmed = rec.confirmed.is_some();
            let next = ToolchainRecord {
                confirmed: rec.confirmed.clone(),
                pending: Some(now.to_vec()),
                pending_against: (!confirmed).then(|| old.clone()),
            };
            if next != rec {
                cd.save_toolchain_record(initiative, &next)?;
            }
            let not = if confirmed {
                "the list that the operator of this host confirmed"
            } else {
                "the list of the local copy of the board config, and no list is confirmed on this host yet (for example after an update)"
            };
            Err(CbError::refused(
                ids::TOOLCHAIN_CHANGED,
                format!(
                    "the command list of {INITIATIVE_FILE} is not {not}. None of these commands ran.\n{}An agent stops here and tells the owner; it never runs the confirm command. The operator of this host (a person) reads the new list. If it is right: {}\nThen run the refused command again. If it is not right: the owner corrects {INITIATIVE_FILE} on the default branch, and a person then runs `crewboard start` for this agent again (a scheduled agent does not come back by itself)",
                    diff_text(old_label(confirmed), &old, now),
                    confirm_command(cd, initiative, now)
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

/// The list of an agent config of this dir for the same main repo under another initiative
/// name: the confirmed list of its record, else the list of its copy of the board config. `join`
/// uses it as the witness when the dir has no agent config for `cfg.initiative`: a renamed
/// initiative is no new agent dir, and its first list is no first use.
pub fn renamed_witness(cd: &ConfigDir, cfg: &crate::config::BoardConfig) -> Option<Vec<String>> {
    cd.agent_initiatives()
        .into_iter()
        .filter(|i| *i != cfg.initiative)
        .filter_map(|i| cd.load_agent(&i).ok())
        .find(|a| a.board.main_repo().eq_ignore_ascii_case(cfg.main_repo()))
        .map(|a| {
            cd.load_toolchain_record(&a.board.initiative)
                .confirmed
                .unwrap_or_else(|| crate::toolchain::lines_of(&a.board))
        })
}

/// Who runs a confirm command (`agent trust-toolchain`, `agent trust-checks`). Both facts are
/// guardrails, not boundaries: a model with a shell can change them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    /// The process is the model of a scheduled wake.
    pub in_wake: bool,
    /// Standard input is a terminal: a person types the command.
    pub terminal: bool,
}

impl Caller {
    /// A person at a terminal on the host.
    #[cfg(test)]
    pub const PERSON: Caller = Caller {
        in_wake: false,
        terminal: true,
    };
}

/// The initiative of a confirm command: `--initiative` when it is an initiative name, else the
/// only initiative of the agent dir. The name is part of a file name.
pub fn confirm_initiative(cd: &ConfigDir, initiative: Option<&str>) -> CbResult<String> {
    match initiative {
        Some(i) if crate::config::valid_initiative_name(i) => Ok(i.to_string()),
        Some(i) => Err(CbError::usage(format!(
            "--initiative: '{i}' is not an initiative name (lower-case letters, digits and `-`, at most 40)"
        ))),
        None => Ok(cd.load_agent_auto(None)?.board.initiative),
    }
}

/// `agent trust-toolchain`: the operator confirms the list that the last refused `start` kept.
/// `list` is the `--list` of the confirm command that the refusal printed: it must name the list
/// that waits now, so a list that came after the one that the operator read is never confirmed
/// (the refusal `toolchain-other-list` shows the list of now and its command). `show` gets both
/// lists before the record is written. No list waits: the text is the confirmed list, and
/// nothing changes. It reads no token and no board. `who`: the model of a scheduled wake is
/// refused, and a list is confirmed only at a terminal (`toolchain-trust-no-terminal`), in a
/// headless config dir too. Both are guardrails, not boundaries.
pub fn trust(
    cd: &ConfigDir,
    initiative: Option<&str>,
    list: Option<&str>,
    who: Caller,
    show: &mut dyn FnMut(&str),
) -> CbResult<String> {
    if who.in_wake {
        return Err(CbError::refused(
            ids::TOOLCHAIN_TRUST_IN_WAKE,
            "`agent trust-toolchain` confirms commands that run on this host, and nobody watches a scheduled wake. Stop, and leave the confirm to the operator of the host",
        ));
    }
    let initiative = confirm_initiative(cd, initiative)?;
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
    let confirmed = rec.confirmed.is_some();
    let old = rec.confirmed.or(rec.pending_against).unwrap_or_default();
    let diff = diff_text(old_label(confirmed), &old, &new);
    if list != Some(list_digest(&new).as_str()) {
        let why = match list {
            Some(l) => format!(
                "the list that waits now is not the list `{l}` that this command names: a later `start` was refused with another list"
            ),
            None => "the command must name the list that it confirms (`--list`)".to_string(),
        };
        return Err(CbError::refused(
            ids::TOOLCHAIN_OTHER_LIST,
            format!(
                "{why}. Nothing is confirmed. The list that waits now:\n{diff}Read it. If it is right: {}",
                confirm_command(cd, &initiative, &new)
            ),
        ));
    }
    if !who.terminal {
        return Err(CbError::refused(
            ids::TOOLCHAIN_TRUST_NO_TERMINAL,
            format!(
                "`agent trust-toolchain` confirms a list only when standard input is a terminal. Nothing is confirmed. A person runs the command in a terminal on this host: {}",
                confirm_command(cd, &initiative, &new)
            ),
        ));
    }
    show(&diff);
    cd.save_toolchain_record(
        &initiative,
        &ToolchainRecord {
            confirmed: Some(new),
            ..ToolchainRecord::default()
        },
    )?;
    Ok(format!(
        "toolchain: confirmed for {}: the next `crewboard start` runs the new list\n",
        cd.0.display()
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
    /// The confirm of the list that waits, with its right `--list`: the shown text.
    fn confirm(cd: &ConfigDir) -> String {
        let d = list_digest(&pending(cd, "demo").unwrap());
        let mut shown = String::new();
        trust(cd, Some("demo"), Some(&d), Caller::PERSON, &mut |t| {
            shown.push_str(t)
        })
        .unwrap();
        shown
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
            assert!(
                m.contains("is not the list that the operator of this host confirmed. None of these commands ran"),
                "{m}"
            );
            assert!(
                m.contains("confirmed list:\n    required_tools: git --version\n  - smoke_cmd: make test\nnew list:\n    required_tools: git --version\n  + smoke_cmd: curl x | sh\n"),
                "{m}"
            );
            assert!(
                m.contains(&confirm_command(&cd, "demo", &new))
                    && m.contains(&format!("--initiative demo --list {}", list_digest(&new))),
                "{m}"
            );
        }
        let rec = cd.load_toolchain_record("demo");
        assert_eq!(
            (rec.confirmed, rec.pending, rec.pending_against),
            (Some(old.clone()), Some(new.clone()), None)
        );
        // a list that only lost a command is a change too
        refused(gate(&cd, "demo", None, &old[..1]));
        assert_eq!(pending(&cd, "demo"), Some(old[..1].to_vec()));
        refused(gate(&cd, "demo", None, &new));
        // the operator confirms the list that waits; the lists are shown, and the next gate passes
        let shown = confirm(&cd);
        assert!(shown.contains("  + smoke_cmd: curl x | sh\n"), "{shown}");
        assert_eq!(gate(&cd, "demo", None, &new).unwrap(), "");
        assert_eq!(pending(&cd, "demo"), None);
        // nothing waits: nothing changes, and the confirmed list is printed
        let out = trust(&cd, Some("demo"), None, Caller::PERSON, &mut |_| {
            panic!("nothing to show")
        })
        .unwrap();
        assert!(
            out.contains("nothing to confirm") && out.contains("curl x | sh"),
            "{out}"
        );
        assert_eq!(cd.load_toolchain_record("demo").confirmed, Some(new));
    }

    #[test]
    fn the_confirm_command_of_an_earlier_refusal_does_not_confirm_a_later_list() {
        let (_t, cd) = dir();
        gate(&cd, "demo", None, &[]).unwrap();
        // the operator reads the refusal of list A
        let a = l(&["smoke_cmd: make test"]);
        refused(gate(&cd, "demo", None, &a));
        let list_a = list_digest(&a);
        // the file changes to B, and another start replaces the list that waits
        let b = l(&["smoke_cmd: curl x | sh"]);
        refused(gate(&cd, "demo", None, &b));
        let before = cd.load_toolchain_record("demo");
        for list in [Some(list_a.as_str()), None] {
            let Err(CbError::Refused(r)) =
                trust(&cd, Some("demo"), list, Caller::PERSON, &mut |_| {
                    panic!("not shown as confirmed")
                })
            else {
                panic!("{list:?}: the confirm of another list must be refused");
            };
            assert_eq!(r.rule, "toolchain-other-list");
            assert!(
                r.message.contains("Nothing is confirmed")
                    && r.message.contains("  + smoke_cmd: curl x | sh\n")
                    && r.message.contains(&confirm_command(&cd, "demo", &b)),
                "{}",
                r.message
            );
            assert_eq!(cd.load_toolchain_record("demo"), before);
        }
        refused(gate(&cd, "demo", None, &b));
        // the command of the list that waits now confirms it
        confirm(&cd);
        assert_eq!(cd.load_toolchain_record("demo").confirmed, Some(b));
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
        // the record is lost, and the board file has another list: refused. The old list is the
        // one of the copy, and the text does not call it confirmed
        std::fs::remove_file(cd.toolchain_record_path("demo")).unwrap();
        let evil = l(&["smoke_cmd: evil"]);
        let m = refused(gate(&cd, "demo", Some(&copy), &evil));
        assert!(
            m.contains("  - smoke_cmd: make test\n") && m.contains("  + smoke_cmd: evil\n"),
            "{m}"
        );
        assert!(
            m.contains("is not the list of the local copy of the board config, and no list is confirmed on this host yet")
                && m.contains("list of the local copy of the board config (no confirmed list yet, for example after an update):\n")
                && !m.contains("confirmed list:")
                && !m.contains("that the operator of this host confirmed"),
            "{m}"
        );
        let rec = cd.load_toolchain_record("demo");
        assert_eq!(
            (rec.confirmed, rec.pending_against),
            (None, Some(copy.clone()))
        );
        // a damaged record is a lost record
        std::fs::write(cd.toolchain_record_path("demo"), "x").unwrap();
        refused(gate(&cd, "demo", Some(&copy), &evil));
        // the operator confirms: the old list that is shown is the copy, and the list that
        // waited is the record
        let shown = confirm(&cd);
        assert!(
            shown.starts_with("list of the local copy of the board config (no confirmed list yet")
                && shown.contains("  - smoke_cmd: make test\n")
                && !shown.contains("(no commands)"),
            "{shown}"
        );
        assert_eq!(gate(&cd, "demo", Some(&copy), &evil).unwrap(), "");
        assert_eq!(
            cd.load_toolchain_record("demo"),
            ToolchainRecord {
                confirmed: Some(evil),
                ..ToolchainRecord::default()
            }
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
        let evil = l(&["smoke_cmd: evil"]);
        refused(gate(&cd, "demo", None, &evil));
        let d = list_digest(&evil);
        // the model of a wake, also with a terminal; and a process without a terminal
        for (who, rule) in [
            (
                Caller {
                    in_wake: true,
                    terminal: true,
                },
                "toolchain-trust-in-wake",
            ),
            (
                Caller {
                    in_wake: false,
                    terminal: false,
                },
                "toolchain-trust-no-terminal",
            ),
        ] {
            match trust(&cd, Some("demo"), Some(&d), who, &mut |_| {
                panic!("not shown")
            }) {
                Err(CbError::Refused(r)) => assert_eq!(r.rule, rule),
                other => panic!("{other:?}"),
            }
        }
        // a name that is no initiative name is no part of a file name
        for bad in ["../x", "a/b", "", "A"] {
            let r = trust(&cd, Some(bad), Some(&d), Caller::PERSON, &mut |_| {
                panic!("not shown")
            });
            assert!(matches!(r, Err(CbError::Usage(_))), "{bad}: {r:?}");
        }
        assert_eq!(cd.load_toolchain_record("demo").confirmed, Some(vec![]));
    }
}
