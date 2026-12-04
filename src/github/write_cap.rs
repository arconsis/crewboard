//! The write cap of a wake (spec/agents#write-cap-per-wake).
//!
//! With `max_writes_per_wake: <N>` in AUTHORITY.md, the crewboard commands that a dev agent runs
//! inside ONE scheduled wake make at most about N board writes. The client counts every write
//! that a crewboard command sends (a REST call that is not a GET, a GraphQL mutation): signed
//! comments, new issues, labels, field and Status moves. A read never counts. The plain `gh`
//! and `git` calls of the model (for example `gh pr create`, `git push`) do not go through
//! crewboard and are outside the cap.
//!
//! - The wake gives its model the count file `<state dir>/wake-writes` as
//!   `$CREWBOARD_WAKE_WRITES` and empties the file before it starts the model, so each wake
//!   starts at 0. A `--tick` unit (the headless coordinator) gets no count file: it keeps its own
//!   daily caps. Outside a wake (no `$CREWBOARD_WAKE`) nothing is counted. When the wake cannot
//!   empty the file, it passes `!<reason>` instead of a path, and every counted write of that
//!   wake is refused ([`WakeWrites::Broken`]).
//! - The file holds one line per write. Lines are appended, so two commands of one wake count
//!   into the same file.
//! - A command is checked before its first write: its first counted write, or the write of the
//!   agent's own `State` ([`WriteCap::admit`]). At the cap it is refused (`wake-write-cap`)
//!   before anything is sent. A command that got past that check finishes its writes, so a
//!   command is never cut in half; the count can pass the cap by the rest of that one command.
//! - The one escape: ONE `ask` per wake on a ticket assigned to the agent
//!   ([`WriteCap::open_escape`]). At the cap it goes out and leaves a marker line `escape ...` in
//!   the count file; a second `ask` at the cap is refused. Its writes still count.
//! - The writes of the agent's own heartbeat, cursor and `Doing`, and the duties of a `poll` or
//!   `watch` cycle (owner commands, the leave of a draining agent, notes to the owner) are not
//!   work of the model: they run under [`uncounted`] and are neither counted nor refused.
//!
//! Like the scope of a wake child, the cap is a guardrail against a model that loops, not a
//! boundary: a model with a full shell can clear the variable.

use super::BackendError;
use crate::base::Refusal;
use crate::base::ids;
use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The variable that names the count file of the wake. Only the wake sets it for its model.
pub const WAKE_WRITES_ENV: &str = "CREWBOARD_WAKE_WRITES";

/// The name of the count file in the state dir of the agent.
pub const WAKE_WRITES_FILE: &str = "wake-writes";

/// The first character of a value of [`WAKE_WRITES_ENV`] that is no path: the wake could not
/// empty the count file, and the rest of the value says why.
pub const BROKEN_MARK: char = '!';

/// The start of the marker line of the escape in the count file.
const ESCAPE_LINE: &str = "escape ";

/// What the environment says about the count of this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeWrites {
    /// Not a child of a wake: nothing is counted.
    NotInWake,
    /// A child of a wake without a count file.
    NoFile,
    /// The count file of the wake.
    File(PathBuf),
    /// The wake could not empty the count file; the reason.
    Broken(String),
}

/// The count of this process, from `$CREWBOARD_WAKE` and `$CREWBOARD_WAKE_WRITES`. A unit test
/// never is a wake child.
pub fn wake_writes() -> WakeWrites {
    if cfg!(test) {
        return WakeWrites::NotInWake;
    }
    wake_writes_of(
        std::env::var_os("CREWBOARD_WAKE"),
        std::env::var_os(WAKE_WRITES_ENV),
    )
}

/// [`wake_writes`] for the two values of the environment. Pure.
fn wake_writes_of(
    wake: Option<std::ffi::OsString>,
    file: Option<std::ffi::OsString>,
) -> WakeWrites {
    if !wake.is_some_and(|v| !v.is_empty()) {
        return WakeWrites::NotInWake;
    }
    let Some(file) = file.filter(|v| !v.is_empty()) else {
        return WakeWrites::NoFile;
    };
    match file.to_string_lossy().strip_prefix(BROKEN_MARK) {
        Some(why) => WakeWrites::Broken(why.to_string()),
        None => WakeWrites::File(PathBuf::from(file)),
    }
}

