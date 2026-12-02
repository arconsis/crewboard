//! The events file of a wake.

use super::*;

#[test]
fn ev1_the_events_file_has_the_poll_and_the_mine_text_and_the_wake_gets_its_path() {
    let rig = Rig::new();
    let mut st = Scripted::new(&["0||", "0|EVENT 1: assign #12 to dev@host-a|"]).with_mine(&[(
        0,
        "demo/app#12                        Ready            P1  order 1\n",
    )]);
    let cmd = format!(
        "echo \"$CREWBOARD_EVENTS_FILE\" > '{}'; echo \"$CREWBOARD_RESULTS_DIR\" >> '{}'",
        rig.p("env").display(),
        rig.p("env").display()
    );
    let evf = ev(&rig);
    assert_eq!(
        rig.run(&mut st, &["--events-file", &evf, "--wake-cmd", &cmd]),
        0
    );
    let t = read(&rig.p("ev.txt"));
    assert!(t.starts_with("== Events (crewboard poll, 20"), "{t}");
    assert!(
        t.contains(
            "\nEVENT 1: assign #12 to dev@host-a\n== Your tickets (crewboard mine):\ndemo/app#12 "
        ),
        "{t}"
    );
    assert_eq!(
        st.calls,
        vec!["poll --quiet", "poll", "mine"],
        "the cursor moves with the second poll"
    );
    assert_eq!(
        read(&rig.p("env")),
        format!("{evf}\n{}/results\n", rig.state().display())
    );
    assert!(rig.has_no_temp_of("ev.txt"), "the temp file is renamed");
    // the other direction (EV3): without --events-file only `poll --quiet` runs
    let rig = Rig::new();
    let mut st = Scripted::new(&["0||"]);
    assert_eq!(rig.run(&mut st, &[]), 0);
    assert_eq!(st.calls, vec!["poll --quiet"]);
    assert!(st.acted_calls.is_empty());
}

#[test]
fn ev2_a_failed_wake_keeps_its_events_for_the_next_wake() {
    let rig = Rig::new();
    let evf = ev(&rig);
    let mut st = Scripted::new(&["0||", "0|EVENT 7: question on #4|", "0||", "1||"]);
    assert_eq!(
        rig.run(&mut st, &["--events-file", &evf, "--wake-cmd", "exit 9"]),
        70
    );
    let kept = read(&rig.p("ev.txt.unhandled"));
    assert!(kept.contains("EVENT 7: question on #4"), "{kept}");
    let cmd = copy_events(&rig, "seen");
    assert_eq!(
        rig.run(&mut st, &["--events-file", &evf, "--wake-cmd", &cmd]),
        0
    );
    let seen = read(&rig.p("seen"));
    assert!(seen.starts_with(crate::wake::events::EARLIER), "{seen}");
    assert!(
        seen.contains("EVENT 7: question on #4") && seen.contains("(no new events)"),
        "{seen}"
    );
    assert!(
        !rig.p("ev.txt.unhandled").exists(),
        "the next wake got them and took them"
    );
}

#[test]
fn a_signal_during_the_wake_keeps_the_events_and_exits_143() {
    let rig = Rig::new();
    let evf = ev(&rig);
    let started = rig.p("started");
    let cmd = format!("touch '{}'; sleep 30", started.display());
    let mut st = Scripted::new(&["0||", "0|EVENT 5: question on #2|", "0||"]);
    let s = rig
        .settings(&["--events-file", &evf, "--wake-cmd", &cmd], &[])
        .unwrap();
    let rc = rig.run_signals(&mut st, &s, &|| started.exists().then_some(15));
    assert_eq!(rc, 143);
    let kept = read(&rig.p("ev.txt.unhandled"));
    assert!(kept.contains("EVENT 5: question on #2"), "{kept}");
    assert!(!rig.lock().exists());
    assert!(
        st.acted_calls.iter().all(|c| !c.contains("--since")),
        "no check after a stopped wake: {:?}",
        st.acted_calls
    );
}

