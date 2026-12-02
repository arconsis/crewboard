//! The events of a wake: the events file that the wake command reads, the receipts, the copy
//! that a failed wake keeps for the next one (`<events file>.unhandled`) and the check, after a
//! good wake, for events that needed an act and got none.
//!
//! No event is lost between the poll and the events file: the poll hands its events to
//! [`Keep`], which writes them to `<events file>.unhandled` before the cursor moves. A run that
//! ends before the events file is there (a signal, a failed `mine`, a failed write) leaves them
//! for the next wake.

use super::flow::Flow;
use crate::clock::format_ts;
use crate::wake::events::{self, MinePart, PollPart};
use crate::wake::receipts;
use crate::wake::results::{self, Pending};
use std::path::Path;

/// How the run goes on after the events file is made.
pub enum Prepared {
    /// Go on to the wake command (also when there is no events file).
    Ready,
    /// The run ends with this code (exit 4 of a call, a write that failed, a signal).
    End(u8),
}

/// The sink of the poll of the events file. A flush writes the kept events of earlier wakes and
/// the text of this poll to `<events file>.unhandled` (temp file, sync, rename). The poll stores
/// its cursor only after the flush, so from then on the events are on disk in a file that the
/// next wake reads first.
///
/// A flushed text is never taken back: a poll can fail after its cursor moved (the board took
/// the write and the answer was lost, or the state file could not be saved). The wake then
/// delivers the flushed text, and a later try of the poll adds its text to it; only a try that
/// gives the same text again adds nothing. The cost is an event that a later poll may give a
/// second time.
struct Keep<'a> {
    path: &'a Path,
    /// The kept events of earlier wakes: the content of `.unhandled` at the start of the run.
    kept: &'a str,
    /// The time of the poll, for the header of its block.
    ts: &'a str,
    /// What the current try of the poll wrote.
    events: Vec<u8>,
    /// The texts of the tries that reached `.unhandled`, each text once, in their order.
    tries: Vec<Vec<u8>>,
    /// Why a flush could not write `.unhandled`. The poll then fails before its cursor moves.
    error: Option<String>,
}

impl Keep<'_> {
    /// Everything that reached `.unhandled` in this run, or `None` when no try flushed.
    fn flushed(&self) -> Option<String> {
        (!self.tries.is_empty()).then(|| String::from_utf8_lossy(&self.tries.concat()).into_owned())
    }
}

impl std::io::Write for Keep<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.events.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.events.is_empty() {
            return Ok(());
        }
        let mut text = Vec::with_capacity(self.kept.len() + self.events.len() + 64);
        text.extend_from_slice(self.kept.as_bytes());
        if !self.kept.is_empty() && !self.kept.ends_with('\n') {
            text.push(b'\n');
        }
        text.extend_from_slice(events::poll_header(self.ts).as_bytes());
        let new = !self.tries.contains(&self.events);
        for t in &self.tries {
            text.extend_from_slice(t);
        }
        if new {
            text.extend_from_slice(&self.events);
        }
        match crate::fsutil::write_atomic(self.path, &text, crate::fsutil::Mode::Default) {
            Ok(()) => {
                if new {
                    self.tries.push(self.events.clone());
                }
                Ok(())
            }
            Err(e) => {
                self.error = Some(e.to_string());
                Err(e)
            }
        }
    }
}

/// The sink of a poll whose events are added to a file that already exists or may exist: the
/// events file of a running wake (the events hook) or `<events file>.unhandled` (the poll at the
/// time budget). A flush appends the block of the events (`render`; an empty block writes
/// nothing) and syncs it to disk. It appends and does not rename, so two hooks that poll at the
/// same time both keep their block, and a reader that holds the file open still sees it. The
/// poll stores its cursor only after the flush, so the events are on disk before the cursor
/// moves; a flush that fails sets `error` and fails the poll, and the events stay unread on the
/// board. A flush of the same events as the last one writes nothing; a retry of the poll gives a
/// new status line, so an event may still be in the file twice (as with `Keep`), never lost.
pub(crate) struct AppendKeep<'a> {
    path: &'a Path,
    render: &'a dyn Fn(&str) -> String,
    /// What the current try of the poll wrote.
    pub(crate) events: Vec<u8>,
    /// The events of the last flush that reached the file.
    written: Option<Vec<u8>>,
    /// Why a flush could not write the file.
    pub(crate) error: Option<String>,
}

