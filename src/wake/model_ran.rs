//! The model that a wake really ran. `--model` is the model that the operator asked for; a
//! runtime can run another one (an account that may not use the asked model), and a unit without
//! `--model` runs the default of the runtime. Each wake reads what the runtime reports about the
//! model: a line of its output ([`from_output`]), the JSON result of the run
//! ([`claude_result`]) or its usage file ([`copilot_usage`]). The wake writes the name to
//! `model-ran` in the state dir ([`Record`]) and writes one line to the log when it is not the
//! model that the agent declares.
//!
//! The output of a runtime is text that a model controls, and so is a file in the state dir. So the name is display information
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
const HEAD_BYTES: u64 = 4096;

/// The file in the state dir that holds the standard output of a runtime whose result is JSON,
/// while the wake command runs. The wake writes the text of the result to the log and removes
/// the file.
pub const OUTPUT_FILE: &str = "runtime-output";

/// The file in the state dir that holds the help text of a runtime while the wake reads it;
/// like [`OUTPUT_FILE`] it has no name while the command runs.
pub const HELP_FILE: &str = "runtime-help";

/// The name of the file where a runtime writes the usage of one wake (the Copilot CLI,
/// `--usage-output-file`). It is in a dir that the wake makes for that wake only, outside the
/// state dir and the work dir, and removes after the read.
pub const USAGE_FILE: &str = "usage.json";

/// The largest output or usage file that is parsed. A larger output goes to the log as it is.
pub const MAX_PARSED_BYTES: u64 = 16 * 1024 * 1024;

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
        Runtime::Claude => "this wake of claude ended without a JSON result that names a model",
        Runtime::Codex => "this wake of codex printed no header with a model line",
        Runtime::Copilot => "this wake of copilot wrote no usage file that names a model",
        Runtime::Hermes => "crewboard knows no output line of hermes that names the model",
    }
}

