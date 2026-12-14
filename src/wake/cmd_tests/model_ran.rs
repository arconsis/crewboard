//! The model that a wake really ran: the record `model-ran` of the state dir and the line of
//! the log. The runtime is a shell script that prints a recorded output.

use super::*;
use crate::wake::model_ran::{self, Record};

const LINE: &str = "Model \"claude-sonnet-5-5\" is restricted by your organization's settings. Using claude-opus-4-6 instead.";

/// A runtime that prints `text`.
fn runtime(rig: &Rig, text: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let out = rig.p("rt.out");
    std::fs::write(&out, text).unwrap();
    let p = rig.p("fake-runtime");
    std::fs::write(&p, format!("#!/bin/sh\ncat '{}'\n", out.display())).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

/// One wake of a dev agent with `--runtime` and `--model`.
fn wake(rig: &Rig, runtime_name: &str, bin: &str, model: Option<&str>) -> u8 {
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let wds = wd.to_string_lossy().into_owned();
    let mut extra = vec![
        "--runtime",
        runtime_name,
        "--runtime-bin",
        bin,
        "--work-dir",
        &wds,
        "--agent",
        "dev@host-a",
        "--initiative",
        "demo",
    ];
    if runtime_name == "claude" {
        extra.push("--no-events-hook");
    }
    if let Some(m) = model {
        extra.extend(["--model", m]);
    }
    let mut st = Scripted::new(&["0||", "0|EVENT 1|", "0||"]);
    rig.run(&mut st, &extra)
}

fn record(rig: &Rig) -> Option<Record> {
    model_ran::read(&rig.state())
}

#[test]
fn mr1_a_replaced_model_is_recorded_and_the_log_says_it_at_each_wake() {
    let rig = Rig::new();
    let bin = runtime(&rig, &format!("{LINE}\nTicket 12 is done.\n"));
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-sonnet-5-5")), 0);
    let r = record(&rig).expect("a record");
    assert_eq!(
        (r.at, r.runtime.name(), r.asked.as_deref(), r.ran.as_deref()),
        (
            NOW,
            "claude",
            Some("claude-sonnet-5-5"),
            Some("claude-opus-4-6")
        )
    );
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} claude claude-sonnet-5-5 claude-opus-4-6\n").as_str())
    );
    let said = "poll-and-wake: the runtime ran the model claude-opus-4-6, not claude-sonnet-5-5 of --model; the declared runtime of the agent is not known here. The fix: crewboard doctor --setup\n";
    let log = rig.log();
    assert_eq!(log.matches(said).count(), 1, "{log}");
    // the line comes after the output of the runtime and before the end of the wake
    let at = |t: &str| log.find(t).unwrap_or_else(|| panic!("{t} in {log}"));
    assert!(at("Ticket 12 is done.") < at(said) && at(said) < at("wake finished OK"));
    assert!(rig.stderr().contains(said), "{}", rig.stderr());
    // the next wake says it again: one line each wake
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-sonnet-5-5")), 0);
    assert_eq!(rig.log().matches(said).count(), 2, "{}", rig.log());
}

#[test]
fn mr2_a_wake_without_the_line_records_that_nothing_was_reported() {
    let rig = Rig::new();
    // an older record of a replaced model
    let bin = runtime(&rig, &format!("{LINE}\n"));
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-sonnet-5-5")), 0);
    assert!(record(&rig).unwrap().ran.is_some());
    // the operator changed --model: the runtime prints no line, and the old model goes
    let bin = runtime(&rig, "Nothing to do.\n");
    let before = rig.log().matches("the runtime ran the model").count();
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-opus-4-6")), 0);
    let r = record(&rig).unwrap();
    assert_eq!(
        (r.asked.as_deref(), r.ran.as_deref()),
        (Some("claude-opus-4-6"), None)
    );
    assert_eq!(
        rig.log().matches("the runtime ran the model").count(),
        before,
        "no new line"
    );
    // a unit without --model
    assert_eq!(wake(&rig, "claude", &bin, None), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} claude - -\n").as_str())
    );
}