impl<'a> AppendKeep<'a> {
    pub(crate) fn new(path: &'a Path, render: &'a dyn Fn(&str) -> String) -> Self {
        AppendKeep {
            path,
            render,
            events: Vec::new(),
            written: None,
            error: None,
        }
    }

    fn append(&self) -> std::io::Result<bool> {
        use std::io::Write;
        let block = (self.render)(&String::from_utf8_lossy(&self.events));
        if block.is_empty() {
            return Ok(false);
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path)?;
        f.write_all(block.as_bytes())?;
        f.sync_all()?;
        Ok(true)
    }
}

impl std::io::Write for AppendKeep<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.events.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.events.is_empty() || self.written.as_ref() == Some(&self.events) {
            return Ok(());
        }
        match self.append() {
            Ok(wrote) => {
                if wrote {
                    self.written = Some(self.events.clone());
                }
                Ok(())
            }
            Err(e) => {
                self.error = Some(e.to_string());
                Err(e)
            }
        }
    }
}

/// The start of the first line of kept events after a stop at the time budget.
const BUDGET_HEADER: &str = "The last wake hit the time budget.";

impl Flow<'_, '_> {
    /// The events file of the wake, with `--events-file`: the kept events, `poll` (which moves the
    /// cursor), the finished results and `mine`, written to `<file>.tmp` and renamed. Only after
    /// the rename are `<file>.unhandled` removed and the results marked as reported, so a failed
    /// write loses nothing. Then one receipt line per event in the log.
    pub(super) fn prepare_events(&mut self) -> Prepared {
        let Some(ev) = self.s.events_file.clone() else {
            return Prepared::Ready;
        };
        match self.write_events(&ev).and_then(|()| self.log_receipts(&ev)) {
            Ok(()) => Prepared::Ready,
            Err(code) => Prepared::End(code),
        }
    }

