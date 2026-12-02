//! The time budget and the heartbeat of `crewboard wake`, with a real child process and a fake
//! board: the stop reaches the grandchildren, the coordinator hears of it, and a wake that is
//! killed leaves no heartbeat behind. The flow itself is unit-tested in `src/wake/cmd.rs`.

#![cfg(unix)]

use crate::support::board::{Agent, FakeBoard};
use crate::support::cli::{crew, run_ok};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Wait until `f` holds, at most `secs`.
fn until(secs: u64, f: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f()
}

/// A dev agent that owns an In Progress ticket, with the events read.
fn working(fake: &FakeBoard, c: &Agent, b: &Agent) -> u64 {
    let t = fake.ticket_issue(
        "IT budget",
        "Goal: test.\n\n**Gate:** the PR of this ticket is open and closes it.\nCI: none\n",
        &["crew:work"],
    );
    run_ok(fake, c, &["assign", &t.to_string(), "--to", &b.name]);
    run_ok(fake, b, &["take", &t.to_string()]);
    let _ = fake.poll_json(b);
    t
}

fn wake_cmd(fake: &FakeBoard, who: &Agent, state: &Path, extra: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_crewboard"));
    c.env_remove("CREWBOARD_WAKE");
    c.arg("--config-dir")
        .arg(&who.dir)
        .arg("wake")
        .args(["--state-dir", state.to_str().unwrap()])
        .args(["--retry-delays", "", "--work-backoff", "0"])
        .args(extra)
        .env("CREWBOARD_API_BASE", fake.base())
        .env("GH_TOKEN", "ghp_faketoken")
        .env_remove("GITHUB_TOKEN")
        .env("CREWBOARD_KILL_GRACE", "1");
    c
}

#[test]
fn a_wake_over_its_budget_is_stopped_with_its_grandchildren_and_the_coordinator_hears_of_it() {
    let (fake, c, b) = crew();
    let t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let (child, grand, apart) = (
        s.join("child.pid"),
        s.join("grand.pid"),
        s.join("apart.pid"),
    );
    // a child, a grandchild in a subshell, and a grandchild in a session of its own (the group of
    // the wake does not reach it; the tree of the wake does)
    let cmd = format!(
        "sleep 300 & echo $! > '{}'; (sleep 300 & echo $! > '{}'; wait) & perl -MPOSIX -e 'POSIX::setsid(); exec \"sleep\", \"300\"' & echo $! > '{}'; wait",
        child.display(),
        grand.display(),
        apart.display()
    );
    let t0 = Instant::now();
    let o = wake_cmd(
        &fake,
        &b,
        s,
        &[
            "--wake-cmd",
            &cmd,
            "--max-wake",
            "2s",
            "--heartbeat-every",
            "0",
        ],
    )
    .output()
    .unwrap();
    let code = o.status.code();
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        t0.elapsed() < Duration::from_secs(30),
        "stopped at the budget, not at the end"
    );
    for f in [&child, &grand, &apart] {
        let pid = std::fs::read_to_string(f).unwrap().trim().to_string();
        assert!(until(5, || !alive(&pid)), "process {pid} is still alive");
    }
    assert!(
        stderr.contains("wake stopped at the time budget of 2s"),
        "{stderr}"
    );
    let said = fake.requests().iter().any(|r| {
        r.method == "POST"
            && r.body
                .contains("stopped at the time budget (2s) of the wake wrapper")
    });
    assert!(said, "the coordinator got the message on #{t}");
    assert!(!s.join("wake.lock").exists());
    assert!(s.join("last-wake").exists());
    // twin: inside its budget the wake ends by itself and says nothing
    let before = fake.requests().len();
    let o = wake_cmd(
        &fake,
        &b,
        s,
        &[
            "--wake-cmd",
            "true",
            "--max-wake",
            "20s",
            "--heartbeat-every",
            "0",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(o.status.code(), Some(0));
    let new: Vec<_> = fake.requests().into_iter().skip(before).collect();
    assert!(
        !new.iter()
            .any(|r| r.method == "POST" && r.body.contains("time budget")),
        "{new:?}"
    );
}

#[test]
fn a_killed_wake_leaves_no_heartbeat_behind() {
    let (fake, c, b) = crew();
    let _t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let pidf = s.join("child.pid");
    let cmd = format!("sleep 300 & echo $! > '{}'; wait", pidf.display());
    let mut child = wake_cmd(
        &fake,
        &b,
        s,
        &[
            "--wake-cmd",
            &cmd,
            "--max-wake",
            "off",
            "--heartbeat-every",
            "1",
        ],
    )
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .unwrap();
    // wait for the wake to start, then for a call of the heartbeat thread (the gate polled once)
    let seen = until(15, || pidf.exists());
    assert!(seen, "the wake started");
    let base = fake.requests().len();
    assert!(
        until(10, || fake.requests().len() > base + 1),
        "the heartbeat thread sends something"
    );
    // SIGKILL: no TERM handler runs, so the thread must die with the process
    child.kill().unwrap();
    child.wait().unwrap();
    let pid = std::fs::read_to_string(&pidf).unwrap().trim().to_string();
    // the orphaned sleep is not the subject of this test: remove it
    let _ = Command::new("kill").arg(&pid).status();
    // a request that was on its way when the process died may still be counted: wait until the
    // count is the same twice, 100 ms apart
    let counted = std::cell::Cell::new(fake.requests().len());
    until(5, || {
        std::thread::sleep(Duration::from_millis(100));
        let now = fake.requests().len();
        now == counted.replace(now)
    });
    let after_kill = counted.get();
    // a real wait: "nothing is sent" has no event to wait for, only two intervals of the
    // heartbeat that must pass without a call
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        fake.requests().len(),
        after_kill,
        "no call to the board after the kill (two intervals)"
    );
}

