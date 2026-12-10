//! The confirmed command list (spec/agents#confirmed-command-list): `start` runs the commands of
//! `.crewboard.toml` (`required_tools`, `smoke_cmd`, the probes of `detect_tools`) only when the
//! list is the one that the operator of the host confirmed. Each command of these tests leaves a
//! file, so "nothing ran" is a fact of the file system. Against the fake GitHub.

#![cfg(unix)]

use crate::agent_add::{Setup, write_exe};
use crate::support::board::{Agent, FakeBoard, INITIATIVE, Out, REPO};
use crate::support::cli::{crew, run_ok, writes};
use crewboard::config::{BoardConfig, ConfigDir};
use crewboard::rules::Role;
use std::path::{Path, PathBuf};

const FILE: &str = ".crewboard.toml";

/// A dir for the files that the commands leave, a dir with two probe programs, and the board
/// file text for a version of the list.
struct Marks {
    tmp: tempfile::TempDir,
}

impl Marks {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let m = Marks { tmp };
        for v in ["1", "2"] {
            write_exe(
                &m.bin().join(format!("zzprobe{v}")),
                &format!(
                    "#!/bin/sh\ntouch '{}'\necho 1.0.0\n",
                    m.at(&format!("probe{v}")).display()
                ),
            );
        }
        m
    }
    fn bin(&self) -> PathBuf {
        self.tmp.path().join("bin")
    }
    fn at(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }
    /// The files that exist, sorted (without the dir of the probes).
    fn left(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n != "bin")
            .collect();
        v.sort();
        v
    }
    fn clear(&self) {
        for n in self.left() {
            std::fs::remove_file(self.at(&n)).unwrap();
        }
    }
    /// The board file with a tool, a smoke command and a probe that each leave `<name><v>`.
    fn board(&self, v: &str) -> String {
        format!(
            "{}required_tools = ['touch {}']\nsmoke_cmd = 'touch {}'\ndetect_tools = ['zzprobe{v}']\n",
            FakeBoard::board_toml(),
            self.at(&format!("tool{v}")).display(),
            self.at(&format!("smoke{v}")).display(),
        )
    }
    fn path_env(&self) -> String {
        format!("{}:/usr/bin:/bin", self.bin().display())
    }
}

fn start(fake: &FakeBoard, a: &Agent, m: &Marks) -> Out {
    fake.run_env(&a.dir, &a.dir, &["start"], &[("PATH", &m.path_env())])
}

/// Make the local copy of the board config the one of `text`, as a `join` of that file saved it.
fn seed_copy(a: &Agent, text: &str) {
    let cd = ConfigDir(a.dir.clone());
    let mut cfg = cd.load_agent(INITIATIVE).unwrap();
    let b = BoardConfig::parse(text).unwrap();
    cfg.board.required_tools = b.required_tools;
    cfg.board.smoke_cmd = b.smoke_cmd;
    cfg.board.detect_tools = b.detect_tools;
    cd.save_agent(&cfg).unwrap();
}

fn record(a: &Agent) -> PathBuf {
    ConfigDir(a.dir.clone()).toolchain_record_path(INITIATIVE)
}

fn copy_text(a: &Agent) -> String {
    std::fs::read_to_string(ConfigDir(a.dir.clone()).agent_config_path(INITIATIVE)).unwrap()
}

fn refused(o: &Out) {
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("rule=toolchain-changed"), "{}", o.all());
}

