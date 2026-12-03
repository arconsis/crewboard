//! Stopping the wake: the process table and the signals.

use super::*;

/// A process table that a test scripts, and the signals that were sent to it.
struct FakeOs {
    tables: RefCell<std::collections::VecDeque<Vec<Proc>>>,
    group_members: Cell<bool>,
    sent: RefCell<Vec<String>>,
    /// The wait for the leader fails, as when the kernel has reaped it (SIGCHLD ignored).
    wait_fails: Cell<bool>,
}

impl FakeOs {
    fn new(tables: Vec<Vec<Proc>>, group_members: bool) -> FakeOs {
        FakeOs {
            tables: RefCell::new(tables.into()),
            group_members: Cell::new(group_members),
            sent: RefCell::new(Vec::new()),
            wait_fails: Cell::new(false),
        }
    }
    fn sent(&self) -> Vec<String> {
        self.sent.borrow().clone()
    }
}

impl Os for FakeOs {
    fn snapshot(&self, _: &dyn Fn(&str)) -> Vec<Proc> {
        let mut t = self.tables.borrow_mut();
        if t.len() > 1 {
            t.pop_front().unwrap()
        } else {
            t.front().cloned().unwrap_or_default()
        }
    }
    fn signal_group(&self, _: u32, sig: i32) {
        self.sent.borrow_mut().push(format!("group {sig}"));
    }
    fn signal_pid(&self, pid: u32, sig: i32) {
        self.sent.borrow_mut().push(format!("pid {pid} {sig}"));
    }
    fn group_alive(&self, _: u32) -> bool {
        self.group_members.get()
    }
    fn try_wait(
        &self,
        child: &mut std::process::Child,
    ) -> std::io::Result<Option<std::process::ExitStatus>> {
        if self.wait_fails.get() {
            return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
        }
        child.try_wait()
    }
}

fn proc_row(pid: u32, ppid: u32, pgid: u32, started: &str) -> Proc {
    Proc {
        pid,
        ppid,
        pgid,
        started: started.into(),
    }
}

/// A child in a group of its own that runs `script`.
fn child_running(script: &str) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new("sh");
    c.args(["-c", script]);
    c.process_group(0);
    c.spawn().unwrap()
}

/// A child that has already ended and is reaped, in a group of its own. The wait makes it
/// certain: on a loaded host `sh` may not have ended within the grace of the test, and a leader
/// that is not reaped makes its children targets (see the test of a live leader).
fn ended_child() -> std::process::Child {
    let mut c = child_running("exit 0");
    c.wait().unwrap();
    c
}

/// The table of a wake whose leader is `leader`: one grandchild in a session of its own.
fn tree(leader: u32, started: &str) -> Vec<Proc> {
    vec![proc_row(4242, leader, 4242, started)]
}

#[test]
fn when_everything_ends_on_term_no_kill_is_sent() {
    let mut child = ended_child();
    let leader = child.id();
    // a member of the wake's own group (5000) has the TERM from the group signal only
    let mut table = tree(leader, "Sat Oct 24 10:00:00 2026");
    table.push(proc_row(5000, leader, leader, "Sat Oct 24 10:00:01 2026"));
    let os = FakeOs::new(vec![table, Vec::new()], false);
    stop_group_with(&mut child, &|_| {}, &os, Duration::from_secs(5));
    let sent = os.sent();
    assert!(
        sent.iter()
            .all(|s| s.ends_with(&format!(" {}", libc::SIGTERM))),
        "{sent:?}"
    );
    assert!(
        sent.contains(&format!("pid 4242 {}", libc::SIGTERM)),
        "{sent:?}"
    );
    assert!(!sent.iter().any(|s| s.starts_with("pid 5000")), "{sent:?}");
}

#[test]
fn a_pid_that_another_process_took_is_not_killed_one_that_is_the_same_is() {
    // the grandchild ignores TERM: the same process (same start time) gets the KILL
    let mut child = ended_child();
    let leader = child.id();
    let t = tree(leader, "Sat Oct 24 10:00:00 2026");
    let os = FakeOs::new(vec![t.clone(), t.clone()], false);
    stop_group_with(&mut child, &|_| {}, &os, Duration::from_millis(100));
    assert!(
        os.sent().contains(&format!("pid 4242 {}", libc::SIGKILL)),
        "{:?}",
        os.sent()
    );
    // a stranger has the pid now (other start time): no KILL to it, none to the group
    let mut child = ended_child();
    let leader = child.id();
    let stranger = tree(leader, "Sat Oct 24 10:05:00 2026");
    let os = FakeOs::new(
        vec![tree(leader, "Sat Oct 24 10:00:00 2026"), stranger],
        false,
    );
    stop_group_with(&mut child, &|_| {}, &os, Duration::from_millis(100));
    let sent = os.sent();
    assert!(
        !sent
            .iter()
            .any(|s| s.ends_with(&format!(" {}", libc::SIGKILL))),
        "{sent:?}"
    );
    // a pgid number that a stranger group took after the leader was reaped: it has no process
    // of the first scan, so the group gets no KILL either
    let mut child = ended_child();
    let leader = child.id();
    let os = FakeOs::new(
        vec![tree(leader, "A"), vec![proc_row(9999, 1, leader, "B")]],
        true,
    );
    stop_group_with(&mut child, &|_| {}, &os, Duration::from_millis(100));
    let sent = os.sent();
    assert!(
        !sent
            .iter()
            .any(|s| s.ends_with(&format!(" {}", libc::SIGKILL))),
        "{sent:?}"
    );
}