/// Can the count file take a line? It must exist (the wake makes it) and be writable. The
/// error is the reason for the line `write cap off: <reason>`.
pub fn check_file(file: &Path) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .append(true)
        .open(file)
        .map(|_| ())
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("the count file {} is missing", file.display())
            } else {
                format!("the count file {} cannot be written: {e}", file.display())
            }
        })
}

thread_local! {
    /// The depth of [`uncounted`] calls on this thread.
    static UNCOUNTED: Cell<u32> = const { Cell::new(0) };
}

/// Run `f` with the write cap off on this thread: the bookkeeping writes of the agent's own
/// item (heartbeat, cursor, `Doing`).
pub fn uncounted<T>(f: impl FnOnce() -> T) -> T {
    struct Depth;
    impl Drop for Depth {
        fn drop(&mut self) {
            UNCOUNTED.with(|c| c.set(c.get().saturating_sub(1)));
        }
    }
    UNCOUNTED.with(|c| c.set(c.get() + 1));
    let _depth = Depth;
    f()
}

fn is_uncounted() -> bool {
    UNCOUNTED.with(|c| c.get() > 0)
}

/// Where the count of this process is.
#[derive(Debug)]
enum Source {
    File(PathBuf),
    /// The wake could not empty the count file: every counted write is refused, but the escape.
    Broken(String),
}

/// The write cap of this process: the count file of the wake and `max_writes_per_wake`.
#[derive(Debug)]
pub struct WriteCap {
    source: Source,
    cap: u32,
    /// A write of this command got past the check; the rest of the command finishes.
    admitted: AtomicBool,
    /// This command is the escape: `ask` on a ticket assigned to the agent.
    escape: AtomicBool,
}

/// What the check says about the next write. Pure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Below the cap, or the command is admitted already.
    Write,
    /// At the cap: the one escape of the wake goes out.
    Escape,
    /// At the cap.
    Refuse,
}

/// The check for `count` writes of this wake and whether the escape of the wake is `used`.
fn check(count: u64, cap: u32, admitted: bool, escape: bool, used: bool) -> Check {
    if admitted || count < u64::from(cap) {
        Check::Write
    } else if escape && !used {
        Check::Escape
    } else {
        Check::Refuse
    }
}

/// What the refusal says about the escape.
const ESCAPE_WORDS: &str = "One write still goes out, once per wake: a question to the owner on a ticket assigned to you, `crewboard ask <n> --body '<what you need>'`. It moves an In Progress ticket to Blocked; on a ticket in another status the question goes out and the status stays";

/// The refusal at the cap.
fn refusal(count: u64, cap: u32, used: bool) -> Refusal {
    let next = if used {
        "The one question of this wake to the owner is used already: end the wake"
    } else {
        ESCAPE_WORDS
    };
    Refusal::new(
        ids::WAKE_WRITE_CAP,
        format!(
            "this wake made {count} board writes, and max_writes_per_wake of AUTHORITY.md is {cap}. Nothing was written. Stop the work of this wake. {next}. The next wake starts at 0"
        ),
    )
}

/// The refusal of a wake that could not empty its count file.
fn broken_refusal(why: &str) -> Refusal {
    Refusal::new(
        ids::WAKE_WRITE_CAP,
        format!(
            "the wake could not empty its write count ({why}), so the board writes of this wake are refused (max_writes_per_wake of AUTHORITY.md). Nothing was written. Stop the work of this wake. {ESCAPE_WORDS}. Tell the owner about the count file"
        ),
    )
}