/// The `--list` value of the confirm command that a refusal printed.
fn list_id(o: &Out) -> String {
    o.stderr
        .split("--list ")
        .nth(1)
        .unwrap_or_else(|| panic!("no confirm command in: {}", o.all()))
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

/// The operator confirms the list of the refusal `o`.
fn confirm(fake: &FakeBoard, a: &Agent, o: &Out) -> Out {
    run_ok(
        fake,
        a,
        &["agent", "trust-toolchain", "--list", &list_id(o)],
    )
}

fn agent(fake: &FakeBoard) -> Agent {
    fake.agent("claude@fake-a", Role::Dev)
}

#[test]
fn the_confirmed_list_runs_and_a_changed_list_runs_nothing_until_the_operator_confirms_it() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    let m = Marks::new();
    seed_copy(&a, &m.board("1"));
    fake.set_file(REPO, FILE, &m.board("1"));

    // first use: no record yet, and the file has the list of the copy. The list is recorded and
    // printed, with one line on standard error, and the commands run.
    assert!(!record(&a).exists());
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("toolchain: first use in this agent dir")
            && o.stdout.contains(&format!(
                "    smoke_cmd: touch {}\n",
                m.at("smoke1").display()
            ))
            && o.stdout.contains(&format!(
                "    required_tools: touch {}\n",
                m.at("tool1").display()
            ))
            && o.stdout.contains("    detect_tools: zzprobe1\n"),
        "{}",
        o.stdout
    );
    assert!(
        o.stderr
            .contains("crewboard: toolchain: first use in this agent dir: 3 command(s)"),
        "{}",
        o.stderr
    );
    assert_eq!(m.left(), ["probe1", "smoke1", "tool1"]);
    assert!(record(&a).is_file());

    // the same list: it runs as before, and nothing is said about it
    m.clear();
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!o.all().contains("first use"), "{}", o.all());
    assert_eq!(m.left(), ["probe1", "smoke1", "tool1"]);

    // the file on the default branch gets another list: refused, and NOTHING runs, neither the
    // new commands nor the old ones. The copy of the board config stays.
    m.clear();
    fake.set_file(REPO, FILE, &m.board("2"));
    let copy = copy_text(&a);
    let before = writes(&fake);
    for _ in 0..2 {
        let o = start(&fake, &a, &m);
        refused(&o);
        for line in [
            "None of these commands ran".to_string(),
            format!("  - smoke_cmd: touch {}\n", m.at("smoke1").display()),
            format!("  + smoke_cmd: touch {}\n", m.at("smoke2").display()),
            format!("  + required_tools: touch {}\n", m.at("tool2").display()),
            "  - detect_tools: zzprobe1\n".to_string(),
            "  + detect_tools: zzprobe2\n".to_string(),
            format!(
                "crewboard agent trust-toolchain --agent-dir {} --initiative {INITIATIVE}",
                a.dir.display()
            ),
        ] {
            assert!(o.stderr.contains(&line), "{line:?} missing: {}", o.stderr);
        }
        assert!(m.left().is_empty(), "{:?}", m.left());
        assert_eq!(copy_text(&a), copy);
        // the refusal comes right after the read of the file: no request follows it
        let reqs = fake.requests();
        assert!(
            reqs.last().unwrap().path.ends_with(FILE),
            "{:?}",
            reqs.last()
        );
    }
    assert_eq!(writes(&fake), before, "a refused start writes nothing");

    // `doctor --setup` names the list that waits, and runs no tool
    let o = fake.run_env(
        &a.dir,
        &a.dir,
        &["doctor", "--setup"],
        &[("PATH", &m.path_env())],
    );
    assert!(
        o.all().contains("toolchain list") && o.all().contains("agent trust-toolchain"),
        "{}",
        o.all()
    );
    assert!(m.left().is_empty(), "{:?}", m.left());

    // a scheduled wake cannot confirm
    let o = fake.run_env(
        &a.dir,
        &a.dir,
        &["agent", "trust-toolchain"],
        &[("CREWBOARD_WAKE", "1")],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=toolchain-trust-in-wake"),
        "{}",
        o.all()
    );
    let last = start(&fake, &a, &m);
    refused(&last);
    assert!(m.left().is_empty(), "{:?}", m.left());
    // a confirm that names no list confirms nothing
    let o = fake.run(&a.dir, &["agent", "trust-toolchain"]);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=toolchain-other-list"),
        "{}",
        o.all()
    );
    refused(&start(&fake, &a, &m));

    // the operator confirms: the command prints the list, and makes no request
    let requests = fake.requests().len();
    let o = fake.run(
        &a.dir,
        &[
            "agent",
            "trust-toolchain",
            "--agent-dir",
            a.dir.to_str().unwrap(),
            "--initiative",
            INITIATIVE,
            "--list",
            &list_id(&last),
        ],
    );
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains(&format!(
            "  + smoke_cmd: touch {}\n",
            m.at("smoke2").display()
        )),
        "{}",
        o.stdout
    );
    assert_eq!(fake.requests().len(), requests);
    assert!(m.left().is_empty(), "the confirm command runs nothing");

    // the next start runs the new list, and only it
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains("board config updated from"),
        "{}",
        o.stdout
    );
    assert_eq!(m.left(), ["probe2", "smoke2", "tool2"]);
    // nothing waits now
    let o = run_ok(&fake, &a, &["agent", "trust-toolchain"]);
    assert!(o.stdout.contains("nothing to confirm"), "{}", o.stdout);
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}