    /// Build and write the events file. `Err(code)` ends the run.
    fn write_events(&mut self, ev: &Path) -> Result<(), u8> {
        if let Some(parent) = ev.parent().filter(|p| !p.as_os_str().is_empty())
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            self.log
                .say(&format!("cannot make the dir of {}: {e}", ev.display()));
            return Err(4);
        }
        let kept_path = events::unhandled_path(ev);
        // a read error other than "not there" must not drop the only copy of the kept events
        let kept = match std::fs::read(&kept_path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                self.log.say(&format!(
                    "cannot read the kept events {}: {e}",
                    kept_path.display()
                ));
                return Err(4);
            }
        };
        let ts = format_ts(self.clock.now());
        let pending = results::pending(&self.s.paths.results, true);
        let (poll, mine) = self.ask_board(&kept_path, &kept, &ts)?;
        let lines: Vec<String> = pending.iter().map(results::event_line).collect();
        let text = events::compose(&kept, &ts, &poll, &lines, &mine);
        if let Err(e) =
            crate::fsutil::write_atomic(ev, text.as_bytes(), crate::fsutil::Mode::Default)
        {
            self.log.say(&format!(
                "cannot write the events file {}: {e}",
                ev.display()
            ));
            return Err(4);
        }
        if let Err(e) = std::fs::remove_file(&kept_path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            // the new file holds the kept events too; stop, so the next run does not wake in a loop
            self.log.say(&format!(
                "cannot remove {}: {e}; the events are in {}",
                kept_path.display(),
                ev.display()
            ));
            return Err(4);
        }
        self.mark_reported(&pending);
        Ok(())
    }

    /// The two board reads of the events file: `poll` and `mine`. The poll moves the cursor, and
    /// its events are in `kept_path` before that ([`Keep`]): when the run ends before the events
    /// file is written (a signal, a failed `mine`, a write error), the next wake gets them.
    fn ask_board(
        &mut self,
        kept_path: &Path,
        kept: &str,
        ts: &str,
    ) -> Result<(PollPart, MinePart), u8> {
        let mut keep = Keep {
            path: kept_path,
            kept,
            ts,
            events: Vec::new(),
            tries: Vec::new(),
            error: None,
        };
        let (rc, _) = self.call("poll", &mut |s, _| {
            keep.events.clear();
            keep.error = None;
            s.poll_events(&mut keep)
        });
        if let Some(code) = self.signalled() {
            return Err(code);
        }
        if let Some(e) = keep.error {
            // a fault of this host, not of the config or the token: no stop file
            self.log.say(&format!(
                "cannot keep the events in {}: {e}",
                kept_path.display()
            ));
            return Err(4);
        }
        let poll = match (rc.code, keep.flushed()) {
            (4, _) => return Err(self.fail("poll", &rc)),
            // The events are in `kept_path`. A try that failed after its flush may have moved
            // the cursor, so the wake delivers what was flushed, whatever the last try gave.
            (0, Some(text)) => PollPart::Events(text),
            (n, Some(text)) => {
                self.log.line(&format!(
                    "crewboard poll for the events file: the last try ended with exit {n}; the wake gets the events of an earlier try"
                ));
                PollPart::Events(text)
            }
            (0, None) => PollPart::Events(String::from_utf8_lossy(&keep.events).into_owned()),
            (1, None) => PollPart::NoEvents,
            (n, None) => {
                self.log.line(&format!(
                    "crewboard poll for the events file failed: exit {n}: {}",
                    rc.msg
                ));
                PollPart::Failed(n)
            }
        };
        let (rc, out) = self.call("mine", &mut |s, o| s.mine_text(o));
        if let Some(code) = self.signalled() {
            return Err(code);
        }
        let mine = match rc.code {
            0 | 1 => MinePart::Text(String::from_utf8_lossy(&out).into_owned()),
            4 => return Err(self.fail("mine", &rc)),
            n => MinePart::Failed(n),
        };
        Ok((poll, mine))
    }

    fn mark_reported(&self, pending: &[Pending]) {
        for p in pending {
            if let Err(e) = results::mark_seen(p) {
                self.log.line(&format!(
                    "cannot mark {} as reported: {e}",
                    p.file.display()
                ));
            }
        }
    }

    /// The receipts: one log line per event that the wake gets. No board read.
    fn log_receipts(&mut self, ev: &Path) -> Result<(), u8> {
        let (rc, out) = self.call("acted", &mut |s, o| s.acted_list(ev, o));
        if let Some(code) = self.signalled() {
            return Err(code);
        }
        if rc.code == 0 {
            for l in receipts::delivered_lines(&String::from_utf8_lossy(&out)) {
                self.log.line(&l);
            }
        } else {
            self.log.line(&format!(
                "event receipts not written: crewboard acted exit {}: {}",
                rc.code, rc.msg
            ));
        }
        Ok(())
    }

    /// A wake that failed keeps its events file for the next wake.
    pub(super) fn keep_events(&self) {
        self.keep_events_with(None);
    }

    /// [`Self::keep_events`], with a line of its own before the file. The events file of a wake
    /// that began with kept events holds the header of the earlier stop: that line is dropped, so
    /// the header is there once and first, then the kept events, then the poll.
    pub(super) fn keep_events_with(&self, first: Option<&str>) {
        let Some(ev) = &self.s.events_file else {
            return;
        };
        let Ok(text) = std::fs::read(ev) else {
            return;
        };
        // only what the next wake cannot read again: the kept block must not grow with each
        // failed wake
        let text = events::compact_kept(&String::from_utf8_lossy(&text));
        let text = with_budget_header(text.as_bytes(), first);
        let kept = events::unhandled_path(ev);
        let r = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&kept)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &text));
        if let Err(e) = r {
            self.log.line(&format!(
                "cannot keep the events in {}: {e}",
                kept.display()
            ));
        }
    }

    /// After a wake with exit 0: which events that need an act got none? Each goes to
    /// `<events file>.unhandled` once (the call appends them, behind a marker). `Err(code)` ends
    /// the run (exit 4 of the call, or a signal).
    pub(super) fn check_acted(&mut self, since: &str) -> Result<(), u8> {
        let Some(ev) = self.s.events_file.clone().filter(|e| e.is_file()) else {
            return Ok(());
        };
        let kept = events::unhandled_path(&ev);
        let (rc, out) = self.call("acted", &mut |s, o| s.acted_check(&ev, since, &kept, o));
        if let Some(code) = self.signalled() {
            return Err(code);
        }
        match rc.code {
            0 => {
                for m in receipts::misses(&String::from_utf8_lossy(&out)) {
                    self.log.line(&m.log_text());
                }
            }
            4 => return Err(self.fail("acted", &rc)),
            n => self.log.line(&format!(
                "event check failed: crewboard acted exit {n}: {}",
                rc.msg
            )),
        }
        Ok(())
    }
}

/// `text` with the header lines of earlier budget stops removed and `first` (when there is one)
/// put before it.
pub(super) fn with_budget_header(text: &[u8], first: Option<&str>) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 128);
    if let Some(line) = first {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    for l in text.split_inclusive(|b| *b == b'\n') {
        if !l.starts_with(BUDGET_HEADER.as_bytes()) {
            out.extend_from_slice(l);
        }
    }
    out
}