#[test]
fn a_wake_that_ignores_term_is_killed_after_the_grace_with_its_session_grandchild() {
    let (fake, c, b) = crew();
    let _t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let (child, apart) = (s.join("child.pid"), s.join("apart.pid"));
    // the wake itself, a child and a grandchild in a session of its own ignore TERM: only KILL
    // ends them, and only after the grace
    let cmd = format!(
        "trap '' TERM; echo $$ > '{}'; perl -MPOSIX -e 'POSIX::setsid(); $SIG{{TERM}}=\"IGNORE\"; exec \"sleep\", \"300\"' & echo $! > '{}'; sleep 300",
        child.display(),
        apart.display()
    );
    let t0 = Instant::now();
    let o = wake_cmd(
        &fake,
        &b,
        s,
        &[
            "--wake-cmd",
            &cmd,
            "--max-wake",
            "2s",
            "--heartbeat-every",
            "0",
        ],
    )
    .output()
    .unwrap();
    let took = t0.elapsed();
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(o.status.code(), Some(0), "{stderr}");
    // budget 2 s, then a grace of 1 s (CREWBOARD_KILL_GRACE=1) before the KILL
    assert!(
        took >= Duration::from_millis(2900),
        "no KILL before the grace: {took:?}"
    );
    assert!(took < Duration::from_secs(30), "bounded: {took:?}");
    for f in [&child, &apart] {
        let pid = std::fs::read_to_string(f).unwrap().trim().to_string();
        assert!(until(5, || !alive(&pid)), "process {pid} is still alive");
    }
    assert!(!s.join("wake.lock").exists(), "the lock is released");
    let said = fake
        .requests()
        .iter()
        .any(|r| r.method == "POST" && r.body.contains("stopped at the time budget (2s)"));
    assert!(said, "the coordinator heard of it");
}

const BIN: &str = env!("CARGO_BIN_EXE_crewboard");

/// `crewboard lock take` of `dir` for `holder`, as a job without a pid (`--pid 0 --expect 600`).
fn take_host_lock(dir: &Path, holder: &str) {
    let o = Command::new(BIN)
        .env_remove("CREWBOARD_WAKE")
        .args(["lock", "take"])
        .arg(dir)
        .args([
            "--holder",
            holder,
            "--no-board",
            "--pid",
            "0",
            "--expect",
            "600",
        ])
        .env("HOST_LOCK_PS_CMD", "true")
        .env_remove("HOST_LOCK_HOST")
        .env_remove("CREWBOARD_HOST_LOCK")
        .env_remove("CREWBOARD_HOST_LOCK_PID")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    assert!(dir.join("owner").is_file());
}