/// The model that the runtime names in a line at the start of the output of one wake (`output`
/// begins at the first byte that the wake command wrote). `None`: no such line. `asked` is the
/// model of `--model`.
///
/// One row for each runtime:
///
/// - Claude Code (`claude -p`): when the account may not use the asked model, the first line of
///   the output is `Model "<asked>" is restricted by your organization's settings. Using
///   <model> instead.` (a recorded run proves it). Claude Code prints it at the start, before
///   the first request to a model. Only the first line counts, the whole line must have this
///   form, and the quoted name must be the model of `--model`. A wake of Claude Code names
///   the model in its JSON result ([`claude_result`]), which wins; the line counts only for a
///   wake without a JSON result.
/// - Codex (`codex exec`): the header that `codex exec` prints before the first request to a
///   model: a line `OpenAI Codex v<version> ...`, a line `--------`, lines `<key>: <value>` and
///   a line `--------`. The value of the one line `model: ` counts. A recorded run of Codex
///   0.172.0 has this header on standard error, after a line `Reading additional input from
///   stdin...`. The header counts only at the start of the output, after that line or
///   without it.
/// - The Copilot CLI names the model in its usage file ([`copilot_usage`]).
/// - Hermes: nothing that names the model is known for `hermes chat -q`.
///
/// The log is a file that the model of a wake can write: a model that writes such lines there
/// before the runtime does makes a wrong record. That is the reason why the name is only shown.
pub fn from_output(runtime: Runtime, asked: Option<&str>, output: &str) -> Option<String> {
    match runtime {
        Runtime::Claude => {
            // a first line that is not complete can be cut: it does not count
            let (first, _) = output.split_once('\n')?;
            claude_replacement(asked?, first.strip_suffix('\r').unwrap_or(first))
        }
        Runtime::Codex => codex_header(output),
        Runtime::Copilot | Runtime::Hermes => None,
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

/// The model of the header of `codex exec`: the one `model: ` line between the two divider
/// lines. The header counts only at the start of the output: its first line is the first line
/// of the output that is not empty, or the line after [`CODEX_STDIN_NOTE`] there. A header
/// after other lines can be text that a model printed, so it does not count. A header that is
/// cut (no second divider) or has two model lines does not count.
fn codex_header(output: &str) -> Option<String> {
    let mut lines = output
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .skip_while(|l| l.is_empty());
    let mut first = lines.next()?;
    if first == CODEX_STDIN_NOTE {
        first = lines.next()?;
    }
    if !first.starts_with("OpenAI Codex v") || lines.next()? != CODEX_DIVIDER {
        return None;
    }
    let mut model: Option<&str> = None;
    for l in lines {
        if l == CODEX_DIVIDER {
            return model.filter(|m| valid_model(m)).map(str::to_string);
        }
        if let Some(m) = l.strip_prefix("model: ") {
            if model.is_some() {
                return None;
            }
            model = Some(m);
        }
    }
    None
}

/// The line that `codex exec` prints before its header when its standard input is no terminal.
const CODEX_STDIN_NOTE: &str = "Reading additional input from stdin...";

const CODEX_DIVIDER: &str = "--------";

/// Is `ran` the model `expected`: the same name, the name with a date after it
/// (`<expected>-<8 digits>`, the dated form that a runtime reports for a name without a date),
/// or an alias of it.
///
/// An alias is a word of ASCII letters only that is one of the parts of `ran` between `-`, but
/// not the first part: `sonnet` for `claude-sonnet-4-5`. Letters do not differ by case. The
/// first part is a vendor or a family (`claude`, `gpt`), not a model. A word with a digit is a
/// model name of its own (`o3` is not `o3-mini`). The rule needs no list of models, so a size
/// word matches too (`mini` for `gpt-5-mini`): a name that is no alias of the runtime is not
/// what an operator writes in `--model`.
pub fn same_model(expected: &str, ran: &str) -> bool {
    let dated = ran
        .strip_prefix(expected)
        .and_then(|r| r.strip_prefix('-'))
        .is_some_and(|d| d.len() == 8 && d.bytes().all(|c| c.is_ascii_digit()));
    let alias = !expected.is_empty()
        && expected.bytes().all(|c| c.is_ascii_alphabetic())
        && ran
            .split('-')
            .skip(1)
            .any(|p| p.eq_ignore_ascii_case(expected));
    ran == expected || dated || alias
}

/// The one model to show of the models of a run (a name and its output tokens): the name that
/// is the asked model when it has output tokens, else the name with the most output tokens (a
/// runtime can use a small model for side jobs beside the model of the run), else the first
/// name. A name that is no model name to show does not count.
fn main_model(models: Vec<(String, u64)>, asked: Option<&str>) -> Option<String> {
    let mut names: Vec<(String, u64)> =
        models.into_iter().filter(|(k, _)| valid_model(k)).collect();
    names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let hit = asked.and_then(|a| {
        names
            .iter()
            .position(|(k, tokens)| *tokens > 0 && same_model(a, k))
    });
    (!names.is_empty()).then(|| names.swap_remove(hit.unwrap_or(0)).0)
}

/// What the standard output of a `claude -p --output-format json` run holds.
#[derive(Debug, PartialEq, Eq)]
pub struct ClaudeResult<'a> {
    /// The lines before the JSON result, as they are.
    pub before: &'a str,
    /// The text of the result (the key `result`): what `claude -p` prints without the JSON
    /// mode. `None`: the result has no text (a run that ended at a limit).
    pub text: Option<String>,
    /// The model of the run, from the keys of `modelUsage`.
    pub model: Option<String>,
}

/// Read the standard output of `claude -p --output-format json`: its last line is one JSON
/// object with `"type":"result"` (with `--verbose` a JSON list whose last such object counts).
/// The key `modelUsage` is an object with one key for each model that the run used; the values
/// hold `outputTokens` and `canonicalModel`, the name of the model without the marks of a
/// variant. The name of a model is its `canonicalModel` when that is a name to show, else the
/// key. `None`: the output does not end with such a result, and the caller keeps the output as
/// it is.
///
/// A recorded run of Claude Code 2.1.345 has this shape (one object in one line, one model).
/// The list of `--verbose` and a run with more than one model are not recorded.
pub fn claude_result<'a>(stdout: &'a str, asked: Option<&str>) -> Option<ClaudeResult<'a>> {
    use serde_json::Value;
    let body = stdout.trim_end();
    let start = body.rfind('\n').map_or(0, |i| i + 1);
    let is_result = |r: &ResultLine| r.kind.as_ref().and_then(Value::as_str) == Some("result");
    let result = match serde_json::from_str::<ResultOutput>(&body[start..]).ok()? {
        ResultOutput::List(a) => a.into_iter().rev().find(is_result)?,
        ResultOutput::One(r) if is_result(&r) => r,
        ResultOutput::One(_) => return None,
    };
    let name = |key: &str, v: &Value| {
        let canonical = v.get("canonicalModel").and_then(Value::as_str);
        canonical
            .filter(|c| valid_model(c))
            .unwrap_or(key)
            .to_string()
    };
    let tokens = |v: &Value| v.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
    let model = result
        .model_usage
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|m| {
            let models = m.iter().map(|(k, v)| (name(k, v), tokens(v))).collect();
            main_model(models, asked)
        });
    Some(ClaudeResult {
        before: &stdout[..start],
        text: result
            .result
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_string),
        model,
    })
}