#[test]
fn a_lost_record_does_not_lock_the_agent_out_and_does_not_let_a_changed_list_run() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    let m = Marks::new();
    seed_copy(&a, &m.board("1"));
    fake.set_file(REPO, FILE, &m.board("1"));
    assert_eq!(start(&fake, &a, &m).code, 0);

    // the record is lost and the list is the one of the copy: a first use again
    std::fs::remove_file(record(&a)).unwrap();
    m.clear();
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("toolchain: first use"), "{}", o.stdout);
    assert_eq!(m.left(), ["probe1", "smoke1", "tool1"]);

    // the record is lost (or damaged) and the file has another list: the copy is the witness
    for damage in [None, Some("{ not json")] {
        match damage {
            None => std::fs::remove_file(record(&a)).unwrap(),
            Some(t) => std::fs::write(record(&a), t).unwrap(),
        }
        m.clear();
        fake.set_file(REPO, FILE, &m.board("2"));
        let o = start(&fake, &a, &m);
        refused(&o);
        assert!(
            o.stderr.contains(&format!(
                "  - smoke_cmd: touch {}\n",
                m.at("smoke1").display()
            )),
            "{}",
            o.stderr
        );
        assert!(m.left().is_empty(), "{:?}", m.left());
    }

    // a list that only loses a command is a change too
    std::fs::remove_file(record(&a)).unwrap();
    let less = m.board("1").replace("smoke_cmd", "# smoke_cmd");
    fake.set_file(REPO, FILE, &less);
    let o = start(&fake, &a, &m);
    refused(&o);
    assert!(o.stderr.contains("  - smoke_cmd: touch "), "{}", o.stderr);
    assert!(m.left().is_empty(), "{:?}", m.left());

    // the list of the copy again: the start passes and the list that waited is gone
    fake.set_file(REPO, FILE, &m.board("1"));
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(m.left(), ["probe1", "smoke1", "tool1"]);
    let rec = ConfigDir(a.dir.clone()).load_toolchain_record(INITIATIVE);
    assert!(rec.pending.is_none() && rec.confirmed.is_some(), "{rec:?}");
}

#[test]
fn an_agent_from_before_the_check_starts_and_a_first_command_after_it_is_a_change() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    let m = Marks::new();
    fake.set_file(REPO, FILE, FakeBoard::board_toml());
    // no record and no command: the start passes and says nothing about the toolchain
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!o.all().contains("toolchain"), "{}", o.all());
    let rec = ConfigDir(a.dir.clone()).load_toolchain_record(INITIATIVE);
    assert_eq!(rec.confirmed, Some(vec![]));

    // an empty list that gets a command is a change
    fake.set_file(
        REPO,
        FILE,
        &format!(
            "{}smoke_cmd = 'touch {}'\n",
            FakeBoard::board_toml(),
            m.at("smoke1").display()
        ),
    );
    let o = start(&fake, &a, &m);
    refused(&o);
    assert!(
        o.stderr.contains("confirmed list:\n    (no commands)\n"),
        "{}",
        o.stderr
    );
    assert!(m.left().is_empty(), "{:?}", m.left());
    confirm(&fake, &a, &o);
    assert_eq!(start(&fake, &a, &m).code, 0);
    assert_eq!(m.left(), ["smoke1"]);
}

