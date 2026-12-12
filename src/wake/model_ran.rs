//! The model that a wake really ran. `--model` is the model that the operator asked for; a
//! runtime can run another one (an account that may not use the asked model). Where the runtime
//! says so in its output, the wake reads it ([`from_output`], one function with one row for each
//! runtime), writes it to `model-ran` in the state dir ([`Record`]) and writes one line to the
//! log when it is not the model that the agent declares.
//!
//! The output of a runtime is text that a model controls. So the name is display information
//! only: it changes no trust, no tag and no check, it is never run and never a word of a command
//! that crewboard runs. A name counts only when it is short and has the characters
//! `A-Za-z0-9._:/-` ([`valid_model`]); the record is checked again at each read, because the
//! state dir is a dir that the model of a wake can write.

use super::flow::Flow;
use crate::base::ignore::best_effort_cleanup;
use crate::base::runtime::Runtime;
use crate::clock::format_ts;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The longest model name that counts.
pub const MAX_MODEL_CHARS: usize = 80;

/// The bytes of the output of a wake that are read: the start of it.
const HEAD_BYTES: u64 = 1024;

/// Is this a model name to show: 1 to [`MAX_MODEL_CHARS`] characters of `A-Za-z0-9._:/-`, the
/// first one a letter or a digit (so the name is never an option of a command that an operator
/// copies).
pub fn valid_model(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=MAX_MODEL_CHARS).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'/' | b'-'))
}

/// Why a wake of this runtime can end with no reported model, for the line of `wake status`.
pub fn reported_by(runtime: Runtime) -> &'static str {
    match runtime {
        Runtime::Claude => "claude names a model only when it replaces the model of --model",
        Runtime::Codex => "crewboard knows no output line of codex that names the model",
        Runtime::Copilot => "crewboard knows no output line of copilot that names the model",
        Runtime::Hermes => "crewboard knows no output line of hermes that names the model",
    }
}

/// The model that the runtime says it ran, from the start of the output of one wake (`output`
/// begins at the first byte that the wake command wrote). `None`: the runtime did not report it.
/// `asked` is the model of `--model`.
///
/// One row for each runtime. A row reads only a format that a recorded run of the runtime
/// proves:
///
/// - Claude Code (`claude -p`, text output): when the account may not use the asked model, the
///   first line of the output is `Model "<asked>" is restricted by your organization's
///   settings. Using <model> instead.` Claude Code prints it at the start, before the first
///   request to a model; the text of the model comes at the end of the run. Only the first
///   line counts, the whole line must have this form, and the quoted name must be the model of
///   `--model`. A run without a replacement prints no model. In such a run the first line is
///   text of the model, and the log is a file that the model can write: a model that writes
///   this exact line there makes a wrong record. That is the reason why the name is only shown.
/// - Codex, the Copilot CLI and Hermes: no recorded run with a line that names the model.
pub fn from_output(runtime: Runtime, asked: Option<&str>, output: &str) -> Option<String> {
    // a first line that is not complete can be cut: it does not count
    let (first, _) = output.split_once('\n')?;
    let first = first.strip_suffix('\r').unwrap_or(first);
    match runtime {
        Runtime::Claude => claude_replacement(asked?, first),
        Runtime::Codex | Runtime::Copilot | Runtime::Hermes => None,
    }
}

/// The model of the replacement line of Claude Code, when the line is for the asked model.
fn claude_replacement(asked: &str, line: &str) -> Option<String> {
    let rest = line.strip_prefix("Model \"")?;
    let (requested, rest) =
        rest.split_once("\" is restricted by your organization's settings. Using ")?;
    let ran = rest.strip_suffix(" instead.")?;
    (requested == asked && valid_model(requested) && valid_model(ran)).then(|| ran.to_string())
}

/// The size of the log, when it is a regular file: where the output of the next wake command
/// starts. `None` for a log that is missing, a device or a pipe.
pub fn log_end(log: &Path) -> Option<u64> {
    let m = std::fs::metadata(log).ok()?;
    m.is_file().then_some(m.len())
}