/// The keys of a result of Claude Code that the wake reads; the other keys are not kept. Each
/// value keeps its JSON form, so a key with another type than the known one is not a fault of
/// the whole result.
#[derive(serde::Deserialize)]
struct ResultLine {
    #[serde(rename = "type")]
    kind: Option<serde_json::Value>,
    result: Option<serde_json::Value>,
    #[serde(rename = "modelUsage")]
    model_usage: Option<serde_json::Value>,
}

/// The last line of the standard output: one result, or the list of `--verbose`.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum ResultOutput {
    One(ResultLine),
    List(Vec<ResultLine>),
}

/// What the log gets for the standard output of a Claude Code wake in the JSON mode: the lines
/// before the result and the text of the result, which is what the text mode prints. An output
/// without a result, or a result without a text, goes to the log as it is.
pub fn readable(stdout: &str, result: Option<&ClaudeResult>) -> String {
    match result {
        Some(ClaudeResult {
            before,
            text: Some(t),
            ..
        }) => {
            let end = if t.ends_with('\n') { "" } else { "\n" };
            format!("{before}{t}{end}")
        }
        _ => stdout.to_string(),
    }
}

/// The model of the usage file of the Copilot CLI (`--usage-output-file`, Copilot CLI 1.0.80 or
/// later): the keys of `agentMetrics.main.modelMetrics` (the models of the main agent, from
/// 1.0.81), else the keys of `modelMetrics` (all models of the session). The values hold `usage.outputTokens`.
///
/// A recorded file of Copilot CLI 1.0.117 has this shape (one model, no subagent); `copilot
/// help billing` and the API schema of that version name the keys.
pub fn copilot_usage(text: &str, asked: Option<&str>) -> Option<String> {
    use serde_json::Value;
    let v: Value = serde_json::from_str(text).ok()?;
    let models = |v: &Value| {
        v.get("modelMetrics")
            .and_then(Value::as_object)
            .filter(|m| !m.is_empty())
            .cloned()
    };
    let main = v
        .get("agentMetrics")
        .and_then(|a| a.get("main"))
        .and_then(models);
    let tokens = |m: &Value| {
        m.get("usage")
            .and_then(|u| u.get("outputTokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let models = main.or_else(|| models(&v))?;
    main_model(
        models.iter().map(|(k, m)| (k.clone(), tokens(m))).collect(),
        asked,
    )
}

/// The text of a file that a runtime wrote, when it is a regular file of at most
/// [`MAX_PARSED_BYTES`]. A symbolic link at the path is not followed, and the open does not
/// wait for a pipe: the kind of the file is checked on the open handle.
pub fn read_runtime_file(path: &Path) -> Option<String> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(not(unix))]
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let f = o.open(path).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.len() > MAX_PARSED_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    f.take(MAX_PARSED_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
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
    /// runtime label (`declared`, for example `claude-code/<model>`), else the asked model. The
    /// dated form of the expected name is the expected model ([`same_model`]). An operator who
    /// accepts the model that ran declares it, and this is `None` again.
    pub fn unexpected(&self, declared: Option<&str>) -> Option<&str> {
        let ran = self.ran.as_deref()?;
        // a unit without --model whose agent declares no model expects none
        let expected = declared_model(declared).or(self.asked.as_deref())?;
        (!same_model(expected, ran)).then_some(ran)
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
            Some(a) if !same_model(a, ran) => format!(", not {a} of --model"),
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
    /// reported for this wake, write the record, and write one line to the log when it is not
    /// the declared model. `from` is where the output of this wake starts in the log,
    /// `stdout` is the standard output of a runtime whose result is JSON, and `usage` is the
    /// text of the usage file of the runtime. A unit with `--wake-cmd` has no runtime to ask
    /// and no record.
    pub(super) fn note_model_ran(
        &self,
        from: Option<u64>,
        stdout: Option<&str>,
        usage: Option<String>,
    ) {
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
        let head = from.and_then(|o| output_since(&self.s.paths.log, o));
        let line = |t: Option<&str>| t.and_then(|t| from_output(d.runtime, asked, t));
        let ran = match d.runtime {
            // a JSON result is the word of the runtime about this run: it wins. The log is a
            // file in a dir that the model of a wake can write, so the replacement line counts
            // only without a JSON result, and the standard output comes before the log.
            Runtime::Claude => match stdout.map(|t| (t, claude_result(t, asked))) {
                Some((_, Some(result))) => result.model,
                Some((t, None)) => line(Some(t)).or_else(|| line(head.as_deref())),
                None => line(head.as_deref()),
            },
            Runtime::Codex | Runtime::Hermes => line(head.as_deref()),
            Runtime::Copilot => usage.and_then(|t| copilot_usage(&t, asked)),
        };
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
    /// Recorded runs of 2026-12-14, with the ids and the paths replaced: the standard output of
    /// `claude -p --output-format json` (Claude Code 2.1.345), the standard error of `codex
    /// exec` (Codex 0.172.0) and a usage file of the Copilot CLI 1.0.117.
    const CLAUDE_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wake/model-ran/claude-print-json-result.json"
    ));
    const CODEX: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wake/model-ran/codex-exec-stderr.txt"
    ));
    const COPILOT_USAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wake/model-ran/copilot-usage.json"
    ));
    /// Made for the test in the recorded shape: a run with two models (not recorded).
    const TWO_MODELS: &str = r#"{"type":"result","subtype":"success","result":"Done.","modelUsage":{"claude-haiku-4-5-20251001":{"outputTokens":133,"canonicalModel":"claude-haiku-4-5-20251001"},"claude-opus-4-6[1m]":{"outputTokens":2408,"canonicalModel":"claude-opus-4-6"}}}"#;

    #[test]
    fn claude_names_the_model_in_its_json_result_and_the_log_gets_the_text() {
        // the recorded run: one model, and the text of the result is what the log gets
        let r = claude_result(CLAUDE_JSON, None).expect("a result");
        assert_eq!(r.model.as_deref(), Some("claude-haiku-4-5"));
        assert_eq!((r.before, r.text.as_deref()), ("", Some("ok")));
        assert_eq!(readable(CLAUDE_JSON, Some(&r)), "ok\n");
        // two models, no --model: the one with the most output tokens, not the small one of
        // side jobs; its name is the canonical one, not the key with the mark of a variant
        let ran = |asked: Option<&str>| claude_result(TWO_MODELS, asked).unwrap().model;
        assert_eq!(ran(None).as_deref(), Some("claude-opus-4-6"));
        // the asked model ran, also in its dated form or as an alias, beside a model with
        // more tokens
        assert_eq!(
            ran(Some("claude-opus-4-6")).as_deref(),
            Some("claude-opus-4-6")
        );
        for asked in ["claude-haiku-4-5", "haiku"] {
            assert_eq!(
                ran(Some(asked)).as_deref(),
                Some("claude-haiku-4-5-20251001"),
                "{asked}"
            );
        }
        // another asked model: the one that did the work
        assert_eq!(
            ran(Some("claude-sonnet-5-5")).as_deref(),
            Some("claude-opus-4-6")
        );
        // a canonical name that is no name to show: the key counts
        let out =
            r#"{"type":"result","result":"x","modelUsage":{"m-1":{"canonicalModel":"$(id)"}}}"#;
        assert_eq!(
            claude_result(out, None).unwrap().model.as_deref(),
            Some("m-1")
        );
    }

    #[test]
    fn an_output_that_is_no_json_result_stays_as_it_is() {
        for out in [
            PLAIN,
            "",
            "{\"type\":\"result\"",
            "{\"type\":\"other\",\"result\":\"x\"}\n",
            "[1,2]\n",
            "\"result\"\n",
        ] {
            assert_eq!(claude_result(out, None), None, "{out:?}");
            assert_eq!(readable(out, None), out);
        }
        // a result without a text (a run that ended at a limit): the log gets the JSON, and
        // the model still counts
        let out = "{\"type\":\"result\",\"subtype\":\"error_max_turns\",\"modelUsage\":{\"m-1\":{\"outputTokens\":5}}}\n";
        let r = claude_result(out, None).unwrap();
        assert_eq!((r.text.as_deref(), r.model.as_deref()), (None, Some("m-1")));
        assert_eq!(readable(out, Some(&r)), out);
        // lines before the result stay; a result without modelUsage names no model
        let out = "a warning\n{\"type\":\"result\",\"result\":\"Done.\"}\n";
        let r = claude_result(out, None).unwrap();
        assert_eq!((r.before, r.model.as_deref()), ("a warning\n", None));
        assert_eq!(readable(out, Some(&r)), "a warning\nDone.\n");
        // --verbose prints a list: the last result of it counts
        let out = "[{\"type\":\"system\"},{\"type\":\"result\",\"result\":\"Done.\\n\",\"modelUsage\":{\"m-2\":{}}}]";
        let r = claude_result(out, None).unwrap();
        assert_eq!(r.model.as_deref(), Some("m-2"));
        assert_eq!(readable(out, Some(&r)), "Done.\n");
        // a key that is no model name to show does not count
        let out = "{\"type\":\"result\",\"result\":\"x\",\"modelUsage\":{\"$(id)\":{\"outputTokens\":9},\"m 2\":{}}}";
        assert_eq!(claude_result(out, None).unwrap().model, None);
    }

    #[test]
    fn codex_names_the_model_in_the_header_of_its_output() {
        let ran = |out: &str| from_output(Runtime::Codex, Some("gpt-x"), out);
        // the recorded standard error: one line of Codex comes before the header
        assert!(CODEX.starts_with("Reading additional input from stdin...\nOpenAI Codex v"));
        assert_eq!(ran(CODEX).as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(
            from_output(Runtime::Codex, None, CODEX).as_deref(),
            Some("gpt-6.1-sol")
        );
        // the same output without the line about standard input, and after empty lines
        let no_note = CODEX.split_once('\n').unwrap().1;
        assert!(no_note.starts_with("OpenAI Codex v"));
        assert_eq!(ran(no_note).as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(ran(&format!("\n\n{CODEX}")).as_deref(), Some("gpt-6.1-sol"));
        // a header after another line can be text of a model: it does not count, also when
        // the real header follows it
        let forged = "OpenAI Codex v0.172.0\n--------\nmodel: m-forged\n--------\n";
        for bad in [
            format!("a line\n{forged}"),
            format!("a line\n{CODEX}"),
            format!("Reading additional input from stdin...\na line\n{forged}{no_note}"),
            format!("hook: SessionStart\n{forged}{CODEX}"),
        ] {
            assert_eq!(ran(&bad), None, "{bad:?}");
        }
        // the header counts once: a `model:` line that the model prints later is no header
        assert_eq!(
            ran(&format!("{CODEX}codex\nmodel: m-9\n--------\n")).as_deref(),
            Some("gpt-6.1-sol")
        );
        let head = "OpenAI Codex v1.0.0\n--------\n";
        assert_eq!(
            ran(&format!("{head}model: m-1\r\n--------\r\n")).as_deref(),
            Some("m-1")
        );
        for bad in [
            // no header, and a model line outside a header
            "model: m-1\n".to_string(),
            "OpenAI Codex v1.0.0\nmodel: m-1\n--------\n".to_string(),
            // a header that is cut, without a model line, or with two
            format!("{head}model: m-1\n"),
            format!("{head}workdir: /w\n--------\nmodel: m-1\n"),
            format!("{head}model: m-1\nmodel: m-2\n--------\n"),
            // a name with other characters
            format!("{head}model: $(id)\n--------\n"),
            format!("{head}model: \n--------\n"),
        ] {
            assert_eq!(ran(&bad), None, "{bad:?}");
        }
        // the header of Codex is no line of another runtime
        assert_eq!(from_output(Runtime::Claude, Some("gpt-x"), CODEX), None);
    }

    #[test]
    fn copilot_names_the_model_in_its_usage_file() {
        // the recorded file: one model
        assert_eq!(
            copilot_usage(COPILOT_USAGE, None).as_deref(),
            Some("mai-code-2-flash")
        );
        // the model of the main agent, not the model of a subagent with more tokens (made
        // for the test in the recorded shape)
        let two = r#"{"modelMetrics":{"m-1":{"usage":{"outputTokens":2}},"m-2":{"usage":{"outputTokens":7}}},"agentMetrics":{"main":{"modelMetrics":{"m-1":{"usage":{"outputTokens":2}}}},"explore":{"modelMetrics":{"m-2":{"usage":{"outputTokens":7}}}}}}"#;
        assert_eq!(copilot_usage(two, None).as_deref(), Some("m-1"));
        // a file without agentMetrics (Copilot CLI 1.0.80): the models of the session
        let old = r#"{"totalNanoAiu":1,"modelMetrics":{"m-1":{"usage":{"outputTokens":2}},"m-2":{"usage":{"outputTokens":7}}}}"#;
        assert_eq!(copilot_usage(old, None).as_deref(), Some("m-2"));
        assert_eq!(copilot_usage(old, Some("m-1")).as_deref(), Some("m-1"));
        // the asked model without output tokens did no work: the other model is the one
        let idle = r#"{"modelMetrics":{"m-1":{"usage":{"outputTokens":0}},"m-2":{"usage":{"outputTokens":7}}}}"#;
        assert_eq!(copilot_usage(idle, Some("m-1")).as_deref(), Some("m-2"));
        for bad in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"modelMetrics":{}}"#,
            r#"{"modelMetrics":["m-1"]}"#,
            r#"{"modelMetrics":{"$(id)":{}}}"#,
        ] {
            assert_eq!(copilot_usage(bad, None), None, "{bad:?}");
        }
    }

    #[test]
    fn a_dated_name_and_an_alias_are_the_same_model_and_no_other_name_is() {
        for (e, r) in [
            ("m-1", "m-1"),
            ("claude-haiku-4-5", "claude-haiku-4-5-20251001"),
            // an alias: the asked word is one part of the reported name
            ("sonnet", "claude-sonnet-4-5"),
            ("opus", "claude-opus-4-6-20260101"),
            ("Sonnet", "claude-sonnet-4-5"),
            // a size word is one part too: the rule has no list of models
            ("mini", "gpt-5-mini"),
        ] {
            assert!(same_model(e, r), "{e} {r}");
        }
        for (e, r) in [
            ("claude-opus-4", "claude-opus-4-6"),
            ("m-1", "m-1-2025100"),
            ("m-1", "m-1-202510011"),
            ("m", "m20251001"),
            ("m-20251001", "m"),
            // another family, a part of a part, and a word of digits only
            ("sonnet", "claude-opus-4-6"),
            ("son", "claude-sonnet-4-5"),
            ("claude-sonnet", "claude-sonnet-4-5"),
            ("4", "claude-opus-4-6"),
            // the first part is a vendor or a family, not a model
            ("gpt", "gpt-5"),
            ("claude", "claude-opus-4-6"),
            // a word with a digit is a model name of its own
            ("o3", "o3-mini"),
            ("o1", "gpt-o1-pro"),
            ("4o", "gpt-4o-mini"),
            ("", "claude-opus-4-6"),
        ] {
            assert!(!same_model(e, r), "{e} {r}");
        }
        // an alias gets no line; the status lines still show both names
        let r = rec(Some("sonnet"), Some("claude-sonnet-4-5"));
        assert_eq!(r.unexpected(None), None);
        assert_eq!(r.unexpected(Some("claude-code/sonnet")), None);
        assert_eq!(r.log_line(Some("claude-code/sonnet")), None);
        assert_eq!(r.asked_line(), "model asked: sonnet");
        assert!(
            r.ran_line()
                .starts_with("model ran: claude-sonnet-4-5 (at ")
        );
        // the alias of another family is another model
        let r = rec(Some("sonnet"), Some("claude-opus-4-6"));
        assert_eq!(r.unexpected(None), Some("claude-opus-4-6"));
        assert_eq!(
            r.log_line(None).as_deref(),
            Some(
                "the runtime ran the model claude-opus-4-6, not sonnet of --model; the declared runtime of the agent is not known here. The fix: crewboard doctor --setup"
            )
        );
        let r = rec(Some("claude-haiku-4-5"), Some("claude-haiku-4-5-20251001"));
        assert_eq!(r.unexpected(None), None);
        assert_eq!(r.unexpected(Some("claude-code/claude-haiku-4-5")), None);
        assert_eq!(r.log_line(Some("claude-code")), None);
        // a unit without --model whose agent declares no model expects none
        let r = rec(None, Some("claude-opus-4-6"));
        assert_eq!(r.unexpected(None), None);
        assert_eq!(r.unexpected(Some("claude-code")), None);
        assert_eq!(
            r.log_line(Some("claude-code/claude-sonnet-5-5")).as_deref(),
            Some(
                "the runtime ran the model claude-opus-4-6; the agent declares claude-code/claude-sonnet-5-5 on the board. The fix: crewboard doctor --setup"
            )
        );
    }

    #[test]
    fn a_runtime_file_is_read_only_when_it_is_a_regular_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(USAGE_FILE);
        assert_eq!(read_runtime_file(&f), None);
        std::fs::write(&f, "{}").unwrap();
        assert_eq!(read_runtime_file(&f).as_deref(), Some("{}"));
        assert_eq!(read_runtime_file(d.path()), None);
        #[cfg(unix)]
        {
            let link = d.path().join("link");
            std::os::unix::fs::symlink(&f, &link).unwrap();
            assert_eq!(read_runtime_file(&link), None, "a link is not followed");
            // a pipe without a writer: the open does not wait, and a pipe is no file to read
            let pipe = d.path().join("pipe");
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            assert_eq!(read_runtime_file(&pipe), None);
        }
    }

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
    fn a_line_of_another_runtime_reports_nothing() {
        for rt in [Runtime::Codex, Runtime::Copilot, Runtime::Hermes] {
            assert_eq!(
                from_output(rt, Some("claude-sonnet-5-5"), REPLACED),
                None,
                "{}",
                rt.name()
            );
        }
        // Hermes has no known output that names the model: every line gives nothing
        assert_eq!(from_output(Runtime::Hermes, None, CODEX), None);
        assert_eq!(
            reported_by(Runtime::Hermes),
            "crewboard knows no output line of hermes that names the model"
        );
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
            "model ran: not reported by the runtime (this wake of claude ended without a JSON result that names a model)"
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
        assert!(out.len() <= 4096);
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