#[cfg(test)]
mod append_keep_tests {
    use super::AppendKeep;
    use std::io::Write;

    fn render(t: &str) -> String {
        if t.trim().is_empty() {
            String::new()
        } else {
            format!("== block:\n{t}")
        }
    }

    #[test]
    fn a_flush_adds_the_block_to_the_file_as_it_is_now_and_once_per_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ev.txt");
        std::fs::write(&path, "== Events:\n").unwrap();
        let mut k = AppendKeep::new(&path, &render);
        k.write_all(b"EVENT 1\n").unwrap();
        k.flush().unwrap();
        // a second flush of the same text (a retry that gives the same events) adds nothing
        k.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "== Events:\n== block:\nEVENT 1\n"
        );
        // another try with other events adds its block
        k.events.clear();
        k.write_all(b"EVENT 2\n").unwrap();
        k.flush().unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .ends_with("== block:\nEVENT 2\n")
        );
        // no file yet: the block is the file; an empty block writes nothing
        let fresh = dir.path().join("ev.txt.unhandled");
        let mut k = AppendKeep::new(&fresh, &render);
        k.write_all(b"\n").unwrap();
        k.flush().unwrap();
        assert!(!fresh.exists());
        k.events.clear();
        k.write_all(b"EVENT 3\n").unwrap();
        k.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(&fresh).unwrap(),
            "== block:\nEVENT 3\n"
        );
    }

    #[test]
    fn a_file_that_cannot_be_written_fails_the_flush_and_names_the_error() {
        let dir = tempfile::tempdir().unwrap();
        // a dir in place of the file: it cannot be opened to append
        let path = dir.path().join("ev.txt");
        std::fs::create_dir(&path).unwrap();
        let mut k = AppendKeep::new(&path, &render);
        k.write_all(b"EVENT 1\n").unwrap();
        assert!(k.flush().is_err());
        assert!(k.error.is_some());
    }
}

#[cfg(test)]
mod keep_tests {
    use super::Keep;
    use std::io::Write;

    fn keep<'a>(path: &'a std::path::Path, kept: &'a str) -> Keep<'a> {
        Keep {
            path,
            kept,
            ts: "2026-10-15T14:05:00Z",
            events: Vec::new(),
            tries: Vec::new(),
            error: None,
        }
    }

    const HEAD: &str = "REDELIVERED demo/app#4 question\n\
                        == Events (crewboard poll, 2026-10-15T14:05:00Z):\n";

    #[test]
    fn a_flush_writes_the_kept_events_and_the_poll_block() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ev.txt.unhandled");
        let mut k = keep(&path, "REDELIVERED demo/app#4 question");
        k.write_all(b"EVENT 1: assign #12\n").unwrap();
        k.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{HEAD}EVENT 1: assign #12\n")
        );
        assert_eq!(k.flushed().as_deref(), Some("EVENT 1: assign #12\n"));
    }

    #[test]
    fn a_second_try_with_the_same_text_adds_nothing_and_another_text_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ev.txt.unhandled");
        let mut k = keep(&path, "REDELIVERED demo/app#4 question");
        k.write_all(b"EVENT 1: assign #12\n").unwrap();
        k.flush().unwrap();
        // the cursor did not move: the next try gives the same text
        k.events.clear();
        k.write_all(b"EVENT 1: assign #12\n").unwrap();
        k.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{HEAD}EVENT 1: assign #12\n")
        );
        // the cursor moved although the try failed: the next try gives only a newer event
        k.events.clear();
        k.write_all(b"EVENT 2: info #12\n").unwrap();
        k.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{HEAD}EVENT 1: assign #12\nEVENT 2: info #12\n")
        );
        assert_eq!(
            k.flushed().as_deref(),
            Some("EVENT 1: assign #12\nEVENT 2: info #12\n")
        );
    }

    #[test]
    fn a_poll_that_wrote_nothing_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ev.txt.unhandled");
        let mut k = keep(&path, "");
        k.flush().unwrap();
        assert!(!path.exists());
        assert_eq!(k.flushed(), None);
    }

    #[test]
    fn a_flush_that_cannot_write_is_an_error_and_records_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no-such-dir").join("ev.txt.unhandled");
        let mut k = keep(&path, "");
        k.write_all(b"EVENT 1: assign #12\n").unwrap();
        assert!(k.flush().is_err());
        assert!(k.error.is_some());
        assert_eq!(k.flushed(), None);
    }
}