/// The writes in the count file (its lines but the escape marker) and whether the escape of
/// the wake is used. A missing file is 0 and no escape.
fn read_count(file: &Path) -> std::io::Result<(u64, bool)> {
    match std::fs::read_to_string(file) {
        Ok(t) => {
            let used = t.lines().any(|l| l.starts_with(ESCAPE_LINE));
            let count = t.lines().filter(|l| !l.starts_with(ESCAPE_LINE)).count() as u64;
            Ok((count, used))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((0, false)),
        Err(e) => Err(e),
    }
}

/// Append one line. One `write` call in append mode, so two processes do not mix their lines.
fn append(file: &Path, line: &str) -> std::io::Result<()> {
    let one = format!("{}\n", line.replace('\n', " "));
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(one.as_bytes())
}

impl WriteCap {
    /// The cap with the count file `file`.
    pub fn new(file: PathBuf, cap: u32) -> WriteCap {
        WriteCap::with(Source::File(file), cap)
    }

    /// The cap of a wake that could not empty its count file (`why`): every counted write is
    /// refused, but the escape.
    pub fn broken(why: String, cap: u32) -> WriteCap {
        WriteCap::with(Source::Broken(why), cap)
    }

    fn with(source: Source, cap: u32) -> WriteCap {
        WriteCap {
            source,
            cap,
            admitted: AtomicBool::new(false),
            escape: AtomicBool::new(false),
        }
    }

    /// This command is the escape of the cap: `ask` on a ticket assigned to the agent.
    pub fn open_escape(&self) {
        self.escape.store(true, Ordering::SeqCst);
    }

    /// The refusal for a count file that cannot be read or written.
    fn cannot(file: &Path, e: &std::io::Error) -> BackendError {
        BackendError::Refused(Refusal::new(
            ids::WAKE_WRITE_CAP,
            format!(
                "the write count of this wake cannot be kept in {}: {e}. Nothing was written",
                file.display()
            ),
        ))
    }

    /// Check the command before its first write: refused at the cap, unless the command is the
    /// escape of the wake (its marker line goes into the count file). After a pass the rest of
    /// the command is admitted. Counts nothing.
    pub fn admit(&self) -> Result<(), BackendError> {
        if is_uncounted() || self.admitted.load(Ordering::SeqCst) {
            return Ok(());
        }
        let escape = self.escape.load(Ordering::SeqCst);
        match &self.source {
            Source::Broken(why) => {
                if !escape {
                    return Err(BackendError::Refused(broken_refusal(why)));
                }
            }
            Source::File(f) => {
                let (count, used) = read_count(f).map_err(|e| WriteCap::cannot(f, &e))?;
                match check(count, self.cap, false, escape, used) {
                    Check::Write => {}
                    Check::Escape => {
                        append(
                            f,
                            &format!("{ESCAPE_LINE}{} ask", crate::clock::now_epoch()),
                        )
                        .map_err(|e| WriteCap::cannot(f, &e))?;
                    }
                    Check::Refuse => {
                        return Err(BackendError::Refused(refusal(count, self.cap, used)));
                    }
                }
            }
        }
        self.admitted.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Check and count one write before it is sent. `what` names it for the count file. A
    /// bookkeeping write ([`uncounted`]) is neither checked nor counted.
    pub(super) fn before_write(&self, what: &str) -> Result<(), BackendError> {
        if is_uncounted() {
            return Ok(());
        }
        self.admit()?;
        match &self.source {
            Source::File(f) => append(f, &format!("{} {what}", crate::clock::now_epoch()))
                .map_err(|e| WriteCap::cannot(f, &e)),
            Source::Broken(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn lines(f: &Path) -> Vec<String> {
        std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn only_a_wake_child_with_a_count_file_counts() {
        let s = |v: &str| Some(OsString::from(v));
        assert_eq!(
            wake_writes_of(s("1"), s("/state/wake-writes")),
            WakeWrites::File(PathBuf::from("/state/wake-writes"))
        );
        assert_eq!(
            wake_writes_of(None, s("/state/wake-writes")),
            WakeWrites::NotInWake
        );
        assert_eq!(
            wake_writes_of(s(""), s("/state/wake-writes")),
            WakeWrites::NotInWake
        );
        assert_eq!(wake_writes_of(s("1"), None), WakeWrites::NoFile);
        assert_eq!(wake_writes_of(s("1"), s("")), WakeWrites::NoFile);
        assert_eq!(
            wake_writes_of(s("1"), s("!permission denied")),
            WakeWrites::Broken("permission denied".into())
        );
        // a unit test never is a wake child
        assert_eq!(wake_writes(), WakeWrites::NotInWake);
    }

    #[test]
    fn the_check_admits_below_the_cap_and_one_escape_per_wake() {
        assert_eq!(check(0, 1, false, false, false), Check::Write);
        assert_eq!(check(2, 3, false, false, false), Check::Write);
        assert_eq!(check(3, 3, false, false, false), Check::Refuse);
        // a command that started its writes finishes them
        assert_eq!(check(9, 3, true, false, false), Check::Write);
        // the escape goes out once per wake
        assert_eq!(check(9, 3, false, true, false), Check::Escape);
        assert_eq!(check(9, 3, false, true, true), Check::Refuse);
        // below the cap an ask is an ordinary write and uses no escape
        assert_eq!(check(1, 3, false, true, false), Check::Write);
    }

    #[test]
    fn the_counter_counts_lines_but_the_escape_marker() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(WAKE_WRITES_FILE);
        assert_eq!(read_count(&f).unwrap(), (0, false));
        append(&f, "1 POST repos/o/r/issues/5/comments").unwrap();
        append(&f, "2 graphql updateProjectV2ItemFieldValue\nsecond line").unwrap();
        assert_eq!(read_count(&f).unwrap(), (2, false));
        append(&f, "escape 3 ask").unwrap();
        assert_eq!(read_count(&f).unwrap(), (2, true));
    }

    #[test]
    fn a_write_at_the_cap_is_refused_and_the_escape_goes_out_once() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(WAKE_WRITES_FILE);
        let first = WriteCap::new(f.clone(), 2);
        first.before_write("POST a").unwrap();
        first.before_write("POST b").unwrap();
        // the same command goes on past the cap
        first.before_write("POST c").unwrap();
        assert_eq!(read_count(&f).unwrap(), (3, false));
        // the next command is refused before its first write
        let next = WriteCap::new(f.clone(), 2);
        let Err(BackendError::Refused(r)) = next.before_write("POST d") else {
            panic!("the write at the cap is refused");
        };
        assert_eq!(r.rule, "wake-write-cap");
        assert!(r.message.contains("made 3 board writes"), "{}", r.message);
        assert!(r.message.contains("max_writes_per_wake"), "{}", r.message);
        assert!(r.message.contains("once per wake"), "{}", r.message);
        assert!(r.message.contains("crewboard ask"), "{}", r.message);
        assert_eq!(read_count(&f).unwrap(), (3, false));
        // the escape goes out, counts, and leaves its marker
        next.open_escape();
        next.before_write("POST e").unwrap();
        assert_eq!(read_count(&f).unwrap(), (4, true));
        // a second escape command in the same wake is refused
        let again = WriteCap::new(f.clone(), 2);
        again.open_escape();
        let Err(BackendError::Refused(r)) = again.before_write("POST f") else {
            panic!("the second escape is refused");
        };
        assert!(r.message.contains("used already"), "{}", r.message);
        assert_eq!(read_count(&f).unwrap(), (4, true));
    }

    #[test]
    fn admit_checks_before_a_bookkeeping_write_and_counts_nothing() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(WAKE_WRITES_FILE);
        append(&f, "1 POST a").unwrap();
        let cap = WriteCap::new(f.clone(), 1);
        assert!(cap.admit().is_err());
        assert_eq!(lines(&f).len(), 1);
        let below = WriteCap::new(f.clone(), 5);
        below.admit().unwrap();
        assert_eq!(lines(&f).len(), 1, "admit counts nothing");
    }

    #[test]
    fn a_write_of_the_own_item_is_neither_counted_nor_refused() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(WAKE_WRITES_FILE);
        let cap = WriteCap::new(f.clone(), 1);
        cap.before_write("POST a").unwrap();
        let fresh = WriteCap::new(f.clone(), 1);
        uncounted(|| fresh.before_write("graphql heartbeat")).unwrap();
        assert_eq!(read_count(&f).unwrap(), (1, false));
        // the depth ends with the call
        assert!(fresh.before_write("POST b").is_err());
    }

    #[test]
    fn a_broken_count_refuses_every_write_but_the_escape() {
        let cap = WriteCap::broken("permission denied".into(), 40);
        let Err(BackendError::Refused(r)) = cap.before_write("POST a") else {
            panic!("a broken count refuses");
        };
        assert!(r.message.contains("permission denied"), "{}", r.message);
        assert!(r.message.contains("are refused"), "{}", r.message);
        let esc = WriteCap::broken("permission denied".into(), 40);
        esc.open_escape();
        esc.before_write("POST b").unwrap();
    }

    #[test]
    fn the_count_file_must_exist_and_be_writable() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(WAKE_WRITES_FILE);
        assert!(check_file(&f).unwrap_err().contains("is missing"));
        std::fs::write(&f, "").unwrap();
        check_file(&f).unwrap();
    }
}
