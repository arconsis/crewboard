//! `min_version` of `.crewboard.toml` (spec/board#minimum-version), against the fake GitHub: a
//! binary below the minimum refuses every agent command with `version-too-old`, an owner command
//! prints one warning and goes on, and `status` shows the version of each agent. The minimum
//! `999.0.0` is above every build, `0.0.1` below.

use crate::support::board::{Agent, FakeBoard, INITIATIVE, REPO};
use crate::support::cli::{crew, no_unhandled, run_ok, run_refused, writes};
use crewboard::config::ConfigDir;
use crewboard::rules::Role;

const FILE: &str = ".crewboard.toml";
const RULE: &str = "version-too-old";
const BINARY: &str = env!("CARGO_PKG_VERSION");
/// The fix names the person: an agent never updates crewboard itself.
const FIX: &str = "Fix: the person who runs this host runs `crewboard update`; an agent stops here and does not update itself";

/// The board file with a minimum (`None`: without the key).
fn board(min: Option<&str>) -> String {
    let key = min.map_or(String::new(), |m| format!("min_version = \"{m}\"\n"));
    format!("{key}{}", FakeBoard::board_toml())
}

/// The minimum in the agent's copy of the board config.
fn copy_min(a: &Agent) -> Option<String> {
    ConfigDir(a.dir.clone())
        .load_agent(INITIATIVE)
        .unwrap()
        .board
        .min_version
}

fn set_copy_min(a: &Agent, min: Option<&str>) {
    let cd = ConfigDir(a.dir.clone());
    let mut c = cd.load_agent(INITIATIVE).unwrap();
    c.board.min_version = min.map(str::to_string);
    cd.save_agent(&c).unwrap();
}

fn file_reads(fake: &FakeBoard) -> usize {
    fake.requests()
        .iter()
        .filter(|r| r.method == "GET" && r.path.contains(&format!("/contents/{FILE}")))
        .count()
}

#[test]
fn every_agent_command_of_a_binary_below_the_minimum_is_refused_and_writes_nothing() {
    let (fake, c, b) = crew();
    fake.set_file(REPO, FILE, &board(Some("999.0.0")));
    set_copy_min(&b, Some("999.0.0"));
    set_copy_min(&c, Some("999.0.0"));
    let before = writes(&fake);
    for (who, args) in [
        (&b, vec!["mine"]),
        (&b, vec!["heartbeat"]),
        (&b, vec!["poll"]),
        (&b, vec!["start"]),
        (&b, vec!["take", "2"]),
        (&c, vec!["assign", "2", "--to", "hermes@fake-b"]),
    ] {
        let o = run_refused(&fake, who, &args, RULE);
        for part in [BINARY, "999.0.0", "min_version", FIX] {
            assert!(o.stderr.contains(part), "{part} for {args:?}: {}", o.all());
        }
    }
    assert_eq!(writes(&fake), before, "a refused command writes nothing");

    // control: the same commands pass with a minimum that this binary meets
    fake.set_file(REPO, FILE, &board(Some("0.0.1")));
    set_copy_min(&b, Some("0.0.1"));
    let o = fake.run(&b.dir, &["heartbeat"]);
    assert_eq!(o.code, 0, "{}", o.all());
    let o = fake.run(&b.dir, &["mine"]);
    assert!(!o.stderr.contains(RULE) && o.code != 2, "{}", o.all());
    no_unhandled(&fake);
}

#[test]
fn a_minimum_that_the_owner_lowered_lets_the_agent_in_again_with_one_read() {
    let fake = FakeBoard::new();
    let a = fake.agent("claude@fake-a", Role::Dev);
    set_copy_min(&a, Some("999.0.0"));
    // the file cannot be read: the copy decides
    run_refused(&fake, &a, &["heartbeat"], RULE);
    // the file still has the minimum: refused, and the refusal comes right after that read
    fake.set_file(REPO, FILE, &board(Some("999.0.0")));
    run_refused(&fake, &a, &["heartbeat"], RULE);
    assert!(
        fake.requests().last().unwrap().path.ends_with(FILE),
        "{:?}",
        fake.requests().last()
    );

    // the owner lowers it (here: removes the key): the next command passes after one read
    fake.set_file(REPO, FILE, &board(None));
    let reads = file_reads(&fake);
    run_ok(&fake, &a, &["heartbeat"]);
    assert_eq!(file_reads(&fake), reads + 1);
    assert_eq!(
        copy_min(&a).as_deref(),
        Some("999.0.0"),
        "only `start` writes the copy"
    );
    // `start` writes the copy, and the commands after it need no read of the file
    let o = run_ok(&fake, &a, &["start"]);
    assert!(o.stdout.contains("board config updated"), "{}", o.stdout);
    assert_eq!(copy_min(&a), None);
    let reads = file_reads(&fake);
    run_ok(&fake, &a, &["heartbeat"]);
    assert_eq!(file_reads(&fake), reads, "no read while the copy is met");
    no_unhandled(&fake);
}