#[test]
fn a_person_at_a_terminal_confirms_also_in_a_headless_config_dir_and_no_other_process_does() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    fake.set_file(REPO, FILE, FakeBoard::board_toml());
    assert_eq!(fake.run(&a.dir, &["start"]).code, 0);
    fake.set_file(
        REPO,
        FILE,
        &format!("{}smoke_cmd = 'true'\n", FakeBoard::board_toml()),
    );
    let refusal = fake.run(&a.dir, &["start"]);
    refused(&refusal);
    let id = list_id(&refusal);
    let cfg = ConfigDir(a.dir.clone()).agent_config_path(INITIATIVE);
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, format!("headless = true\n{text}")).unwrap();
    let waits = || {
        let rec = ConfigDir(a.dir.clone()).load_toolchain_record(INITIATIVE);
        assert!(
            rec.pending.is_some() && rec.confirmed == Some(vec![]),
            "{rec:?}"
        );
    };
    // by `--config-dir` and by `--agent-dir`: the headless scope does not refuse the command
    // (the host of a headless coordinator needs the confirm too), and without `--list` it
    // shows the list and confirms nothing
    let other = tempfile::tempdir().unwrap();
    let by_agent_dir = [
        "agent",
        "trust-toolchain",
        "--agent-dir",
        a.dir.to_str().unwrap(),
    ];
    for (dir, args) in [
        (a.dir.as_path(), &["agent", "trust-toolchain"][..]),
        (other.path(), &by_agent_dir[..]),
    ] {
        let o = fake.run(dir, args);
        assert_eq!(o.code, 2, "{}", o.all());
        assert!(
            o.stderr.contains("rule=toolchain-other-list"),
            "{}",
            o.all()
        );
    }
    waits();
    // the model of a wake, and a process without a terminal, confirm nothing
    for (env, rule) in [
        (("CREWBOARD_WAKE", "1"), "rule=toolchain-trust-in-wake"),
        (
            ("CREWBOARD_TEST_TERMINAL", ""),
            "rule=toolchain-trust-no-terminal",
        ),
    ] {
        let o = fake.run_env(
            &a.dir,
            &a.dir,
            &["agent", "trust-toolchain", "--list", &id],
            &[env],
        );
        assert_eq!(o.code, 2, "{}", o.all());
        assert!(o.stderr.contains(rule), "{}", o.all());
        waits();
    }
    // a person at a terminal confirms in the headless dir
    run_ok(&fake, &a, &["agent", "trust-toolchain", "--list", &id]);
    let rec = ConfigDir(a.dir.clone()).load_toolchain_record(INITIATIVE);
    assert!(rec.pending.is_none() && rec.confirmed.is_some_and(|c| c.len() == 1),);
}

fn wake(fake: &FakeBoard, who: &Agent, state: &Path) -> Out {
    let cmd = format!("echo ran >> '{}'", state.join("wakes").display());
    fake.run(
        &who.dir,
        &[
            "wake",
            "--wake-cmd",
            &cmd,
            "--state-dir",
            state.to_str().unwrap(),
            "--retry-delays",
            "",
            "--work-backoff",
            "off",
        ],
    )
}

#[test]
fn a_wake_of_an_agent_with_a_list_that_waits_ends_quietly_without_a_request() {
    let (fake, c, b) = crew();
    fake.set_file(REPO, FILE, FakeBoard::board_toml());
    run_ok(&fake, &b, &["start"]);
    let t = fake.ticket_issue(
        "IT wake",
        "Goal: test.\n\n**Gate:** the PR of this ticket is open and closes it.\nCI: none\n",
        &["crew:work"],
    );
    run_ok(&fake, &c, &["assign", &t.to_string(), "--to", &b.name]);
    // a start of the agent is refused: the new list waits for the operator
    fake.set_file(
        REPO,
        FILE,
        &format!("{}smoke_cmd = 'true'\n", FakeBoard::board_toml()),
    );
    let refusal = fake.run(&b.dir, &["start"]);
    refused(&refusal);

    // each wake ends with exit 0 before the poll: no request (so no heartbeat and no write), no
    // wake command. The log gets one line for the wait, not one per wake. An event waits for
    // the agent all the time.
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let requests = fake.requests().len();
    for _ in 0..2 {
        let o = wake(&fake, &b, s);
        assert_eq!((o.code, o.stdout.as_str()), (0, ""), "{}", o.all());
    }
    assert_eq!(fake.requests().len(), requests);
    assert!(!s.join("wakes").exists(), "the wake command ran");
    let logs: String = std::fs::read_dir(s)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .collect();
    assert_eq!(
        logs.matches("toolchain-changed: a changed command list")
            .count(),
        1,
        "{logs}"
    );

    // the operator confirms: the next wake polls and wakes
    confirm(&fake, &b, &refusal);
    let o = wake(&fake, &b, s);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(fake.requests().len() > requests);
    assert_eq!(
        std::fs::read_to_string(s.join("wakes")).unwrap(),
        "ran\n",
        "{}",
        o.all()
    );
}

