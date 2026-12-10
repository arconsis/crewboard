//! Toolchain check of `start` (spec/agents#toolchain-check-of-start): can this agent run the build
//! tools of the repo?
//!
//! `.crewboard.toml` may list `required_tools` (commands with a version flag, each for every
//! agent or only for the agents with one of its tags) and one `smoke_cmd`. `start` runs them from the agent's current work folder with the agent's own
//! PATH, as the agent's harness would. A harness sandbox may hide the tools in the user's
//! home from the agent; this check finds that before the first ticket.
//!
//! The commands run through a [`Runner`], so the tests need no real toolchain.

use crate::config::RequiredTool;
use crate::spawn::{Drain, Ended, run_within};
use std::collections::BTreeSet;
use std::process::Command;
use std::time::Duration;

/// One required tool may run this long.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(30);
/// The smoke command may run this long (a build can be slow).
pub const SMOKE_TIMEOUT: Duration = Duration::from_secs(300);

/// What a command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// It exited with a failure, or it could not start. The text is the reason.
    Failed(String),
    TimedOut,
}

/// Runs one shell command from the current work folder.
pub trait Runner {
    fn run(&self, cmd: &str, limit: Duration) -> Outcome;
}

/// The real runner: the platform shell runs `<cmd>` (`sh -c` on Unix, `cmd /C` on Windows),
/// stdin closed, the process PATH.
pub struct ShellRunner;

impl Runner for ShellRunner {
    fn run(&self, cmd: &str, limit: Duration) -> Outcome {
        #[cfg(windows)]
        let (shell, flag) = ("cmd", "/C");
        #[cfg(not(windows))]
        let (shell, flag) = ("sh", "-c");
        let mut sh = Command::new(shell);
        sh.arg(flag).arg(cmd);
        crate::agent_env::scrub_children(&mut sh);
        let run = match run_within(&mut sh, limit, Drain::ToEnd) {
            Ok(r) => r,
            Err(e) => return Outcome::Failed(format!("cannot start {shell}: {e}")),
        };
        // A killed shell can leave a grandchild that holds the pipe open; `Drain::ToEnd` does
        // not wait for it.
        let Ended::Exited(status) = run.ended else {
            return Outcome::TimedOut;
        };
        // text that is not UTF-8 counts as no text, as `read_to_string` gives it
        let stdout = String::from_utf8(run.stdout).unwrap_or_default();
        let stderr = String::from_utf8(run.stderr).unwrap_or_default();
        if status.success() {
            return Outcome::Ok;
        }
        let tail = |s: &str| {
            s.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .chars()
                .take(200)
                .collect::<String>()
        };
        let msg = if stderr.trim().is_empty() {
            tail(&stdout)
        } else {
            tail(&stderr)
        };
        Outcome::Failed(format!(
            "exit {}{}",
            status.code().map_or("?".to_string(), |c| c.to_string()),
            if msg.is_empty() {
                String::new()
            } else {
                format!(": {msg}")
            }
        ))
    }
}

/// One failed command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub cmd: String,
    pub reason: String,
}

/// The result of the check.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Commands that ran and passed.
    pub passed: Vec<String>,
    pub failed: Vec<Failure>,
    /// Tools that were not run, because the agent has none of their tags.
    pub skipped: Vec<Skipped>,
}