#[test]
fn mr3_a_line_that_is_not_the_first_line_or_not_for_the_asked_model_does_not_count() {
    for (text, asked) in [
        // the text of a model comes after the first line of the output
        (format!("Done.\n{LINE}\n"), "claude-sonnet-5-5"),
        // the line names another model than --model
        (format!("{LINE}\n"), "claude-haiku-9"),
        // a name with other characters
        (
            "Model \"m\" is restricted by your organization's settings. Using $(id) instead.\n"
                .to_string(),
            "m",
        ),
    ] {
        let rig = Rig::new();
        let bin = runtime(&rig, &text);
        assert_eq!(wake(&rig, "claude", &bin, Some(asked)), 0);
        assert_eq!(record(&rig).unwrap().ran, None, "{text:?}");
        assert!(
            !rig.log().contains("the runtime ran the model"),
            "{}",
            rig.log()
        );
    }
}

#[test]
fn mr4_a_runtime_without_a_known_line_reports_nothing() {
    for rt in ["codex", "hermes"] {
        let rig = Rig::new();
        let bin = runtime(&rig, &format!("{LINE}\n"));
        assert_eq!(wake(&rig, rt, &bin, Some("claude-sonnet-5-5")), 0, "{rt}");
        assert_eq!(
            rig.state_text("model-ran").as_deref(),
            Some(format!("{NOW} {rt} claude-sonnet-5-5 -\n").as_str())
        );
    }
}

#[test]
fn mr5_a_unit_with_a_wake_command_has_no_record_and_removes_an_old_one() {
    let rig = Rig::new();
    let mut st = Scripted::new(&["0||", "0|EVENT 1|", "0||"]);
    assert_eq!(rig.run(&mut st, &[]), 0);
    assert_eq!(rig.wakes(), 1);
    assert_eq!(rig.state_text("model-ran"), None);
    rig.write_state("model-ran", "1 claude a b\n");
    let mut st = Scripted::new(&["0||", "0|EVENT 1|", "0||"]);
    assert_eq!(rig.run(&mut st, &[]), 0);
    assert_eq!(rig.wakes(), 2);
    assert_eq!(rig.state_text("model-ran"), None);
}

#[test]
fn mr6_a_failed_wake_records_the_model_too() {
    let rig = Rig::new();
    use std::os::unix::fs::PermissionsExt;
    let p = rig.p("failing-runtime");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\necho '{}'\nexit 3\n",
            LINE.replace('\'', "'\\''")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rc = wake(
        &rig,
        "claude",
        p.to_str().unwrap(),
        Some("claude-sonnet-5-5"),
    );
    assert_ne!(rc, 0);
    assert_eq!(
        record(&rig).unwrap().ran.as_deref(),
        Some("claude-opus-4-6")
    );
}

/// Recorded runs with the ids and the paths replaced (see the unit tests of `model_ran`).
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