/// While the leader is not reaped, its pid (the group id) is still ours, and a process whose
/// parent is the leader is its child: it gets the KILL, and so does the group, also when it
/// started after the TERM.
#[test]
fn a_child_of_a_leader_that_is_not_reaped_gets_the_kill_with_the_group() {
    // The leader waits for its input. `Child::wait` closes that input before it waits, so the
    // leader ends only at the final wait of the stop, after the decision: it is not reaped
    // during the grace on any host.
    let mut child = {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "read x"]);
        c.stdin(std::process::Stdio::piped());
        c.process_group(0);
        c.spawn().unwrap()
    };
    let leader = child.id();
    let os = FakeOs::new(
        vec![
            tree(leader, "Sat Oct 24 10:00:00 2026"),
            tree(leader, "Sat Oct 24 10:00:02 2026"),
        ],
        true,
    );
    stop_group_with(&mut child, &|_| {}, &os, Duration::from_millis(100));
    let sent = os.sent();
    assert!(
        sent.contains(&format!("group {}", libc::SIGKILL)),
        "{sent:?}"
    );
    assert!(
        sent.contains(&format!("pid 4242 {}", libc::SIGKILL)),
        "{sent:?}"
    );
}

/// [`stop_group_with`] with a wait that fails (the kernel reaped the leader, SIGCHLD ignored).
/// `tables` gives the first and the second scan for the pid of the leader. Returns what was
/// sent; the log must say why.
fn stop_after_a_failed_wait(tables: impl Fn(u32) -> (Vec<Proc>, Vec<Proc>)) -> Vec<String> {
    let mut child = ended_child();
    let (first, now) = tables(child.id());
    let os = FakeOs::new(vec![first, now], true);
    os.wait_fails.set(true);
    let log = RefCell::new(Vec::new());
    stop_group_with(
        &mut child,
        &|l| log.borrow_mut().push(l.to_string()),
        &os,
        Duration::from_millis(100),
    );
    let log = log.borrow();
    assert!(
        log.iter()
            .any(|l| l.starts_with("cannot wait for the wake command (")),
        "{log:?}"
    );
    os.sent()
}

/// A failed wait with a proven member still in the group: the group keeps its number while a
/// member lives, so the group gets the KILL (it reaches a member that joined later, 6000, too).
/// A proven process outside the group gets its own.
#[test]
fn after_a_failed_wait_a_group_with_a_proven_member_gets_the_kill() {
    let sent = stop_after_a_failed_wait(|leader| {
        let mut first = tree(leader, "Sat Oct 24 10:00:00 2026");
        first.push(proc_row(5000, leader, leader, "Sat Oct 24 10:00:01 2026"));
        let mut now = first.clone();
        now.push(proc_row(6000, leader, leader, "Sat Oct 24 10:05:00 2026"));
        (first, now)
    });
    assert!(
        sent.contains(&format!("group {}", libc::SIGKILL)),
        "{sent:?}"
    );
    assert!(
        sent.contains(&format!("pid 4242 {}", libc::SIGKILL)),
        "{sent:?}"
    );
    assert!(!sent.iter().any(|s| s.starts_with("pid 6000")), "{sent:?}");
}

/// A failed wait with no proven member in the group: the group number may belong to another
/// process now, so the group gets no KILL. Only the proven process gets one; a process that is
/// not proven (6000, another start time) gets none.
#[test]
fn after_a_failed_wait_a_group_without_a_proven_member_gets_no_kill() {
    let sent = stop_after_a_failed_wait(|leader| {
        let first = tree(leader, "Sat Oct 24 10:00:00 2026");
        let mut now = first.clone();
        now.push(proc_row(6000, leader, leader, "Sat Oct 24 10:05:00 2026"));
        (first, now)
    });
    assert!(
        !sent.contains(&format!("group {}", libc::SIGKILL)),
        "{sent:?}"
    );
    assert!(
        sent.contains(&format!("pid 4242 {}", libc::SIGKILL)),
        "{sent:?}"
    );
    assert!(!sent.iter().any(|s| s.starts_with("pid 6000")), "{sent:?}");
}

#[test]
fn the_snapshot_keeps_the_start_time_and_a_short_row_has_none() {
    let t = procs_of("  10     1    10 Sat Oct 24 10:00:00 2026\n11 10\nx y\n");
    assert_eq!(t.len(), 2);
    assert_eq!((t[0].pid, t[0].ppid, t[0].pgid), (10, 1, 10));
    assert_eq!(t[0].started, "Sat Oct 24 10:00:00 2026");
    assert_eq!((t[1].pgid, t[1].started.as_str()), (0, ""));
    // a row without a start time is never "the same process"
    assert!(same_processes(&t[1..], &t[1..]).is_empty());
    assert_eq!(same_processes(&t[..1], &t[..1]), [10]);
}

/// The descendants of `root` in a snapshot of `ps -axo pid=,ppid=` (lines `<pid> <ppid>`), the
/// children first as the snapshot lists them. `root` itself is not in the result.
fn descendants(snapshot: &str, root: u32) -> Vec<u32> {
    descendant_procs(&procs_of(snapshot), root)
        .into_iter()
        .map(|p| p.pid)
        .collect()
}

#[test]
fn descendants_come_from_a_ps_snapshot() {
    let ps = "  1     0\n 10     1\n 11    10\n 12    11\n 13    10\n 20     1\n 21    20\n junk\n";
    let mut d = descendants(ps, 10);
    d.sort_unstable();
    assert_eq!(d, [11, 12, 13]);
    assert!(descendants(ps, 12).is_empty());
    assert!(descendants("", 10).is_empty());
    // a loop in the table ends
    assert_eq!(descendants("5 6\n6 5\n", 5), [6]);
}