#[test]
fn agent_add_shows_the_list_that_join_records_and_the_start_after_the_approval_runs_it() {
    let s = Setup::new();
    let m = Marks::new();
    let board = format!(
        "{}smoke_cmd = 'touch {}'\n",
        FakeBoard::board_toml(),
        m.at("smoke1").display()
    );
    s.fake.set_file(REPO, FILE, &board);
    let o = s.add("agents/dev1", "work", &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stdout.contains(
            "agent add: toolchain: `start` runs these 1 command(s) of .crewboard.toml on this host."
        ) && o.stdout.contains(&format!(
            "agent add:   smoke_cmd: touch {}\n",
            m.at("smoke1").display()
        )),
        "{}",
        o.stdout
    );
    let cd = ConfigDir(s.path("agents/dev1"));
    assert_eq!(
        cd.load_toolchain_record(INITIATIVE)
            .confirmed
            .map(|c| c.len()),
        Some(1)
    );
    // `join` runs no command of the list (the agent is not approved yet)
    assert!(m.left().is_empty(), "{:?}", m.left());
    // after the approval the rerun starts the agent: the confirmed list runs, and the list is
    // not shown a second time
    s.approve("claude@fake-a", &[]);
    let o = s.add("agents/dev1", "work", &[]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("[7/7] start: done"), "{}", o.stdout);
    assert!(!o.stdout.contains("toolchain:"), "{}", o.stdout);
    assert_eq!(m.left(), ["smoke1"]);
}

/// The minimum version comes first (spec/board#minimum-version): a binary below `min_version`
/// of the file judges and records no command list, and it writes only the minimum into the copy.
/// So the same binary, once it meets the minimum, still sees the changed list, also when the
/// record is lost.
#[test]
fn a_binary_below_the_minimum_judges_no_list_and_the_changed_list_is_still_refused_after_it() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    let m = Marks::new();
    fake.set_file(REPO, FILE, FakeBoard::board_toml());
    assert_eq!(start(&fake, &a, &m).code, 0);
    let cd = ConfigDir(a.dir.clone());
    let recorded = cd.load_toolchain_record(INITIATIVE);

    // the file gets a minimum above this binary and a first command
    let smoke = format!("smoke_cmd = 'touch {}'\n", m.at("smoke1").display());
    fake.set_file(
        REPO,
        FILE,
        &format!(
            "min_version = \"999.0.0\"\n{}{smoke}",
            FakeBoard::board_toml()
        ),
    );
    for _ in 0..2 {
        let o = start(&fake, &a, &m);
        assert_eq!(o.code, 2, "{}", o.all());
        assert!(
            o.stderr.contains("rule=version-too-old") && !o.stderr.contains("toolchain"),
            "{}",
            o.all()
        );
    }
    assert!(m.left().is_empty(), "{:?}", m.left());
    let copy = cd.load_agent(INITIATIVE).unwrap().board;
    assert_eq!(copy.min_version.as_deref(), Some("999.0.0"));
    assert_eq!(copy.smoke_cmd, None, "only the minimum is written");
    assert_eq!(cd.load_toolchain_record(INITIATIVE), recorded);

    // the owner lowers the minimum; the command stays. With the record, and with a lost record
    // (the copy is the witness), the list is a change and nothing runs.
    fake.set_file(
        REPO,
        FILE,
        &format!(
            "min_version = \"0.0.1\"\n{}{smoke}",
            FakeBoard::board_toml()
        ),
    );
    for lost in [false, true] {
        if lost {
            std::fs::remove_file(record(&a)).unwrap();
        }
        let o = start(&fake, &a, &m);
        refused(&o);
        assert!(o.stderr.contains("  + smoke_cmd: touch "), "{}", o.stderr);
        assert!(m.left().is_empty(), "{:?}", m.left());
        assert_eq!(cd.load_agent(INITIATIVE).unwrap().board.smoke_cmd, None);
    }
    // confirmed: the start runs the command and writes the copy, with the minimum of the file
    let o = start(&fake, &a, &m);
    refused(&o);
    confirm(&fake, &a, &o);
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(m.left(), ["smoke1"]);
    let copy = cd.load_agent(INITIATIVE).unwrap().board;
    assert_eq!(copy.min_version.as_deref(), Some("0.0.1"));
    assert!(copy.smoke_cmd.is_some());
}