/// A runtime that runs the shell lines `body`.
fn script(rig: &Rig, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let p = rig.p(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

const RAN_LINE: &str = "the runtime ran the model";

#[test]
fn mr7_claude_names_the_model_of_every_wake_and_the_log_keeps_the_text() {
    let rig = Rig::new();
    std::fs::write(rig.p("result.json"), CLAUDE_JSON).unwrap();
    let bin = script(
        &rig,
        "fake-claude",
        &format!(
            "printf '%s\\n' \"$@\" > '{}'\necho 'a line on standard error' >&2\ncat '{}'\n",
            rig.p("args").display(),
            rig.p("result.json").display()
        ),
    );
    // a unit without --model: the record has the model, and no model was expected
    assert_eq!(wake(&rig, "claude", &bin, None), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} claude - claude-haiku-4-5\n").as_str())
    );
    let args = std::fs::read_to_string(rig.p("args")).unwrap();
    assert!(args.contains("\n--output-format\njson\n"), "{args}");
    // the log holds what a person reads: the text of the result, not the JSON
    let log = rig.log();
    assert!(log.contains("a line on standard error\nok\n"), "{log}");
    assert!(!log.contains("modelUsage"), "{log}");
    assert!(!log.contains("\"type\":\"result\""), "{log}");
    assert!(!log.contains(RAN_LINE), "{log}");
    assert!(!rig.state().join("runtime-output").exists());
    // the asked model ran, by its name or by an alias: no line, and the record has both names
    for asked in ["claude-haiku-4-5", "haiku"] {
        assert_eq!(wake(&rig, "claude", &bin, Some(asked)), 0);
        assert_eq!(
            rig.state_text("model-ran").as_deref(),
            Some(format!("{NOW} claude {asked} claude-haiku-4-5\n").as_str())
        );
        assert!(!rig.log().contains(RAN_LINE), "{asked}: {}", rig.log());
    }
    // another model than the asked one, also for an alias of another family: one line each
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-sonnet-5-5")), 0);
    assert_eq!(wake(&rig, "claude", &bin, Some("sonnet")), 0);
    let log = rig.log();
    for asked in ["claude-sonnet-5-5", "sonnet"] {
        let line = format!("{RAN_LINE} claude-haiku-4-5, not {asked} of --model");
        assert_eq!(log.matches(&line).count(), 1, "{asked}: {log}");
    }
}

#[test]
fn mr8_an_output_that_is_no_json_result_goes_to_the_log_as_it_is() {
    // a result that is cut, with a failed exit: the exit code and the output stay
    let rig = Rig::new();
    let bin = script(
        &rig,
        "fake-claude",
        "printf '%s\\n' 'Not logged in' '{\"type\":\"result\",\"resu'\nexit 3\n",
    );
    assert_ne!(wake(&rig, "claude", &bin, Some("claude-opus-4-6")), 0);
    let log = rig.log();
    assert!(
        log.contains("Not logged in\n{\"type\":\"result\",\"resu\n"),
        "{log}"
    );
    assert_eq!(record(&rig).unwrap().ran, None);
    // --runtime-flags with an output format of its own: the wake adds none, and the output
    // goes to the log as the operator asked for it
    let rig = Rig::new();
    std::fs::write(rig.p("result.json"), CLAUDE_JSON).unwrap();
    let bin = script(
        &rig,
        "fake-claude",
        &format!(
            "printf '%s\\n' \"$@\" > '{}'\ncat '{}'\n",
            rig.p("args").display(),
            rig.p("result.json").display()
        ),
    );
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let mut st = Scripted::new(&["0||", "0|EVENT 1|", "0||"]);
    let rc = rig.run(
        &mut st,
        &[
            "--runtime",
            "claude",
            "--runtime-bin",
            &bin,
            "--work-dir",
            wd.to_str().unwrap(),
            "--agent",
            "dev@host-a",
            "--initiative",
            "demo",
            "--no-events-hook",
            "--runtime-flags",
            "--output-format=stream-json --verbose",
        ],
    );
    assert_eq!(rc, 0);
    let args = std::fs::read_to_string(rig.p("args")).unwrap();
    assert!(!args.contains("\njson\n"), "{args}");
    assert!(rig.log().contains("\"modelUsage\""), "{}", rig.log());
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} claude - -\n").as_str())
    );
}

#[test]
fn mr9_codex_names_the_model_in_the_header_on_standard_error() {
    let rig = Rig::new();
    std::fs::write(rig.p("codex.err"), CODEX).unwrap();
    // the recorded run: the header and the hook lines on standard error, the answer on
    // standard output
    let bin = script(
        &rig,
        "fake-codex",
        &format!("cat '{}' >&2\necho ok\n", rig.p("codex.err").display()),
    );
    assert_eq!(wake(&rig, "codex", &bin, Some("gpt-x")), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} codex gpt-x gpt-6.1-sol\n").as_str())
    );
    let log = rig.log();
    assert!(
        log.contains("the runtime ran the model gpt-6.1-sol, not gpt-x of --model"),
        "{log}"
    );
    // the log has the output as before
    assert!(log.contains("Reading additional input from stdin...\nOpenAI Codex v0.172.0\n"));
    // a unit without --model: the default model of the runtime has a name now
    assert_eq!(wake(&rig, "codex", &bin, None), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} codex - gpt-6.1-sol\n").as_str())
    );
}

/// One wake command of a Copilot CLI unit with the runtime `bin`; its exit code.
fn copilot_wake(rig: &Rig, bin: &str) -> u8 {
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let s = rig
        .settings(
            &[
                "--runtime",
                "copilot",
                "--runtime-bin",
                bin,
                "--agent",
                "dev@host-a",
                "--initiative",
                "demo",
                "--work-dir",
                wd.to_str().unwrap(),
            ],
            &[("PATH", "/usr/bin:/bin")],
        )
        .unwrap();
    std::fs::create_dir_all(&s.paths.dir).unwrap();
    let log = Log::with_err(s.paths.log.clone(), &rig.clock, Box::new(rig.err.clone()));
    let mut st = Scripted::new(&[]);
    let flow = Flow {
        s: &s,
        steps: &mut st,
        clock: &rig.clock,
        pids: &SystemProcs,
        log: &log,
        host: "testhost",
        sig: Cell::new(None),
        signals: &|| None,
        heartbeat_steps: None,
    };
    let none = |_: &str| None;
    match flow.run_wake_command_with("", Reason::Events, None, &none) {
        crate::wake::runtime::Ended::Exit(c) => c,
        _ => panic!("the wake command did not end by itself"),
    }
}