/// A wake of `b` with the host lock `hl`; no CI on this host for the locks of the wake command.
fn wake_with_lock(fake: &FakeBoard, b: &Agent, s: &Path, hl: &Path, extra: &[&str]) -> Command {
    let hl = hl.to_str().unwrap();
    let mut args = vec!["--agent", b.name.as_str(), "--host-lock", hl];
    args.extend_from_slice(&["--heartbeat-every", "0"]);
    args.extend_from_slice(extra);
    let mut c = wake_cmd(fake, b, s, &args);
    c.env("HOST_LOCK_PS_CMD", "true")
        .env_remove("HOST_LOCK_HOST")
        .env_remove("CREWBOARD_HOST_LOCK")
        .env_remove("CREWBOARD_HOST_LOCK_PID");
    c
}

fn wake_log(s: &Path) -> String {
    std::fs::read_to_string(s.join("wake.log")).unwrap_or_default()
}

#[test]
fn tb1_a_budget_stop_releases_the_host_lock_of_the_agent_tb2_a_wake_inside_its_budget_keeps_it() {
    let (fake, c, b) = crew();
    let _t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let hl = s.join("heavy.lock.d");
    take_host_lock(&hl, &b.name);
    let child = s.join("child.pid");
    let cmd = format!("sleep 300 & echo $! > '{}'; wait", child.display());
    let o = wake_with_lock(&fake, &b, s, &hl, &["--wake-cmd", &cmd, "--max-wake", "2s"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let pid = std::fs::read_to_string(&child).unwrap().trim().to_string();
    assert!(until(5, || !alive(&pid)), "process {pid} is still alive");
    assert!(!hl.exists(), "the host lock is released: {}", wake_log(s));
    assert!(
        wake_log(s).contains(&format!(
            "host lock {}: released for {}",
            hl.display(),
            b.name
        )),
        "{}",
        wake_log(s)
    );
    assert!(!s.join("wake.lock").exists());
    // TB2: a wake that ends inside its budget says nothing and keeps the host lock
    take_host_lock(&hl, &b.name);
    let before = fake.requests().len();
    let ran = s.join("ran");
    let cmd = format!("touch '{}'", ran.display());
    let o = wake_with_lock(
        &fake,
        &b,
        s,
        &hl,
        &["--wake-cmd", &cmd, "--max-wake", "20s"],
    )
    .output()
    .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(ran.exists(), "the wake ran");
    assert!(hl.join("owner").is_file(), "the host lock stays");
    assert!(wake_log(s).contains("wake finished OK"), "{}", wake_log(s));
    let new: Vec<_> = fake.requests().into_iter().skip(before).collect();
    assert!(
        !new.iter()
            .any(|r| r.method == "POST" && r.body.contains("time budget")),
        "{new:?}"
    );
}

#[test]
fn tb10_a_budget_stop_of_a_lock_run_leaves_no_lock_dir() {
    let (fake, c, b) = crew();
    let _t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let hl = s.join("heavy.lock.d");
    let started = s.join("started");
    // the job leaves a marker only once it runs under the lock
    let cmd = format!(
        "'{BIN}' lock run '{}' --holder '{}' --no-board -- sh -c 'touch \"$1\"; sleep 300' sh '{}' & wait",
        hl.display(),
        b.name,
        started.display()
    );
    let o = wake_with_lock(&fake, &b, s, &hl, &["--wake-cmd", &cmd, "--max-wake", "3s"])
        // time for the run to pass the TERM on to its job and to release
        .env("CREWBOARD_KILL_GRACE", "6")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(
        started.exists(),
        "the job ran under the lock: {}",
        wake_log(s)
    );
    assert!(
        !hl.exists(),
        "no lock dir is left, not even an empty one: {}",
        wake_log(s)
    );
}

#[test]
fn tb11_a_budget_stop_keeps_a_detached_job_and_its_lock_tb11b_the_job_releases_it_later() {
    let (fake, c, b) = crew();
    let _t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let hl = s.join("heavy.lock.d");
    let res = s.join("res");
    // the job outlives the budget (3 s) and the grace (2 s) by a wide margin
    let cmd = format!(
        "'{BIN}' lock run '{}' --holder '{}' --no-board --detach --result '{}' -- sh -c 'sleep 12; echo jobdone'; sleep 300",
        hl.display(),
        b.name,
        res.display()
    );
    let o = wake_with_lock(&fake, &b, s, &hl, &["--wake-cmd", &cmd, "--max-wake", "3s"])
        .env("CREWBOARD_KILL_GRACE", "2")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let owner = std::fs::read_to_string(hl.join("owner")).unwrap_or_default();
    let job = owner
        .lines()
        .find_map(|l| l.strip_prefix("pid="))
        .unwrap_or_default()
        .to_string();
    assert!(!job.is_empty() && alive(&job), "the job lives: {owner}");
    assert!(owner.lines().any(|l| l == "detached=1"), "{owner}");
    assert!(!res.exists(), "the job has not ended");
    assert!(
        wake_log(s).contains(&format!("host lock {}: kept for {}", hl.display(), b.name)),
        "{}",
        wake_log(s)
    );
    // TB11b: the job ends after the stop, writes its result and releases the lock
    assert!(
        until(30, || std::fs::read_to_string(&res)
            .is_ok_and(|t| t.starts_with("rc=0 "))),
        "result: {:?}",
        std::fs::read_to_string(&res)
    );
    assert!(until(5, || !hl.exists()), "the lock is released");
}

/// The poll at a budget stop writes its events to `<events file>.unhandled` before the cursor
/// moves. When that file cannot be written, the cursor stays: a later poll still gives the
/// message, and the coordinator still hears of the stop.
#[test]
fn a_budget_stop_that_cannot_keep_its_events_leaves_them_unread() {
    let (fake, c, b) = crew();
    let t = working(&fake, &c, &b);
    let st = tempfile::tempdir().unwrap();
    let s = st.path();
    let events = s.join("events.txt");
    let (ready, go) = (s.join("ready"), s.join("go"));
    // the wake command puts a dir where the kept events go, then waits for the message
    let cmd = format!(
        "mkdir '{}.unhandled'; touch '{}'; while [ ! -e '{}' ]; do sleep 0.1; done; sleep 300",
        events.display(),
        ready.display(),
        go.display()
    );
    let child = wake_cmd(
        &fake,
        &b,
        s,
        &[
            "--wake-cmd",
            &cmd,
            "--max-wake",
            "8s",
            "--heartbeat-every",
            "0",
            "--events-file",
            events.to_str().unwrap(),
        ],
    )
    .stderr(std::process::Stdio::piped())
    .spawn()
    .unwrap();
    assert!(until(8, || ready.exists()), "the wake command started");
    // after the poll of the wake start: a message to the agent that the wake has not read
    let _ = fake.poll_json(&c);
    run_ok(
        &fake,
        &c,
        &[
            "say",
            &t.to_string(),
            "--to",
            &b.name,
            "--kind",
            "request",
            "--body",
            "please rebase",
        ],
    );
    std::fs::write(&go, "").unwrap();
    let o = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(o.status.code(), Some(0), "{stderr}");
    let log = format!(
        "{stderr}{}",
        std::fs::read_to_string(s.join("wake.log")).unwrap_or_default()
    );
    assert!(
        log.contains("wake stopped at the time budget of 8s"),
        "{log}"
    );
    assert!(log.contains("cannot keep the events in "), "{log}");
    // the coordinator heard of the stop
    assert!(
        fake.requests().iter().any(|r| r.method == "POST"
            && r.body
                .contains("stopped at the time budget (8s) of the wake wrapper")),
        "no budget message on #{t}"
    );
    // the cursor did not move: the message is still unread
    let (again, code) = fake.poll_json(&b);
    assert_eq!(code, 0, "{again}");
    assert!(again.to_string().contains("please rebase"), "{again}");
}