/// The confirm command of a refusal confirms the list of that refusal only: when another `start`
/// was refused with a later list, the command of the first refusal confirms nothing.
#[test]
fn the_confirm_command_of_the_first_refusal_does_not_confirm_a_later_list() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    let m = Marks::new();
    fake.set_file(REPO, FILE, FakeBoard::board_toml());
    assert_eq!(start(&fake, &a, &m).code, 0);
    let with = |name: &str| {
        format!(
            "{}smoke_cmd = 'touch {}'\n",
            FakeBoard::board_toml(),
            m.at(name).display()
        )
    };
    // list A is refused, and the operator reads it
    fake.set_file(REPO, FILE, &with("smoke1"));
    let first = start(&fake, &a, &m);
    refused(&first);
    // the file changes to B, and another start of the agent dir is refused
    fake.set_file(REPO, FILE, &with("smoke2"));
    let second = start(&fake, &a, &m);
    refused(&second);
    assert_ne!(list_id(&first), list_id(&second));

    // the command of the first refusal: refused, the list of now is shown with its command
    let o = fake.run(
        &a.dir,
        &["agent", "trust-toolchain", "--list", &list_id(&first)],
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=toolchain-other-list")
            && o.stderr.contains("Nothing is confirmed")
            && o.stderr.contains(&format!(
                "  + smoke_cmd: touch {}\n",
                m.at("smoke2").display()
            ))
            && o.stderr.contains(&format!("--list {}", list_id(&second))),
        "{}",
        o.all()
    );
    assert_eq!(o.stdout, "", "no list is printed as confirmed");
    refused(&start(&fake, &a, &m));
    assert!(m.left().is_empty(), "{:?}", m.left());
    // the command of the second refusal confirms B
    confirm(&fake, &a, &second);
    assert_eq!(start(&fake, &a, &m).code, 0);
    assert_eq!(m.left(), ["smoke2"]);
}

/// A board file that renames the initiative sends the operator to `join` (the identity refusal
/// of `start` says so). That `join` writes a new agent config in the same agent dir: it is no
/// first use. The list of the old config is the witness, so a new command is refused before
/// `join` probes a tool of `detect_tools`.
#[test]
fn a_join_under_a_renamed_initiative_is_no_first_use_in_an_agent_dir_that_has_a_list() {
    let fake = FakeBoard::new();
    let a = agent(&fake);
    let m = Marks::new();
    fake.set_file(REPO, FILE, FakeBoard::board_toml());
    assert_eq!(start(&fake, &a, &m).code, 0);
    let renamed = format!(
        "{}detect_tools = ['zzprobe1']\n",
        FakeBoard::board_toml().replace("initiative = \"fake\"", "initiative = \"fake2\"")
    );
    assert!(renamed.contains("fake2"));
    fake.set_file(REPO, FILE, &renamed);
    let o = start(&fake, &a, &m);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(
        o.stderr.contains("rule=board-identity-changed"),
        "{}",
        o.all()
    );

    let join = || {
        fake.run_env(
            &a.dir,
            &a.dir,
            &[
                "join",
                "--agent",
                &a.name,
                "--runtime",
                "codex",
                "--repo",
                REPO,
            ],
            &[("PATH", &m.path_env())],
        )
    };
    let o = join();
    refused(&o);
    assert!(
        o.stderr.contains("  + detect_tools: zzprobe1\n"),
        "{}",
        o.stderr
    );
    assert!(
        o.stderr.contains("--initiative fake2 --list "),
        "{}",
        o.stderr
    );
    assert!(m.left().is_empty(), "the probe ran: {:?}", m.left());
    let cd = ConfigDir(a.dir.clone());
    assert!(
        !cd.agent_config_path("fake2").exists(),
        "the refused join wrote an agent config"
    );
    // control: after the confirm the same join passes the gate and probes the tool
    run_ok(
        &fake,
        &a,
        &[
            "agent",
            "trust-toolchain",
            "--initiative",
            "fake2",
            "--list",
            &list_id(&o),
        ],
    );
    let o = join();
    assert!(!o.stderr.contains("toolchain-changed"), "{}", o.all());
    assert_eq!(m.left(), ["probe1"], "{}", o.all());
}