#[test]
fn an_unreadable_kept_file_stops_the_run_before_the_poll() {
    let rig = Rig::new();
    // a directory: reading it is an error that is not "not found"
    std::fs::create_dir_all(rig.p("ev.txt.unhandled")).unwrap();
    let evf = ev(&rig);
    let mut st = Scripted::new(&["0||", "0|EVENT 8|"]);
    assert_eq!(rig.run(&mut st, &["--events-file", &evf]), 4);
    assert_eq!(st.calls, vec!["poll --quiet"], "the cursor did not move");
    assert_eq!(rig.wakes(), 0);
    assert!(
        rig.log().contains("cannot read the kept events "),
        "{}",
        rig.log()
    );
    assert!(rig.p("ev.txt.unhandled").is_dir());
}

#[test]
fn kept_events_that_are_not_utf8_are_read_lossily_not_dropped() {
    let rig = Rig::new();
    std::fs::write(rig.p("ev.txt.unhandled"), b"== kept\nEVENT \xff7\n").unwrap();
    let evf = ev(&rig);
    let mut st = Scripted::new(&["0||", "1||"]);
    assert_eq!(rig.run(&mut st, &["--events-file", &evf]), 0);
    let t = read(&rig.p("ev.txt"));
    assert!(t.contains("EVENT \u{fffd}7"), "{t}");
}