#[test]
fn start_learns_a_new_minimum_keeps_it_and_refuses() {
    let fake = FakeBoard::new();
    let a = fake.agent("claude@fake-a", Role::Dev);
    fake.set_file(REPO, FILE, &board(Some("999.0.0")));
    assert_eq!(copy_min(&a), None);
    // a command that does not read the file still runs: the copy has no minimum
    run_ok(&fake, &a, &["heartbeat"]);
    let before = writes(&fake);
    run_refused(&fake, &a, &["start"], RULE);
    assert_eq!(copy_min(&a).as_deref(), Some("999.0.0"));
    assert_eq!(writes(&fake), before, "the refused start writes nothing");
    run_refused(&fake, &a, &["heartbeat"], RULE);

    // control: a minimum that this binary meets reaches the copy and `start` passes
    let b = fake.agent("hermes@fake-b", Role::Dev);
    fake.set_file(REPO, FILE, &board(Some("0.0.1")));
    let o = run_ok(&fake, &b, &["start"]);
    assert!(
        o.stdout
            .lines()
            .any(|l| l.starts_with("board config updated") && l.ends_with(": min_version")),
        "{}",
        o.stdout
    );
    assert_eq!(copy_min(&b).as_deref(), Some("0.0.1"));
    no_unhandled(&fake);
}

#[test]
fn join_of_a_binary_below_the_minimum_is_refused_before_any_write() {
    let fake = FakeBoard::new();
    fake.set_file(REPO, FILE, &board(Some("999.0.0")));
    let dir = tempfile::tempdir().unwrap();
    let args = [
        "join",
        "--agent",
        "codex@fake-z",
        "--runtime",
        "codex",
        "--model",
        "it",
        "--repo",
        REPO,
    ];
    let o = fake.run(dir.path(), &args);
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains(RULE), "{}", o.all());
    assert_eq!(writes(&fake), 0);
    // control: the same join is not refused for the version without the minimum
    fake.set_file(REPO, FILE, &board(None));
    let o = fake.run(dir.path(), &args);
    assert!(!o.stderr.contains(RULE), "{}", o.all());
}