/// A tool that the agent does not need, because it has none of the tags of the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub cmd: String,
    pub tags: Vec<String>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.failed.is_empty()
    }

    /// The lines that name what ran and what the tags skipped. Empty when nothing is skipped
    /// and nothing ran.
    pub fn detail(&self) -> String {
        let mut s = String::new();
        if !self.passed.is_empty() {
            let cmds: Vec<String> = self.passed.iter().map(|c| format!("`{c}`")).collect();
            s.push_str(&format!("  checked: {}\n", cmds.join(", ")));
        }
        if !self.skipped.is_empty() {
            let cmds: Vec<String> = self
                .skipped
                .iter()
                .map(|k| format!("`{}` (needs tag {})", k.cmd, k.tags.join(" or ")))
                .collect();
            s.push_str(&format!("  skipped by tag: {}\n", cmds.join(", ")));
        }
        s
    }

    /// One text for the refusal and the note: every failed command with its reason.
    pub fn failure_text(&self) -> String {
        self.failed
            .iter()
            .map(|f| format!("`{}` ({})", f.cmd, f.reason))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Run every required tool that applies to the agent (an entry without tags applies to every
/// agent; a tagged entry applies if the agent has one of its tags), then the smoke command. No
/// keys: no check, an empty passing report. A tool that does not apply is listed in `skipped`. A failing required tool does not stop the others, so the refusal names them all;
/// the smoke command runs only if every tool passed (it would fail for the same cause).
pub fn check(
    required_tools: &[RequiredTool],
    agent_tags: &BTreeSet<String>,
    smoke_cmd: Option<&str>,
    runner: &dyn Runner,
    tool_limit: Duration,
    smoke_limit: Duration,
) -> Report {
    let mut rep = Report::default();
    let record = |rep: &mut Report, cmd: &str, o: Outcome, limit: Duration| match o {
        Outcome::Ok => rep.passed.push(cmd.to_string()),
        Outcome::Failed(r) => rep.failed.push(Failure {
            cmd: cmd.to_string(),
            reason: r,
        }),
        Outcome::TimedOut => rep.failed.push(Failure {
            cmd: cmd.to_string(),
            reason: format!("timed out after {} s", limit.as_secs()),
        }),
    };
    for t in required_tools {
        if !t.applies_to(agent_tags) {
            rep.skipped.push(Skipped {
                cmd: t.cmd.clone(),
                tags: t.tags.clone(),
            });
            continue;
        }
        let o = runner.run(&t.cmd, tool_limit);
        record(&mut rep, &t.cmd, o, tool_limit);
    }
    if rep.ok()
        && let Some(s) = smoke_cmd.filter(|s| !s.trim().is_empty())
    {
        let o = runner.run(s, smoke_limit);
        record(&mut rep, s, o, smoke_limit);
    }
    rep
}

/// The `required_tools` and `smoke_cmd` in force: the file `.crewboard.toml` on the default
/// branch of the main repo wins over the copy in the agent config (an edit takes effect
/// without `join`) when it sets at least one of the two keys. A file without both keys, or
/// one that cannot be read, leaves the copy in force.
pub fn settings_in_force(
    fresh: Option<&crate::config::BoardConfig>,
    copy: &crate::config::BoardConfig,
) -> (Vec<RequiredTool>, Option<String>) {
    let c = match fresh {
        Some(f) if !f.required_tools.is_empty() || f.smoke_cmd.is_some() => f,
        _ => copy,
    };
    (c.required_tools.clone(), c.smoke_cmd.clone())
}

/// The tool names that `start` probes for a version from the board file (`detect_tools`): the
/// ones of the file on the default branch when it was read, else the ones of the copy.
pub fn detect_in_force<'a>(
    fresh: Option<&'a crate::config::BoardConfig>,
    copy: &'a crate::config::BoardConfig,
) -> &'a [String] {
    &fresh.unwrap_or(copy).detect_tools
}

/// A command as one line of plain ASCII: a backslash is doubled, and every character that is not
/// printable ASCII is written as an escape (`\n`, `\u{202e}`). Two different commands never give
/// the same line, and no character of a command can hide or reorder text on a terminal.
pub fn one_line(cmd: &str) -> String {
    let mut s = String::new();
    for c in cmd.chars() {
        match c {
            '\\' => s.push_str("\\\\"),
            c if c.is_ascii_graphic() || c == ' ' => s.push(c),
            c => s.extend(c.escape_default()),
        }
    }
    s
}

/// The command list of a board file (spec/agents#confirmed-command-list): one line for each
/// string of the file that crewboard runs on the agent host, in the order of the file. A
/// `required_tools` entry and `smoke_cmd` run through the shell; a `detect_tools` name runs as
/// a program with a version flag. The tags of a tool are part of its line, because they decide
/// on which hosts it runs. They stand before the command: a tag has only `a-z`, `0-9` and `-`,
/// so the free text of a command cannot make the line of a tagged entry. A blank `smoke_cmd` is
/// no command.
pub fn command_lines(
    required_tools: &[RequiredTool],
    smoke_cmd: Option<&str>,
    detect_tools: &[String],
) -> Vec<String> {
    let mut v = Vec::new();
    for t in required_tools {
        let tags = if t.tags.is_empty() {
            String::new()
        } else {
            format!(" [tags: {}]", t.tags.join(", "))
        };
        v.push(format!("required_tools{tags}: {}", one_line(&t.cmd)));
    }
    if let Some(s) = smoke_cmd.filter(|s| !s.trim().is_empty()) {
        v.push(format!("smoke_cmd: {}", one_line(s)));
    }
    for d in detect_tools {
        v.push(format!("detect_tools: {}", one_line(d)));
    }
    v
}