#[test]
fn a1_a_dev_agent_wake_runs_the_runtime_in_the_work_dir_with_its_environment() {
    let rig = Rig::new();
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let out = rig.p("rt.out");
    let bin = rig.p("fake-claude");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\n{{ pwd -P; echo \"wake=$CREWBOARD_WAKE events=$CREWBOARD_EVENTS_FILE\"; for a in \"$@\"; do echo \"arg=$a\"; done; }} > '{}'\n",
            out.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (wds, bins) = (wd.to_str().unwrap(), bin.to_str().unwrap());
    let extra = [
        "--runtime",
        "claude",
        "--runtime-bin",
        bins,
        "--work-dir",
        wds,
        "--agent",
        "dev@host-a",
        "--initiative",
        "demo",
        "--no-events-hook",
    ];
    let mut st = Scripted::new(&["0||", "0|EVENT 1|", "0||"]);
    assert_eq!(rig.run(&mut st, &extra), 0);
    let t = read(&out);
    assert!(
        t.starts_with(&format!("{}\n", wd.canonicalize().unwrap().display())),
        "{t}"
    );
    let events = rig.state().join("events.txt");
    assert!(
        t.contains(&format!("wake=1 events={}", events.display())),
        "{t}"
    );
    assert!(
        t.contains("arg=-p\narg=--permission-mode\narg=dontAsk\n"),
        "{t}"
    );
    assert!(t.contains("arg=--\narg=Use the crewboard skill"), "{t}");
    // the prompt names the default events file, and the old watch instruction is gone
    assert!(
        t.contains(&format!(
            "Your events are in {}; handle them.",
            events.display()
        )),
        "{t}"
    );
    assert!(
        !t.contains("Run crewboard watch --timeout 1m, handle every event"),
        "{t}"
    );
    assert!(
        events.is_file(),
        "the default events file is in the state dir"
    );
    assert!(
        rig.log().contains("events pending; waking: cd "),
        "{}",
        rig.log()
    );
    // a runtime that cannot start is a failed wake with its reason in the log
    std::fs::remove_file(&bin).unwrap();
    let s = rig.settings(&extra, &[]);
    assert!(s.unwrap_err().text.contains("is gone (moved or removed)"));
}

#[test]
fn the_kept_events_stay_when_the_new_file_cannot_be_written() {
    let rig = Rig::new();
    // a directory where the events file should go: the rename fails
    std::fs::create_dir_all(rig.p("ev.txt")).unwrap();
    std::fs::write(rig.p("ev.txt.unhandled"), "== kept\nEVENT 7\n").unwrap();
    std::fs::create_dir_all(rig.state().join("results")).unwrap();
    std::fs::write(
        rig.state().join("results/7.result"),
        "rc=0 end=2026-10-21T10:00:00Z log=l\nticket=7\n",
    )
    .unwrap();
    let evf = ev(&rig);
    let mut st = Scripted::new(&["0||", "0|EVENT 8|"]);
    assert_eq!(rig.run(&mut st, &["--events-file", &evf]), 4);
    assert_eq!(rig.wakes(), 0, "no wake without its events");
    assert!(
        rig.log().contains("cannot write the events file "),
        "{}",
        rig.log()
    );
    assert_eq!(
        read(&rig.p("ev.txt.unhandled")),
        "== kept\nEVENT 7\n== Events (crewboard poll, 2023-11-14T22:13:20Z):\nEVENT 8\n",
        "nothing is lost: the kept events and the events of this poll, whose cursor moved"
    );
    assert!(
        !rig.state().join("results/7.result.seen").exists(),
        "the result is not marked"
    );
    assert!(rig.has_no_temp_of("ev.txt"));
    assert!(!rig.lock().exists());
    // twin: a file that can be written removes `.unhandled` and marks the result
    std::fs::remove_dir_all(rig.p("ev.txt")).unwrap();
    let mut st = Scripted::new(&["0||", "0|EVENT 8|"]);
    assert_eq!(rig.run(&mut st, &["--events-file", &evf]), 0);
    assert!(!rig.p("ev.txt.unhandled").exists());
    assert!(rig.state().join("results/7.result.seen").exists());
    let t = read(&rig.p("ev.txt"));
    assert!(
        t.contains("EVENT 7") && t.contains("detached job finished: ticket 7 rc=0 "),
        "{t}"
    );
}

#[test]
fn a_poll_that_fails_for_the_events_file_is_told_to_the_model_not_fatal() {
    let rig = Rig::new();
    let evf = ev(&rig);
    // poll --quiet says 0; the second poll fails with 2; mine fails with 2
    let mut st = Scripted::new(&["0||", "2||refused something"]).with_mine(&[(2, "")]);
    assert_eq!(
        rig.run(&mut st, &["--events-file", &evf, "--wake-cmd", "true"]),
        0
    );
    let t = read(&rig.p("ev.txt"));
    assert!(
        t.contains(
            "(crewboard poll failed with exit 2: run crewboard watch --timeout 1m yourself)"
        ),
        "{t}"
    );
    assert!(t.contains("(crewboard mine failed with exit 2)"), "{t}");
    assert!(
        rig.log()
            .contains("crewboard poll for the events file failed: exit 2: refused something")
    );
}

#[test]
fn exit_4_while_the_events_file_is_built_stops_the_wakes() {
    let rig = Rig::new();
    let evf = ev(&rig);
    let mut st = Scripted::new(&["0||", "4||key gone"]);
    assert_eq!(rig.run(&mut st, &["--events-file", &evf]), 4);
    assert!(
        rig.state_text("stopped")
            .unwrap()
            .contains(" poll: key gone")
    );
    assert!(!rig.p("ev.txt").exists() && rig.has_no_temp_of("ev.txt"));
    assert_eq!(rig.wakes(), 0);
}

#[test]
fn ev_a_run_that_ends_before_the_events_file_keeps_the_events_of_its_poll() {
    // the poll moved the cursor, then `mine` fails with exit 4: no events file is written
    let rig = Rig::new();
    let evf = ev(&rig);
    let mut st = Scripted::new(&["0||", "0|EVENT 7: question on #4|"]).with_mine(&[(4, "")]);
    assert_eq!(
        rig.run(&mut st, &["--events-file", &evf, "--wake-cmd", "exit 0"]),
        4
    );
    assert!(!rig.p("ev.txt").exists(), "no events file was written");
    let kept = read(&rig.p("ev.txt.unhandled"));
    assert!(
        kept.starts_with("== Events (crewboard poll, ")
            && kept.ends_with("\nEVENT 7: question on #4\n"),
        "{kept}"
    );
    // the next wake gets them at the top of its file, and the kept copy goes
    let cmd = copy_events(&rig, "seen");
    std::fs::remove_file(rig.state().join("stopped")).unwrap();
    st.plan.push_back((0, String::new(), String::new()));
    st.plan.push_back((1, String::new(), String::new()));
    st.mine.push_back((0, "demo/app#4 In Progress P1\n".into()));
    assert_eq!(
        rig.run(&mut st, &["--events-file", &evf, "--wake-cmd", &cmd]),
        0
    );
    let seen = read(&rig.p("seen"));
    assert!(seen.starts_with(crate::wake::events::EARLIER), "{seen}");
    assert_eq!(seen.matches("EVENT 7: question on #4").count(), 1, "{seen}");
    assert!(!rig.p("ev.txt.unhandled").exists());
}

#[test]
fn ev_a_poll_without_events_or_with_an_error_leaves_the_kept_events_as_they_were() {
    for poll in ["1||", "2||refused", "3||network"] {
        let rig = Rig::new();
        let evf = ev(&rig);
        std::fs::write(rig.p("ev.txt.unhandled"), "== kept\nEVENT 7\n").unwrap();
        let mut st = Scripted::new(&["0||", poll]).with_mine(&[(4, "")]);
        assert_eq!(
            rig.run(
                &mut st,
                &[
                    "--events-file",
                    &evf,
                    "--wake-cmd",
                    "exit 0",
                    "--retry-delays",
                    ""
                ]
            ),
            4,
            "{poll}"
        );
        assert_eq!(
            read(&rig.p("ev.txt.unhandled")),
            "== kept\nEVENT 7\n",
            "{poll}"
        );
    }
}

/// Steps whose poll for the events file hands its events over and then fails, as a poll does
/// whose cursor write reached the board while the answer was lost. The next try finds nothing,
/// or `newer`: an event that came after the first try.
struct LostAnswer {
    inner: Scripted,
    tries: u32,
    newer: Option<&'static str>,
}

impl Steps for LostAnswer {
    fn poll(&mut self, q: bool, o: &mut Vec<u8>) -> StepRc {
        self.inner.poll(q, o)
    }
    fn poll_events(&mut self, sink: &mut dyn std::io::Write) -> StepRc {
        self.tries += 1;
        if self.tries == 1 {
            sink.write_all(b"EVENT 9: answer on #4\n").unwrap();
            sink.flush().unwrap();
            return StepRc::from_stderr(3, "timeout");
        }
        if let Some(n) = self.newer {
            sink.write_all(n.as_bytes()).unwrap();
            sink.flush().unwrap();
        }
        StepRc {
            code: u8::from(self.newer.is_none()),
            msg: String::new(),
        }
    }
    fn mine_quiet(&mut self) -> StepRc {
        self.inner.mine_quiet()
    }
    fn mine_text(&mut self, o: &mut Vec<u8>) -> StepRc {
        self.inner.mine_text(o)
    }
    fn say(&mut self, t: &str, b: &str, a: bool) -> StepRc {
        self.inner.say(t, b, a)
    }
    fn tick(&mut self, w: Option<&Path>, o: &mut Vec<u8>) -> StepRc {
        self.inner.tick(w, o)
    }
    fn acted_list(&mut self, e: &Path, o: &mut Vec<u8>) -> StepRc {
        self.inner.acted_list(e, o)
    }
    fn acted_check(&mut self, e: &Path, s: &str, r: &Path, o: &mut Vec<u8>) -> StepRc {
        self.inner.acted_check(e, s, r, o)
    }
    fn heartbeat(&mut self) -> StepRc {
        self.inner.heartbeat()
    }
    fn pr_head(&mut self, r: &str, n: u64) -> Result<Option<PrHead>, StepRc> {
        self.inner.pr_head(r, n)
    }
    fn open_prs(&mut self, r: &str) -> Result<Vec<OpenPrRef>, StepRc> {
        self.inner.open_prs(r)
    }
}

#[test]
fn ev_events_that_were_kept_are_delivered_when_the_poll_fails_after_them() {
    // ("1", None): the retry finds no events (the cursor moved). ("", None): no retry, the poll
    // ends with 3. ("1", Some): the retry gives only an event that came after the first try.
    for (delays, newer) in [
        ("1", None),
        ("", None),
        ("1", Some("EVENT 10: info on #4\n")),
    ] {
        let rig = Rig::new();
        let evf = ev(&rig);
        let mut st = LostAnswer {
            inner: Scripted::new(&["0||"]).with_mine(&[(0, "demo/app#4 In Progress P1\n")]),
            tries: 0,
            newer,
        };
        let cmd = copy_events(&rig, "seen");
        let args = [
            "--events-file",
            &evf,
            "--wake-cmd",
            &cmd,
            "--retry-delays",
            delays,
        ];
        assert_eq!(rig.run_with(&mut st, &args), 0, "{delays:?} {newer:?}");
        let seen = read(&rig.p("seen"));
        assert_eq!(seen.matches("EVENT 9: answer on #4").count(), 1, "{seen}");
        assert_eq!(
            seen.matches("EVENT 10: info on #4").count(),
            usize::from(newer.is_some()),
            "{seen}"
        );
        assert!(!seen.contains("(no new events)"), "{seen}");
        assert!(!rig.p("ev.txt.unhandled").exists());
    }
}