/// A Copilot CLI that refuses each option that its help does not name, as the real one does.
/// `usage` is the text of the help line of the usage file option, or empty for an old CLI.
fn fake_copilot(rig: &Rig, name: &str, usage: &str) -> String {
    script(
        rig,
        name,
        &format!(
            r#"known='{usage}'
if [ "$1" = --help ]; then
  printf '%s\n' 'Usage: copilot [OPTIONS]' '  -p, --prompt <text>' "$known"
  exit 0
fi
printf '%s\n' "$@" > '{args}'
while [ $# -gt 0 ]; do
  case "$1" in
    --usage-output-file)
      if [ -z "$known" ]; then echo "error: unknown option '$1'" >&2; exit 1; fi
      cp '{file}' "$2"; shift ;;
  esac
  shift
done
echo Done.
"#,
            args = rig.p("args").display(),
            file = rig.p("usage.json").display()
        ),
    )
}

#[test]
fn mr10_copilot_names_the_model_in_its_usage_file() {
    let rig = Rig::new();
    std::fs::write(rig.p("usage.json"), COPILOT_USAGE).unwrap();
    let bin = fake_copilot(
        &rig,
        "fake-copilot",
        "      --usage-output-file <file>  Write final usage statistics as JSON",
    );
    assert_eq!(copilot_wake(&rig, &bin), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} copilot - mai-code-2-flash\n").as_str())
    );
    assert!(rig.log().contains("Done.\n"), "{}", rig.log());
    // the usage file is in a dir of this wake only: not in the state dir and not in the work
    // dir, where the model of a wake can write; the wake removes the dir after the read
    let args = std::fs::read_to_string(rig.p("args")).unwrap();
    let mut words = args.lines();
    assert_eq!(words.next(), Some("--usage-output-file"), "{args}");
    let file = std::path::PathBuf::from(words.next().unwrap());
    assert_eq!(file.file_name().unwrap(), "usage.json");
    let dir = file.parent().unwrap();
    assert!(!file.starts_with(rig.state()) && !file.starts_with(rig.p("wd")));
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("crewboard-usage-")
    );
    assert!(!dir.exists(), "the dir of the wake is removed");
    // a file of that name in the state dir is not read
    std::fs::write(rig.state().join("usage.json"), COPILOT_USAGE).unwrap();
    std::fs::write(rig.p("usage.json"), "{}").unwrap();
    assert_eq!(copilot_wake(&rig, &bin), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} copilot - -\n").as_str())
    );
}

#[test]
fn mr11_a_copilot_cli_that_does_not_know_the_usage_option_still_wakes() {
    let rig = Rig::new();
    std::fs::write(rig.p("usage.json"), COPILOT_USAGE).unwrap();
    // an old CLI: its help does not name the option, and it refuses an unknown option
    let old = fake_copilot(&rig, "old-copilot", "");
    assert_eq!(copilot_wake(&rig, &old), 0, "{}", rig.log());
    let args = std::fs::read_to_string(rig.p("args")).unwrap();
    assert!(!args.contains("--usage-output-file"), "{args}");
    assert!(args.ends_with("-p\n") || args.contains("\n-p\n"), "{args}");
    let log = rig.log();
    assert!(log.contains("Done.\n"), "{log}");
    assert!(
        log.contains("the help of the copilot CLI does not name --usage-output-file"),
        "{log}"
    );
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} copilot - -\n").as_str())
    );
    // a help that only has the option as a part of another word is no proof, and a CLI whose
    // help fails is treated as an old one
    let near = fake_copilot(&rig, "near-copilot", "  --usage-output-files <dir>");
    assert_eq!(copilot_wake(&rig, &near), 0);
    assert!(
        !std::fs::read_to_string(rig.p("args"))
            .unwrap()
            .contains("--usage-output-file\n")
    );
    let broken = script(
        &rig,
        "broken-copilot",
        "if [ \"$1\" = --help ]; then exit 2; fi\necho Done.\n",
    );
    assert_eq!(copilot_wake(&rig, &broken), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} copilot - -\n").as_str())
    );
}