/// The first [`HEAD_BYTES`] bytes of the log from `from`. `None` when the log is not a regular
/// file or is shorter than `from` (it was replaced).
pub fn output_since(log: &Path, from: u64) -> Option<String> {
    let mut f = std::fs::File::open(log).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.len() < from {
        return None;
    }
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.take(HEAD_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The record of the last wake command of a unit with `--runtime`: the file `model-ran` of the
/// state dir, one line `<epoch> <runtime> <asked or -> <ran or ->`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The end of the wake command.
    pub at: i64,
    pub runtime: Runtime,
    /// The model of `--model`; `None`: the unit has none (the default model of the runtime).
    pub asked: Option<String>,
    /// The model that the runtime reported; `None`: it reported none.
    pub ran: Option<String>,
}

impl Record {
    pub fn render(&self) -> String {
        let word = |m: &Option<String>| m.clone().unwrap_or_else(|| "-".into());
        format!(
            "{} {} {} {}\n",
            self.at,
            self.runtime.name(),
            word(&self.asked),
            word(&self.ran)
        )
    }

    /// The record of a file text. `None` for every text that [`Record::render`] does not write:
    /// the file is in a dir that a model can write, so each word is checked again.
    pub fn parse(text: &str) -> Option<Record> {
        let mut w = text.trim_end_matches('\n').split(' ');
        let (at, runtime, asked, ran) = (w.next()?, w.next()?, w.next()?, w.next()?);
        if w.next().is_some() {
            return None;
        }
        let model = |s: &str| match s {
            "-" => Some(None),
            m if valid_model(m) => Some(Some(m.to_string())),
            _ => None,
        };
        Some(Record {
            at: at.parse().ok().filter(|t| *t >= 0)?,
            runtime: Runtime::parse(runtime)?,
            asked: model(asked)?,
            ran: model(ran)?,
        })
    }

    /// The reported model, when it is not the model to expect: the model of the declared
    /// runtime label (`declared`, for example `claude-code/<model>`), else the asked model. An
    /// operator who accepts the model that ran declares it, and this is `None` again.
    pub fn unexpected(&self, declared: Option<&str>) -> Option<&str> {
        let ran = self.ran.as_deref()?;
        let expected = declared_model(declared).or(self.asked.as_deref());
        (expected != Some(ran)).then_some(ran)
    }

    /// The line `model asked: ...` of `wake status`.
    pub fn asked_line(&self) -> String {
        match &self.asked {
            Some(m) => format!("model asked: {m}"),
            None => "model asked: none (the default model of the runtime)".to_string(),
        }
    }

    /// The line `model ran: ...` of `wake status`.
    pub fn ran_line(&self) -> String {
        match &self.ran {
            Some(m) => format!("model ran: {m} (at {})", format_ts(self.at)),
            None => format!(
                "model ran: not reported by the runtime ({})",
                reported_by(self.runtime)
            ),
        }
    }

    /// The line of the wake log for a model that is not the one to expect, or `None`.
    pub fn log_line(&self, declared: Option<&str>) -> Option<String> {
        let ran = self.unexpected(declared)?;
        let asked = match &self.asked {
            Some(a) if a != ran => format!(", not {a} of --model"),
            _ => String::new(),
        };
        let board = match shown_label(declared) {
            Some(l) => format!("the agent declares {l} on the board"),
            None => "the declared runtime of the agent is not known here".to_string(),
        };
        Some(format!(
            "the runtime ran the model {ran}{asked}; {board}. The fix: crewboard doctor --setup"
        ))
    }
}

/// The declared label, when it is safe to show: the characters of a model name.
pub fn shown_label(declared: Option<&str>) -> Option<&str> {
    declared.filter(|l| valid_model(l))
}

/// The model of a declared runtime label, when the label has one.
fn declared_model(declared: Option<&str>) -> Option<&str> {
    Runtime::from_label(shown_label(declared)?)?.1
}

/// Read the record of a state dir.
pub fn read(state_dir: &Path) -> Option<Record> {
    Record::parse(&std::fs::read_to_string(state_dir.join(FILE)).ok()?)
}

/// The name of the record file in the state dir.
pub const FILE: &str = "model-ran";

/// The runtime label that the agent of a config dir declares (the key `runtime` of its agent
/// config, which `join` writes with the board field `Runtime`).
pub fn declared_label(config_dir: Option<&Path>, initiative: Option<&str>) -> Option<String> {
    let agent = crate::config::ConfigDir(config_dir?.to_path_buf())
        .load_agent(initiative?)
        .ok()?;
    Some(agent.runtime)
}

impl Flow<'_, '_> {
    /// After a wake command of a unit with `--runtime` ended: read the model that the runtime
    /// reported from the output of this wake (the log from `from`), write the record, and write
    /// one line to the log when it is not the declared model. A unit with `--wake-cmd` has no
    /// runtime to ask and no record.
    pub(super) fn note_model_ran(&self, from: Option<u64>) {
        let path = &self.s.paths.model_ran;
        let asked = self.s.direct.as_ref().map(|d| d.model.as_deref());
        // an asked name that is not a name to show gives no record: no line could match it
        let (Some(d), Some(asked)) = (&self.s.direct, asked.filter(|a| a.is_none_or(valid_model)))
        else {
            if path.exists() {
                best_effort_cleanup(std::fs::remove_file(path));
            }
            return;
        };
        let ran = from
            .and_then(|o| output_since(&self.s.paths.log, o))
            .and_then(|t| from_output(d.runtime, asked, &t));
        let rec = Record {
            at: self.clock.now(),
            runtime: d.runtime,
            asked: asked.map(str::to_string),
            ran,
        };
        self.put(path, rec.render().as_bytes());
        if rec.ran.is_none() {
            return;
        }
        let declared = declared_label(self.s.config_dir.as_deref(), self.s.initiative.as_deref());
        if let Some(line) = rec.log_line(declared.as_deref()) {
            self.log.say(&line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The output of a recorded `claude -p` wake (2026-12-11) whose account may not use the
    /// asked model, shortened; and the text of a wake without that line.
    const REPLACED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wake/model-ran/claude-print-model-replaced.txt"
    ));
    const PLAIN: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wake/model-ran/claude-print-plain.txt"
    ));

    #[test]
    fn claude_reports_the_model_of_its_replacement_line_for_the_asked_model() {
        let got = from_output(Runtime::Claude, Some("claude-sonnet-5-5"), REPLACED);
        assert_eq!(got.as_deref(), Some("claude-opus-4-6"));
        // a run without the line prints no model
        assert_eq!(
            from_output(Runtime::Claude, Some("claude-sonnet-5-5"), PLAIN),
            None
        );
        // the line names another model than --model, or the unit has no --model: not this wake
        assert_eq!(from_output(Runtime::Claude, Some("other"), REPLACED), None);
        assert_eq!(from_output(Runtime::Claude, None, REPLACED), None);
    }

    #[test]
    fn a_runtime_without_a_proven_line_reports_nothing() {
        for rt in [Runtime::Codex, Runtime::Copilot, Runtime::Hermes] {
            assert_eq!(
                from_output(rt, Some("claude-sonnet-5-5"), REPLACED),
                None,
                "{}",
                rt.name()
            );
            assert_eq!(
                reported_by(rt),
                format!(
                    "crewboard knows no output line of {} that names the model",
                    rt.name()
                )
            );
        }
    }

    #[test]
    fn only_the_whole_first_line_counts() {
        let line =
            "Model \"m-1\" is restricted by your organization's settings. Using m-2 instead.";
        let ran = |out: &str| from_output(Runtime::Claude, Some("m-1"), out);
        assert_eq!(ran(&format!("{line}\n")).as_deref(), Some("m-2"));
        assert_eq!(ran(&format!("{line}\r\nmore\n")).as_deref(), Some("m-2"));
        for bad in [
            // not the first line: the text of a model comes after the first line
            format!("Done.\n{line}\n"),
            format!("\n{line}\n"),
            // not the whole line
            format!(" {line}\n"),
            format!("note: {line}\n"),
            format!("{line} And more.\n"),
            // a first line that is cut
            line.to_string(),
            String::new(),
        ] {
            assert_eq!(ran(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_name_with_other_characters_is_no_model() {
        let ran = |name: &str| {
            from_output(
                Runtime::Claude,
                Some("m-1"),
                &format!(
                    "Model \"m-1\" is restricted by your organization's settings. Using {name} instead.\n"
                ),
            )
        };
        assert_eq!(ran("vendor/m_2:1.5").as_deref(), Some("vendor/m_2:1.5"));
        let long = "m".repeat(MAX_MODEL_CHARS + 1);
        for bad in [
            "",
            "m 2",
            "m;rm",
            "$(id)",
            "`id`",
            "m'2",
            "m\"2",
            "-m",
            "--model",
            "m\u{1b}[31m",
            "m\u{e4}",
            "m|2",
            "m&2",
            "m>2",
            "m\\2",
            long.as_str(),
        ] {
            assert_eq!(ran(bad), None, "{bad:?}");
            assert!(!valid_model(bad), "{bad:?}");
        }
        assert!(valid_model(&"m".repeat(MAX_MODEL_CHARS)));
        // the asked name is checked too
        assert_eq!(
            from_output(
                Runtime::Claude,
                Some("m 1"),
                "Model \"m 1\" is restricted by your organization's settings. Using m-2 instead.\n"
            ),
            None
        );
    }

    fn rec(asked: Option<&str>, ran: Option<&str>) -> Record {
        Record {
            at: 1_797_002_452,
            runtime: Runtime::Claude,
            asked: asked.map(str::to_string),
            ran: ran.map(str::to_string),
        }
    }

    #[test]
    fn the_record_reads_back_and_a_changed_file_is_no_record() {
        for r in [
            rec(Some("claude-sonnet-5-5"), Some("claude-opus-4-6")),
            rec(Some("m"), None),
            rec(None, None),
        ] {
            assert_eq!(Record::parse(&r.render()), Some(r));
        }
        assert_eq!(
            rec(Some("a"), Some("b")).render(),
            "1797002452 claude a b\n"
        );
        for bad in [
            "",
            "1797002452 claude a\n",
            "1797002452 claude a b c\n",
            "x claude a b\n",
            "-5 claude a b\n",
            "1797002452 gemini a b\n",
            "1797002452 claude a $(id)\n",
            "1797002452 claude a b;c\n",
            "1797002452 claude  b\n",
            "1797002452 claude a -b\n",
        ] {
            assert_eq!(Record::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_lines_of_wake_status() {
        let r = rec(Some("claude-sonnet-5-5"), Some("claude-opus-4-6"));
        assert_eq!(r.asked_line(), "model asked: claude-sonnet-5-5");
        assert_eq!(
            r.ran_line(),
            "model ran: claude-opus-4-6 (at 2026-12-11T15:20:52Z)"
        );
        let r = rec(None, None);
        assert_eq!(
            r.asked_line(),
            "model asked: none (the default model of the runtime)"
        );
        assert_eq!(
            r.ran_line(),
            "model ran: not reported by the runtime (claude names a model only when it replaces the model of --model)"
        );
    }

    #[test]
    fn a_model_that_is_not_the_declared_one_gets_a_line_and_a_declared_one_gets_none() {
        let r = rec(Some("claude-sonnet-5-5"), Some("claude-opus-4-6"));
        assert_eq!(
            r.log_line(Some("claude-code/claude-sonnet-5-5")).as_deref(),
            Some(
                "the runtime ran the model claude-opus-4-6, not claude-sonnet-5-5 of --model; the agent declares claude-code/claude-sonnet-5-5 on the board. The fix: crewboard doctor --setup"
            )
        );
        // a label without a model: the asked model is the one to expect
        assert_eq!(r.unexpected(Some("claude-code")), Some("claude-opus-4-6"));
        // no agent config here
        assert_eq!(
            r.log_line(None).as_deref(),
            Some(
                "the runtime ran the model claude-opus-4-6, not claude-sonnet-5-5 of --model; the declared runtime of the agent is not known here. The fix: crewboard doctor --setup"
            )
        );
        // the operator declared the model that ran: no line
        assert_eq!(r.log_line(Some("claude-code/claude-opus-4-6")), None);
        // a label with other characters is not shown and not used
        assert_eq!(
            r.unexpected(Some("claude-code/$(id)")),
            Some("claude-opus-4-6")
        );
        assert!(
            !r.log_line(Some("claude-code/$(id)")).unwrap().contains('$'),
            "the label is not shown"
        );
        // nothing reported: nothing to say
        assert_eq!(rec(Some("m"), None).log_line(Some("claude-code/x")), None);
    }

    #[test]
    fn the_output_of_a_wake_starts_where_the_log_ended() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("wake.log");
        assert_eq!(log_end(&log), None, "no log");
        std::fs::write(&log, "old line\n").unwrap();
        let from = log_end(&log).unwrap();
        assert_eq!(from, 9);
        std::fs::write(&log, format!("old line\n{REPLACED}")).unwrap();
        let out = output_since(&log, from).unwrap();
        assert!(out.starts_with("Model \"claude-sonnet-5-5\" is restricted"));
        assert!(out.len() <= 1024);
        // a log that was replaced by a shorter one, and a dir
        std::fs::write(&log, "new\n").unwrap();
        assert_eq!(output_since(&log, from), None);
        assert_eq!(log_end(d.path()), None);
        assert_eq!(output_since(d.path(), 0), None);
        assert_eq!(read(d.path()), None);
        std::fs::write(d.path().join(FILE), "1797002452 claude a b\n").unwrap();
        assert_eq!(read(d.path()).unwrap().ran.as_deref(), Some("b"));
    }
}