#[test]
fn an_owner_command_warns_once_and_goes_on_and_the_local_commands_always_work() {
    let (fake, _c, b) = crew();
    let owner = tempfile::tempdir().unwrap();
    std::fs::write(
        ConfigDir(owner.path().to_path_buf()).board_config_path(INITIATIVE),
        board(Some("999.0.0")),
    )
    .unwrap();
    let warning = format!(
        "warning: crewboard {BINARY} is older than 999.0.0, the min_version of {FILE}. {FIX}"
    );
    let o = fake.run(owner.path(), &["status"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(o.stderr.matches(&warning).count(), 1, "{}", o.all());
    assert!(o.stdout.contains("agents (2):"), "{}", o.stdout);
    let o = fake.run(owner.path(), &["audit", "--initiative", INITIATIVE]);
    assert!(o.code != 2 && o.stderr.contains(&warning), "{}", o.all());

    // an agent below the minimum still reads `status` (as a reader, with the warning)
    set_copy_min(&b, Some("999.0.0"));
    let o = fake.run(&b.dir, &["status"]);
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stderr.contains(&warning), "{}", o.all());
    // `doctor`, `--version`, `--help` and `update` never refuse for the version
    for args in [
        vec!["doctor"],
        vec!["--version"],
        vec!["--help"],
        vec!["status", "--help"],
    ] {
        let o = fake.run(&b.dir, &args);
        assert_eq!(o.code, 0, "{args:?}: {}", o.all());
    }
    let empty = tempfile::tempdir().unwrap();
    let from = empty.path().display().to_string();
    let o = fake.run(&b.dir, &["update", "--check", "--from", &from]);
    assert!(!o.stderr.contains(RULE), "{}", o.all());

    // control: no warning without the key
    let plain = fake.owner_dir();
    let o = fake.run(plain.path(), &["status"]);
    assert!(
        o.code == 0 && !o.stderr.contains("min_version"),
        "{}",
        o.all()
    );
}

#[test]
fn doctor_setup_has_one_line_for_the_version() {
    let fake = FakeBoard::new();
    let a = fake.agent("claude@fake-a", Role::Dev);
    let line = |a: &Agent| {
        let o = fake.run(&a.dir, &["doctor", "--setup"]);
        let lines: Vec<String> = o
            .stdout
            .lines()
            .filter(|l| l.contains("crewboard version:"))
            .map(str::to_string)
            .collect();
        assert_eq!(lines.len(), 1, "{}", o.all());
        (lines[0].clone(), o)
    };
    let (l, _) = line(&a);
    assert_eq!(
        l,
        format!("ok    crewboard version: {BINARY} (the board sets no min_version)")
    );
    set_copy_min(&a, Some("0.0.1"));
    let (l, _) = line(&a);
    assert_eq!(
        l,
        format!("ok    crewboard version: {BINARY} (the board needs 0.0.1 or newer)")
    );
    set_copy_min(&a, Some("999.0.0"));
    let (l, o) = line(&a);
    assert_eq!(
        l,
        format!(
            "FAIL  crewboard version: crewboard {BINARY} is older than 999.0.0, the min_version of {FILE}. {FIX}"
        )
    );
    assert_eq!(o.code, 2, "{}", o.all());
    assert!(o.stderr.contains("setup-incomplete"), "{}", o.all());
}

#[test]
fn status_shows_the_version_of_an_agent_after_its_start() {
    let (fake, c, b) = crew();
    fake.set_file(REPO, FILE, &board(None));
    run_ok(&fake, &b, &["start"]);
    let caps = fake.item_field(&b.item_id, "Capabilities").unwrap();
    assert!(
        caps.split(' ').any(|t| t == format!("crewboard:{BINARY}")),
        "{caps}"
    );
    let o = run_ok(&fake, &c, &["status"]);
    let row = |name: &str| {
        o.stdout
            .lines()
            .find(|l| l.trim_start().starts_with(name))
            .unwrap_or_else(|| panic!("no row of {name}: {}", o.stdout))
            .to_string()
    };
    assert!(
        row(&b.name).contains(&format!("  crewboard={BINARY}  tags=")),
        "{}",
        row(&b.name)
    );
    // control: an agent that did not start with this build has no version
    assert!(
        row(&c.name).contains("  crewboard=?  tags="),
        "{}",
        row(&c.name)
    );
    let o = run_ok(&fake, &c, &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(o.stdout.lines().last().unwrap()).unwrap();
    let of = |name: &str| {
        v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap()["crewboard_version"]
            .clone()
    };
    assert_eq!(of(&b.name), BINARY);
    assert!(of(&c.name).is_null());
    assert_eq!(v["crewboard_version"], BINARY);
    assert!(v["min_version"].is_null());
    // the fact is no tag and no unknown token of the profile
    let o = run_ok(&fake, &b, &["agent", "profile", "show"]);
    assert!(!o.stdout.contains("unknown"), "{}", o.stdout);
}

/// The writes of the `Capabilities` field so far (one field per mutation, its id in the
/// variables).
fn caps_writes(fake: &FakeBoard) -> usize {
    fake.requests()
        .iter()
        .filter(|r| r.path == "/graphql" && r.body.contains("mutation"))
        .filter(|r| r.body.contains("\"PVTF_Capabilities\""))
        .count()
}

#[test]
fn a_heartbeat_of_a_new_binary_writes_its_version_once_and_keeps_the_other_facts() {
    let (fake, c, b) = crew();
    // the facts of a `start` with an older build, as on a host that a scheduled wake runs
    // after `crewboard update`: the agent never runs `start` again
    fake.set_item(
        &b.item_id,
        "Capabilities",
        "gpu arch:arm64 os:macos crewboard:0.0.1 tool:cargo",
    );
    let o = run_ok(&fake, &b, &["heartbeat"]);
    assert!(
        o.stdout
            .contains(&format!("crewboard version on the board: {BINARY}")),
        "{}",
        o.all()
    );
    assert_eq!(
        fake.item_field(&b.item_id, "Capabilities").unwrap(),
        format!("gpu arch:arm64 os:macos crewboard:{BINARY} tool:cargo")
    );
    // the same binary again: no write of the field, no line
    let n = caps_writes(&fake);
    let o = run_ok(&fake, &b, &["heartbeat"]);
    assert!(!o.stdout.contains("crewboard version"), "{}", o.all());
    assert_eq!(caps_writes(&fake), n, "no second write for the same binary");
    // the poll of a wake writes a due heartbeat, and with it the version
    fake.set_item(
        &b.item_id,
        "Capabilities",
        "arch:arm64 os:macos crewboard:0.0.2",
    );
    fake.set_item(&b.item_id, "Heartbeat", "2020-01-01T00:00:00Z");
    let _ = fake.run(&b.dir, &["poll", "--quiet"]);
    assert_eq!(
        fake.item_field(&b.item_id, "Capabilities").unwrap(),
        format!("arch:arm64 os:macos crewboard:{BINARY}")
    );
    let o = run_ok(&fake, &c, &["status"]);
    assert!(
        o.stdout.lines().any(|l| l.trim_start().starts_with(&b.name)
            && l.contains(&format!("  crewboard={BINARY}  tags="))),
        "{}",
        o.stdout
    );
    // a poll whose heartbeat is not due compares nothing and writes nothing
    fake.set_item(
        &b.item_id,
        "Capabilities",
        "arch:arm64 os:macos crewboard:0.0.3",
    );
    let n = caps_writes(&fake);
    let _ = fake.run(&b.dir, &["poll", "--quiet"]);
    assert_eq!(caps_writes(&fake), n);
    // a newer binary wrote the board (the model of the wake on another PATH): an older one does
    // not write it back, so the field does not flip at each heartbeat
    fake.set_item(
        &b.item_id,
        "Capabilities",
        "arch:arm64 os:macos crewboard:999.0.0",
    );
    let n = caps_writes(&fake);
    let o = run_ok(&fake, &b, &["heartbeat"]);
    assert!(!o.stdout.contains("crewboard version"), "{}", o.all());
    assert_eq!(caps_writes(&fake), n, "a newer version on the board stays");
}