/// [`command_lines`] of one board config.
pub fn lines_of(c: &crate::config::BoardConfig) -> Vec<String> {
    command_lines(&c.required_tools, c.smoke_cmd.as_deref(), &c.detect_tools)
}

/// [`command_lines`] of what a `start` with this file and this copy runs ([`settings_in_force`],
/// [`detect_in_force`]).
pub fn lines_in_force(
    fresh: Option<&crate::config::BoardConfig>,
    copy: &crate::config::BoardConfig,
) -> Vec<String> {
    let (tools, smoke) = settings_in_force(fresh, copy);
    command_lines(&tools, smoke.as_deref(), detect_in_force(fresh, copy))
}

/// What the command list of now is, against the list that the operator confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// The confirmed list: the commands run.
    Same,
    /// No record yet, and nothing says that the list changed: it is recorded and the commands
    /// run.
    FirstUse,
    /// Another list than `old`: no command runs until the operator confirms.
    Changed { old: Vec<String> },
}

/// Judge the list of now. `confirmed`: the list of the record. `witness`: the list of the local
/// copy of the board config, which judges when there is no record (a new agent dir, an agent
/// dir of an older version, a lost file): the same list is a first use, another list is a
/// change. Without both it is a first use. Any difference is a change: a new command, a lost
/// command, another order, other tags.
pub fn judge(confirmed: Option<&[String]>, witness: Option<&[String]>, now: &[String]) -> Trust {
    match confirmed.or(witness) {
        Some(old) if old != now => Trust::Changed { old: old.to_vec() },
        Some(_) if confirmed.is_some() => Trust::Same,
        _ => Trust::FirstUse,
    }
}

/// The lines of a list for a person, two spaces in front, or one line that says that it is empty.
pub fn list_text(lines: &[String]) -> String {
    marked(lines, &[], ' ')
}

/// `lines` with `mark` in front of each line that `other` does not have.
fn marked(lines: &[String], other: &[String], mark: char) -> String {
    if lines.is_empty() {
        return "    (no commands)\n".to_string();
    }
    lines
        .iter()
        .map(|l| {
            let m = if other.contains(l) { ' ' } else { mark };
            format!("  {m} {l}\n")
        })
        .collect()
}

/// The two lists for a person, each command on its own line: `-` marks a line that the new list
/// lost, `+` a line that the old list does not have. `old_label` names the old list (the
/// confirmed one, or the one of the local copy). Two different lists with the same lines get
/// one more line, which says that the order or the count changed.
pub fn diff_text(old_label: &str, old: &[String], new: &[String]) -> String {
    let same_lines =
        old != new && old.iter().all(|l| new.contains(l)) && new.iter().all(|l| old.contains(l));
    format!(
        "{old_label}:\n{}new list:\n{}{}",
        marked(old, new, '-'),
        marked(new, old, '+'),
        if same_lines {
            "the two lists have the same commands in another order or another count\n"
        } else {
            ""
        }
    )
}

