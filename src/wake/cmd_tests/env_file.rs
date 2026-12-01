//! The env file and the environment of the wake child.

use super::*;

/// The child command of a wake with an env file that tries to replace what the wake sets.
#[test]
fn the_env_file_cannot_replace_what_the_wake_sets() {
    let rig = Rig::new();
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let shim = rig.p("agent/bin");
    std::fs::create_dir_all(&shim).unwrap();
    std::fs::create_dir_all(rig.p("agent/gh-empty-config")).unwrap();
    let gh = shim.join("gh");
    std::fs::write(&gh, "#!/bin/sh\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let file = rig.p("agent.env");
    std::fs::write(
        &file,
        "GH_TOKEN=tok-in-file\nGH_CONFIG_DIR=/evil\nCREWBOARD_LOCK_RUN_DIRS=/etc\nCREWBOARD_WAKE=0\nCREWBOARD_EVENTS_FILE=/evil\nCREWBOARD_WAKE_REASON=evil\nCREWBOARD_RESULTS_DIR=/evil\nCREWBOARD_WAKE_WRITES=/evil\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let loaded = crate::agent_env::load(&rig.p("cfg"), Some(&file)).unwrap();
    let lockdir = rig.p("locks/heavy.lock.d");
    let s = rig
        .settings(
            &[
                "--runtime",
                "claude",
                "--no-events-hook",
                "--agent",
                "dev@host-a",
                "--initiative",
                "demo",
                "--work-dir",
                wd.to_str().unwrap(),
                "--shim-dir",
                shim.to_str().unwrap(),
                "--host-lock",
                lockdir.to_str().unwrap(),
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
    let c = flow.wake_child("", Reason::Events, Some(&loaded));
    let envs: std::collections::HashMap<String, Option<String>> = c
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let get = |k: &str| envs.get(k).cloned().flatten();
    assert_eq!(get("CREWBOARD_WAKE").as_deref(), Some("1"));
    assert_eq!(
        get("CREWBOARD_LOCK_RUN_DIRS").as_deref(),
        Some(lockdir.to_str().unwrap())
    );
    assert_eq!(
        get("GH_CONFIG_DIR").as_deref(),
        Some(rig.p("agent/gh-empty-config").to_str().unwrap())
    );
    assert_eq!(get("CREWBOARD_WAKE_REASON").as_deref(), Some("events"));
    // the count file of the write cap is the one of the state dir
    assert_eq!(
        get("CREWBOARD_WAKE_WRITES"),
        Some(
            s.paths
                .dir
                .join("wake-writes")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(
        get("CREWBOARD_RESULTS_DIR"),
        Some(s.paths.results.to_string_lossy().into_owned())
    );
    assert_eq!(
        get("CREWBOARD_EVENTS_FILE"),
        Some(
            rig.state()
                .join("events.txt")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert!(
        get("PATH")
            .unwrap()
            .starts_with(&format!("{}:", shim.display())),
        "{:?}",
        get("PATH")
    );
    assert_eq!(c.get_current_dir(), Some(wd.as_path()));
    // a token variable of the caller is removed from the child when an env file is in force
    let plain = rig.p("plain.env");
    std::fs::write(&plain, "GH_TOKEN=tok-plain\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let loaded2 = crate::agent_env::load(&rig.p("cfg"), Some(&plain)).unwrap();
    let c3 = flow.wake_child("", Reason::Events, Some(&loaded2));
    assert!(
        c3.get_envs()
            .any(|(k, v)| k == "GITHUB_TOKEN" && v.is_none()),
        "GITHUB_TOKEN of the caller is removed from the child"
    );
    // twin: a plain `sh -c` wake has none of the agent variables
    let s2 = rig.settings(&[], &[]).unwrap();
    let mut st2 = Scripted::new(&[]);
    let flow2 = Flow {
        s: &s2,
        steps: &mut st2,
        clock: &rig.clock,
        pids: &SystemProcs,
        log: &log,
        host: "testhost",
        sig: Cell::new(None),
        signals: &|| None,
        heartbeat_steps: None,
    };
    let c2 = flow2.wake_child("true", Reason::Work, None);
    assert!(
        c2.get_envs()
            .all(|(k, _)| k != "CREWBOARD_WAKE" && k != "GH_CONFIG_DIR")
    );
    assert_eq!(c2.get_program(), "sh");
}

/// The model of a `--tick` unit (the headless coordinator) gets no count file of the write cap,
/// also not from the env file: it keeps its own daily caps.
#[test]
fn the_model_of_a_tick_unit_gets_no_write_count_file() {
    let rig = Rig::new();
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let file = rig.p("agent.env");
    std::fs::write(&file, "GH_TOKEN=tok\nCREWBOARD_WAKE_WRITES=/evil\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let loaded = crate::agent_env::load(&rig.p("cfg"), Some(&file)).unwrap();
    let s = rig
        .settings(
            &[
                "--tick",
                "--initiative",
                "demo",
                "--runtime",
                "claude",
                "--no-events-hook",
                "--runtime-bin",
                "/bin/sh",
                "--work-dir",
                wd.to_str().unwrap(),
            ],
            &[],
        )
        .unwrap();
    assert!(s.tick, "a unit of the tick");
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
    let c = flow.wake_child("", Reason::Judgment, Some(&loaded));
    let writes: Vec<_> = c
        .get_envs()
        .filter(|(k, _)| *k == "CREWBOARD_WAKE_WRITES")
        .collect();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].1, None, "removed, not the value of the env file");
    // a tick unit leaves the count file alone
    std::fs::create_dir_all(&s.paths.dir).unwrap();
    std::fs::write(&s.paths.wake_writes, "1 POST a\n").unwrap();
    assert_eq!(flow.reset_write_count(), None);
    assert_eq!(read(&s.paths.wake_writes), "1 POST a\n");
}

/// A model wake of a dev agent starts its write count at 0: the wake empties the count file
/// before it starts the command, and the command gets the path.
#[test]
fn the_wake_empties_the_write_count_before_the_command_starts() {
    let rig = Rig::new();
    rig.write_state("wake-writes", "1 POST a\n2 POST b\nescape 3 ask\n");
    let mut st = Scripted::new(&["0||"]);
    let cmd = format!(
        "cp \"$CREWBOARD_WAKE_WRITES\" '{}'; echo \"$CREWBOARD_WAKE_WRITES\" > '{}'",
        rig.p("seen").display(),
        rig.p("path").display()
    );
    assert_eq!(rig.run(&mut st, &["--wake-cmd", &cmd]), 0);
    assert_eq!(read(&rig.p("seen")), "", "the command saw an empty count");
    assert_eq!(
        read(&rig.p("path")),
        format!("{}\n", rig.state().join("wake-writes").display())
    );
}

/// A count file that cannot be emptied: the log says that the writes of the wake are refused,
/// and the command gets `!<reason>` instead of the path.
#[test]
fn a_count_file_that_cannot_be_emptied_refuses_the_writes_of_the_wake() {
    let rig = Rig::new();
    // a directory in the place of the count file cannot be emptied
    std::fs::create_dir_all(rig.state().join("wake-writes")).unwrap();
    let mut st = Scripted::new(&["0||"]);
    let cmd = format!(
        "echo \"$CREWBOARD_WAKE_WRITES\" > '{}'",
        rig.p("path").display()
    );
    assert_eq!(rig.run(&mut st, &["--wake-cmd", &cmd]), 0);
    let seen = read(&rig.p("path"));
    assert!(seen.starts_with("!cannot empty "), "{seen}");
    let log = rig.log();
    assert!(
        log.contains("the write count of this wake is not reset")
            && log.contains("every board write of a crewboard command in this wake is refused"),
        "{log}"
    );
}

#[test]
fn relative_paths_of_the_state_are_made_absolute_for_the_child() {
    let rig = Rig::new();
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let s = rig
        .settings(
            &[
                "--runtime",
                "hermes",
                "--agent",
                "dev@host-a",
                "--initiative",
                "demo",
                "--work-dir",
                wd.to_str().unwrap(),
                "--state-dir",
                "rel/state",
                "--log",
                "rel/wake.log",
                "--events-file",
                "rel/ev.txt",
            ],
            &[],
        )
        .unwrap();
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(s.paths.dir, cwd.join("rel/state"));
    assert_eq!(s.paths.log, cwd.join("rel/wake.log"));
    assert_eq!(s.events_file, Some(cwd.join("rel/ev.txt")));
    let prompt = s.direct.unwrap().argv.pop().unwrap();
    assert!(
        prompt.contains(&format!(
            "Your events are in {}",
            cwd.join("rel/ev.txt").display()
        )),
        "{prompt}"
    );
}

#[test]
fn an_env_file_that_cannot_be_loaded_is_exit_4_each_run_and_leaves_no_stop_file() {
    let rig = Rig::new();
    let mut s = rig.settings(&[], &[]).unwrap();
    s.env_load_failed = true;
    let msg = "4||env file /x/a.env has mode 644; group and others must have no access. Run: chmod 600 /x/a.env";
    let mut st = Scripted::new(&[msg]);
    assert_eq!(rig.run_settings(&mut st, &s), 4);
    assert_eq!(rig.state_text("stopped"), None, "chmod could not lift it");
    let log = rig.log();
    assert!(
        log.contains("has mode 644") && log.contains("fix it"),
        "{log}"
    );
    assert_eq!(st.count("say"), 0, "nobody can be told with this file");
    // the next run, after the fix: it polls again at once
    let mut st = Scripted::new(&["1||"]);
    assert_eq!(rig.run_settings(&mut st, &s), 0);
    assert_eq!(st.count("poll --quiet"), 1);
    // twin: a failure of another kind stops the wakes, as before
    let rig = Rig::new();
    let mut st = Scripted::new(&["4||bad credentials"]).with_mine(&[(1, String::new().as_str())]);
    assert_eq!(rig.run(&mut st, &[]), 4);
    assert!(rig.state_text("stopped").is_some());
}

/// A Copilot CLI wake whose env file sets the board token and no model login does not start:
/// the log says why, and the wake ends with 127, as for a runtime that cannot start. A
/// `--wake-cmd` that starts `copilot` gets the same check.
#[test]
fn a_copilot_wake_with_the_board_token_and_no_model_login_cannot_start() {
    let rig = Rig::new();
    let wd = rig.p("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let write_env = |name: &str, text: &str| {
        let f = rig.p(name);
        std::fs::write(&f, text).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        crate::agent_env::load(&rig.p("cfg"), Some(&f)).unwrap()
    };
    let board = write_env("board.env", "GH_TOKEN=tok-board-1\n");
    let both = write_env(
        "both.env",
        "GH_TOKEN=tok-board-1\nCOPILOT_GITHUB_TOKEN=tok-seat-1\n",
    );
    let s = rig
        .settings(
            &[
                "--runtime",
                "copilot",
                "--runtime-bin",
                "/bin/sh",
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
    let ended = flow.run_wake_command_with("", Reason::Events, Some(&board), &none);
    assert!(matches!(ended, crate::wake::runtime::Ended::Exit(127)));
    let text = std::fs::read_to_string(&s.paths.log).unwrap();
    assert!(
        text.contains("cannot start the wake command: the copilot runtime takes GH_TOKEN"),
        "{text}"
    );
    assert!(!text.contains("tok-board-1"), "no token value in the log");
    // a caller that exported COPILOT_GITHUB_TOKEN gives the model login: the check passes
    let seat = |k: &str| (k == "COPILOT_GITHUB_TOKEN").then(|| "tok-seat-2".into());
    let c = flow.wake_child("", Reason::Events, Some(&board));
    assert_eq!(
        crate::wake::adapters::copilot_login_conflict(&c, &seat),
        None
    );
    let c = flow.wake_child("", Reason::Events, Some(&both));
    assert_eq!(
        crate::wake::adapters::copilot_login_conflict(&c, &none),
        None
    );
    assert!(flow.starts_copilot(""));
    // `--wake-cmd`: the first word names copilot (a name or a path), or not
    let s2 = rig.settings(&[], &[]).unwrap();
    let mut st2 = Scripted::new(&[]);
    let flow2 = Flow {
        s: &s2,
        steps: &mut st2,
        clock: &rig.clock,
        pids: &SystemProcs,
        log: &log,
        host: "testhost",
        sig: Cell::new(None),
        signals: &|| None,
        heartbeat_steps: None,
    };
    assert!(flow2.starts_copilot("copilot -p 'Use the skill.'"));
    assert!(flow2.starts_copilot("/opt/bin/copilot -p hi"));
    assert!(!flow2.starts_copilot("claude -p hi"));
    assert!(!flow2.starts_copilot("copilot-x -p hi"));
    let ended = flow2.run_wake_command_with("copilot -p hi", Reason::Events, Some(&board), &none);
    assert!(matches!(ended, crate::wake::runtime::Ended::Exit(127)));
}
