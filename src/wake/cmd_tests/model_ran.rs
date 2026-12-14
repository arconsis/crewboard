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

/// ASSUMED shapes, not recorded runs (see the unit tests of `model_ran`).
const CLAUDE_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/wake/model-ran/claude-print-json-result.json"
));
const CODEX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/wake/model-ran/codex-exec-header.txt"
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
        Some(format!("{NOW} claude - claude-opus-4-6\n").as_str())
    );
    let args = std::fs::read_to_string(rig.p("args")).unwrap();
    assert!(args.contains("\n--output-format\njson\n"), "{args}");
    // the log holds what a person reads: the text of the result, not the JSON
    let log = rig.log();
    assert!(log.contains("a line on standard error\n"), "{log}");
    assert!(
        log.contains("\nTicket #423 is done and moved to Review.\n\n**Summary:** Added"),
        "{log}"
    );
    assert!(log.contains("No more tickets to work on.\n"), "{log}");
    assert!(!log.contains("modelUsage"), "{log}");
    assert!(!log.contains("\"type\":\"result\""), "{log}");
    assert!(!log.contains("the runtime ran the model"), "{log}");
    assert!(!rig.state().join("runtime-output").exists());
    // the asked model ran: no line. Another model than the asked one: one line
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-opus-4-6")), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} claude claude-opus-4-6 claude-opus-4-6\n").as_str())
    );
    assert!(!rig.log().contains("the runtime ran the model"));
    assert_eq!(wake(&rig, "claude", &bin, Some("claude-sonnet-5-5")), 0);
    assert_eq!(
        rig.log()
            .matches("the runtime ran the model claude-opus-4-6, not claude-sonnet-5-5 of --model")
            .count(),
        1,
        "{}",
        rig.log()
    );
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
fn mr9_codex_names_the_model_in_the_header_of_its_output() {
    let rig = Rig::new();
    std::fs::write(rig.p("codex.out"), CODEX).unwrap();
    let bin = script(
        &rig,
        "fake-codex",
        &format!("cat '{}' >&2\n", rig.p("codex.out").display()),
    );
    assert_eq!(wake(&rig, "codex", &bin, Some("gpt-x")), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} codex gpt-x gpt-5.1-codex\n").as_str())
    );
    let log = rig.log();
    assert!(
        log.contains("the runtime ran the model gpt-5.1-codex, not gpt-x of --model"),
        "{log}"
    );
    // a unit without --model: the default model of the runtime has a name now
    assert_eq!(wake(&rig, "codex", &bin, None), 0);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} codex - gpt-5.1-codex\n").as_str())
    );
}

#[test]
fn mr10_copilot_names_the_model_in_its_usage_file() {
    let rig = Rig::new();
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    std::fs::write(rig.p("usage.json"), COPILOT_USAGE).unwrap();
    // writes the usage file where `--usage-output-file` says, as the Copilot CLI does
    let writes = script(
        &rig,
        "fake-copilot",
        &format!(
            "while [ $# -gt 1 ]; do\n  if [ \"$1\" = --usage-output-file ]; then cp '{}' \"$2\"; fi\n  shift\ndone\necho Done.\n",
            rig.p("usage.json").display()
        ),
    );
    let silent = script(&rig, "old-copilot", "echo Done.\n");
    let usage = rig.state().join("runtime-usage.json");
    let none = |_: &str| None;
    let run = |bin: &str| {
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
        let ended = flow.run_wake_command_with("", Reason::Events, None, &none);
        assert!(matches!(ended, crate::wake::runtime::Ended::Exit(0)));
    };
    run(&writes);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} copilot - claude-sonnet-4.5\n").as_str())
    );
    assert!(rig.log().contains("Done.\n"), "{}", rig.log());
    assert!(!usage.exists(), "the usage file is read once");
    // a run that writes no usage file: an old file is not the usage of this wake
    std::fs::write(&usage, COPILOT_USAGE).unwrap();
    run(&silent);
    assert_eq!(
        rig.state_text("model-ran").as_deref(),
        Some(format!("{NOW} copilot - -\n").as_str())
    );
    assert!(!usage.exists());
}