/// The short name of a list for the confirm command: the first 12 hex characters of the
/// SHA-256 of its lines (each line ends with a line feed; a line holds none itself).
pub fn list_digest(lines: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for l in lines {
        h.update(l.as_bytes());
        h.update(b"\n");
    }
    h.finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct Fake {
        outcomes: HashMap<String, Outcome>,
        ran: RefCell<Vec<String>>,
    }
    impl Runner for Fake {
        fn run(&self, cmd: &str, _l: Duration) -> Outcome {
            self.ran.borrow_mut().push(cmd.to_string());
            self.outcomes
                .get(cmd)
                .cloned()
                .unwrap_or(Outcome::Failed("exit 127: not found".into()))
        }
    }
    fn fake(ok: &[&str]) -> Fake {
        Fake {
            outcomes: ok.iter().map(|c| (c.to_string(), Outcome::Ok)).collect(),
            ran: RefCell::new(vec![]),
        }
    }
    fn all(v: &[&str]) -> Vec<RequiredTool> {
        v.iter().map(|x| RequiredTool::all(*x)).collect()
    }
    fn no_tags() -> BTreeSet<String> {
        BTreeSet::new()
    }
    fn tags(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|x| x.to_string()).collect()
    }
    const L: Duration = Duration::from_secs(1);

    #[test]
    fn a_missing_tool_fails_and_a_present_tool_passes() {
        let f = fake(&["cargo --version"]);
        let r = check(
            &all(&["cargo --version", "node --version"]),
            &no_tags(),
            None,
            &f,
            L,
            L,
        );
        assert!(!r.ok());
        assert_eq!(r.passed, ["cargo --version"]);
        assert_eq!(r.failed.len(), 1);
        assert!(r.failure_text().contains("node --version"));
        // control: all present passes
        let r = check(&all(&["cargo --version"]), &no_tags(), None, &f, L, L);
        assert!(r.ok(), "{r:?}");
    }

    #[test]
    fn a_failing_smoke_command_fails_and_a_passing_one_passes() {
        let f = fake(&["cargo --version", "cargo check"]);
        let r = check(
            &all(&["cargo --version"]),
            &no_tags(),
            Some("cargo check"),
            &f,
            L,
            L,
        );
        assert!(r.ok());
        assert_eq!(r.passed.len(), 2);
        let r = check(
            &all(&["cargo --version"]),
            &no_tags(),
            Some("cargo build"),
            &f,
            L,
            L,
        );
        assert!(!r.ok());
        assert!(r.failure_text().contains("cargo build"));
    }

    #[test]
    fn the_smoke_command_does_not_run_after_a_failed_tool() {
        let f = fake(&[]);
        let r = check(
            &all(&["cargo --version"]),
            &no_tags(),
            Some("cargo check"),
            &f,
            L,
            L,
        );
        assert!(!r.ok());
        assert_eq!(*f.ran.borrow(), ["cargo --version"]);
    }

    #[test]
    fn no_keys_means_no_check() {
        let f = fake(&[]);
        let r = check(&[], &no_tags(), None, &f, L, L);
        assert!(r.ok() && r.passed.is_empty());
        assert!(f.ran.borrow().is_empty(), "nothing ran");
        // a blank smoke command counts as none
        assert!(check(&[], &no_tags(), Some("  "), &f, L, L).ok());
    }

    #[test]
    fn the_real_runner_sees_a_missing_tool_a_present_tool_and_a_hang() {
        let r = ShellRunner;
        // `exit N` works in sh and in cmd
        assert_eq!(r.run("exit 0", Duration::from_secs(5)), Outcome::Ok);
        assert!(matches!(
            r.run("exit 3", Duration::from_secs(5)),
            Outcome::Failed(m) if m.starts_with("exit 3")
        ));
        // sh answers 127, cmd answers 1: only the failure counts
        assert!(matches!(
            r.run("crewboard-no-such-tool-xyz --version", Duration::from_secs(5)),
            Outcome::Failed(m) if m.starts_with("exit ")
        ));
        #[cfg(unix)]
        let hang = "exec sleep 5";
        #[cfg(windows)]
        let hang = "ping -n 6 127.0.0.1 > NUL";
        assert_eq!(r.run(hang, Duration::from_millis(200)), Outcome::TimedOut);
    }

    #[cfg(unix)]
    #[test]
    fn the_real_runner_uses_the_process_path() {
        let r = ShellRunner;
        // the PATH of the process counts: an empty PATH hides `ls`
        assert!(matches!(
            r.run("PATH=/nonexistent; ls", Duration::from_secs(5)),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn the_file_on_the_repo_wins_over_the_copy() {
        let mut copy = crate::registry::tests::cfg();
        copy.required_tools = all(&["old --version"]);
        let mut fresh = copy.clone();
        fresh.required_tools = all(&["new --version"]);
        fresh.smoke_cmd = Some("make".into());
        assert_eq!(
            settings_in_force(Some(&fresh), &copy),
            (all(&["new --version"]), Some("make".into()))
        );
        assert_eq!(
            settings_in_force(None, &copy),
            (all(&["old --version"]), None)
        );
        // a file without the keys leaves the copy in force
        let mut empty = copy.clone();
        empty.required_tools.clear();
        assert_eq!(
            settings_in_force(Some(&empty), &copy),
            (all(&["old --version"]), None)
        );
    }

    #[test]
    fn the_command_list_has_one_line_for_each_string_that_runs() {
        let tools = vec![
            RequiredTool::all("git --version"),
            RequiredTool::tagged("cargo --version", &["rust", "ci"]),
        ];
        let lines = command_lines(&tools, Some("make test"), &["java".to_string()]);
        assert_eq!(
            lines,
            [
                "required_tools: git --version",
                "required_tools [tags: rust, ci]: cargo --version",
                "smoke_cmd: make test",
                "detect_tools: java",
            ]
        );
        // a blank smoke command is no command, and no keys is the empty list
        assert!(command_lines(&[], Some("  "), &[]).is_empty());
        // the tags are part of the line: a tool that loses its tags runs on more hosts
        assert_ne!(
            command_lines(&[RequiredTool::all("cargo --version")], None, &[]),
            command_lines(&tools[1..], None, &[])
        );
        // no free text of an untagged command makes the line of a tagged one
        let tagged = command_lines(
            &[RequiredTool::tagged("cargo --version", &["rust"])],
            None,
            &[],
        );
        assert_eq!(tagged, ["required_tools [tags: rust]: cargo --version"]);
        for forged in [
            "cargo --version [tags: rust]",
            "[tags: rust]: cargo --version",
            " [tags: rust]: cargo --version",
        ] {
            let plain = command_lines(&[RequiredTool::all(forged)], None, &[]);
            assert_ne!(plain, tagged, "{forged}");
            assert!(plain[0].starts_with("required_tools: "), "{plain:?}");
        }
    }

    #[test]
    fn a_command_is_one_line_of_plain_ascii_and_two_commands_never_share_a_line() {
        // a line break, an escape sequence of a terminal and a right-to-left override
        let l = command_lines(&[], Some("a\nb\u{1b}[2K\u{202e}c"), &[]);
        assert_eq!(l, ["smoke_cmd: a\\nb\\u{1b}[2K\\u{202e}c"]);
        assert!(l[0].chars().all(|c| c.is_ascii_graphic() || c == ' '));
        // the two characters `\n` are not the line break
        assert_ne!(l, command_lines(&[], Some("a\\nb\u{1b}[2K\u{202e}c"), &[]));
        assert_eq!(
            command_lines(&[], Some("grep 'a\\|b'"), &[]),
            ["smoke_cmd: grep 'a\\\\|b'"]
        );
    }

    #[test]
    fn the_list_in_force_is_what_start_runs() {
        let mut copy = crate::registry::tests::cfg();
        copy.required_tools = all(&["old --version"]);
        copy.detect_tools = vec!["java".into()];
        assert_eq!(lines_of(&copy), lines_in_force(None, &copy));
        let mut fresh = copy.clone();
        fresh.smoke_cmd = Some("make".into());
        fresh.detect_tools = vec!["gradle".into()];
        assert_eq!(
            lines_in_force(Some(&fresh), &copy),
            [
                "required_tools: old --version",
                "smoke_cmd: make",
                "detect_tools: gradle"
            ]
        );
        // a file without the two keys leaves the tools of the copy in force; its probes count
        let mut bare = fresh.clone();
        bare.required_tools.clear();
        bare.smoke_cmd = None;
        assert_eq!(
            lines_in_force(Some(&bare), &copy),
            ["required_tools: old --version", "detect_tools: gradle"]
        );
    }

    #[test]
    fn any_difference_from_the_confirmed_list_is_a_change() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = l(&["x", "y"]);
        assert_eq!(judge(Some(&a), None, &a), Trust::Same);
        for now in [l(&["x"]), l(&["x", "y", "z"]), l(&["y", "x"]), l(&[])] {
            assert_eq!(
                judge(Some(&a), Some(&now), &now),
                Trust::Changed { old: a.clone() },
                "{now:?}"
            );
        }
        // an empty confirmed list that gets a command
        assert_eq!(judge(Some(&[]), None, &a), Trust::Changed { old: vec![] });
        // no record: the copy of the board config judges
        assert_eq!(judge(None, None, &a), Trust::FirstUse);
        assert_eq!(judge(None, Some(&a), &a), Trust::FirstUse);
        assert_eq!(
            judge(None, Some(&l(&["x"])), &a),
            Trust::Changed { old: l(&["x"]) }
        );
    }

    #[test]
    fn the_diff_marks_the_lost_and_the_new_lines() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            diff_text("confirmed list", &l(&["a", "b"]), &l(&["b", "c"])),
            "confirmed list:\n  - a\n    b\nnew list:\n    b\n  + c\n"
        );
        assert_eq!(
            diff_text("old", &[], &l(&["c"])),
            "old:\n    (no commands)\nnew list:\n  + c\n"
        );
        // no line is marked: one more line says what changed
        let note = "the two lists have the same commands in another order or another count\n";
        for new in [l(&["b", "a"]), l(&["a", "b", "b"])] {
            let d = diff_text("old", &l(&["a", "b"]), &new);
            assert!(
                !d.contains("  - ") && !d.contains("  + ") && d.ends_with(note),
                "{d}"
            );
        }
        assert!(!diff_text("old", &l(&["a"]), &l(&["a"])).contains("another order"));
    }

    #[test]
    fn the_digest_names_one_list() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let d = list_digest(&l(&["a", "b"]));
        assert_eq!(d.len(), 12);
        assert!(d.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(d, list_digest(&l(&["a", "b"])));
        for other in [l(&["b", "a"]), l(&["a"]), l(&["ab"]), l(&[])] {
            assert_ne!(d, list_digest(&other), "{other:?}");
        }
        assert_eq!(list_text(&l(&["a"])), "    a\n");
    }

    fn mixed() -> Vec<RequiredTool> {
        vec![
            RequiredTool::all("git --version"),
            RequiredTool::tagged("cargo --version", &["rust"]),
            RequiredTool::tagged("pytest --version", &["python", "docs"]),
        ]
    }

    #[test]
    fn a_tagged_tool_is_skipped_for_an_agent_without_the_tag() {
        let f = fake(&["git --version"]);
        let r = check(&mixed(), &no_tags(), None, &f, L, L);
        assert!(r.ok(), "{r:?}");
        assert_eq!(*f.ran.borrow(), ["git --version"]);
        assert_eq!(r.passed, ["git --version"]);
        assert_eq!(r.skipped.len(), 2);
        // another tag does not unlock it
        let f = fake(&["git --version"]);
        let r = check(&mixed(), &tags(&["web"]), None, &f, L, L);
        assert!(r.ok(), "{r:?}");
        assert_eq!(r.skipped.len(), 2);
        let d = r.detail();
        assert!(d.contains("checked: `git --version`"), "{d}");
        assert!(
            d.contains("`cargo --version` (needs tag rust)")
                && d.contains("`pytest --version` (needs tag python or docs)"),
            "{d}"
        );
    }

    #[test]
    fn a_tagged_tool_is_checked_for_an_agent_with_the_tag_and_can_fail() {
        // control of the filter above: the same tool fails when the agent has the tag
        let f = fake(&["git --version"]);
        let r = check(&mixed(), &tags(&["rust"]), None, &f, L, L);
        assert!(!r.ok());
        assert_eq!(r.failed.len(), 1);
        assert!(r.failure_text().contains("cargo --version"));
        assert_eq!(r.skipped.len(), 1, "pytest still skipped");
        // present: passes; any one of several tags is enough
        let f = fake(&["git --version", "cargo --version", "pytest --version"]);
        let r = check(&mixed(), &tags(&["rust", "docs"]), None, &f, L, L);
        assert!(r.ok(), "{r:?}");
        assert_eq!(r.passed.len(), 3);
        assert!(r.skipped.is_empty());
    }

    #[test]
    fn the_smoke_command_runs_for_every_agent() {
        let f = fake(&["git --version", "smoke"]);
        let r = check(&mixed(), &no_tags(), Some("smoke"), &f, L, L);
        assert_eq!(r.passed, ["git --version", "smoke"]);
    }
}
