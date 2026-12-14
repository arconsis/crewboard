//! The wake command at run time: build it, start it in its own process group with its output in
//! the log, and watch it until it ends, until the time budget ends it, or until a signal stops
//! it. A heartbeat thread keeps the board told while it runs.

use super::flow::{Flow, Reason};
use super::heartbeat;
use super::job as wake_job;
use super::procs::stop_group;
use crate::wake::steps::code_of;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// How the wake command ended.
pub enum Ended {
    Exit(u8),
    /// The time budget ended it; the command is stopped.
    Budget,
    /// A signal stopped the run (the exit code); the command is stopped first.
    Signal(u8),
}

/// A wake command that runs.
struct Started {
    child: Child,
    /// Where the output of the command starts in the log.
    output_from: Option<u64>,
    /// The standard output of a runtime whose result is JSON.
    capture: Option<std::fs::File>,
    /// The dir of this wake for the usage file of the Copilot CLI.
    usage_dir: Option<std::path::PathBuf>,
}

/// The longest wait for the help text of a runtime.
const HELP_LIMIT: Duration = Duration::from_secs(10);

/// Does the help text of a runtime (`<bin> --help`, standard output) name `option`? `false` for
/// every fault: the command does not start, gives no text within `limit`, or does not name it.
/// The command is stopped when the answer is there.
fn help_names(mut help: Command, option: &str, limit: Duration) -> bool {
    use std::io::Read;
    help.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = crate::spawn::spawn_retrying(&mut help) else {
        return false;
    };
    let out = child.stdout.take();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(o) = out {
            // a help text is small: 1 MB is the most that is read
            o.take(1 << 20).read_to_end(&mut text).ok(); // a cut text is a text without the option
        }
        tx.send(text).ok(); // the receiver may be gone after the limit
    });
    let text = rx.recv_timeout(limit).unwrap_or_default();
    child.kill().ok(); // it may have ended
    child.wait().ok(); // reaped, or not ours any more
    String::from_utf8_lossy(&text)
        .split(|c: char| c.is_whitespace() || c == ',' || c == '=')
        .any(|w| w == option)
}

impl Flow<'_, '_> {
    /// The command of the wake, not started: the words of the agent in its work dir, or
    /// `sh -c CMD`. The settings of the env file come first; what the wake itself sets comes after
    /// them, so a key of the env file cannot replace the reason, the events file, the `gh` shim
    /// or the grant for `lock run`.
    pub(super) fn wake_child(
        &self,
        cmd: &str,
        reason: Reason,
        env_file: Option<&crate::agent_env::AgentEnv>,
    ) -> Command {
        self.wake_child_first(cmd, reason, env_file, &[])
    }

    /// [`Self::wake_child`] with the words `first` before the other words of the agent (an
    /// option that the wake adds at the start of one wake).
    fn wake_child_first(
        &self,
        cmd: &str,
        reason: Reason,
        env_file: Option<&crate::agent_env::AgentEnv>,
        first: &[String],
    ) -> Command {
        let mut c = match &self.s.direct {
            Some(d) => {
                let mut c = Command::new(wake_job::program(&d.argv[0], d.path.as_deref()));
                c.args(first).args(&d.argv[1..]).current_dir(&d.cwd);
                c
            }
            None => {
                let mut c = Command::new("sh");
                c.arg("-c").arg(cmd);
                c
            }
        };
        if let Some(env) = env_file {
            env.apply_to_wake(&mut c);
        }
        c.env("CREWBOARD_WAKE_REASON", reason.name())
            .env("CREWBOARD_RESULTS_DIR", &self.s.paths.results);
        if let Some(ev) = &self.s.events_file {
            c.env("CREWBOARD_EVENTS_FILE", ev);
        }
        if let Some(d) = &self.s.config_dir {
            c.env("CREWBOARD_CONFIG_DIR", d);
        }
        // the write cap counts the model wake of a dev agent; the model of a `--tick` unit (the
        // headless coordinator) keeps its own daily caps and gets no count file, also not from
        // the env file
        if self.s.tick {
            c.env_remove(crate::ctx::WAKE_WRITES_ENV);
        } else {
            c.env(crate::ctx::WAKE_WRITES_ENV, &self.s.paths.wake_writes);
        }
        if let Some(d) = &self.s.direct {
            c.envs(d.env.iter().map(|(k, v)| (k, v)));
        }
        c
    }

    /// The wake command of the agent (its words, in its work dir), or `sh -c CMD`, in its own
    /// process group, its output appended to the log, no input. Its environment: the reason, the
    /// results dir, the events file, the config dir, what the agent options add (the `gh` shim,
    /// the grant for `lock run`) and the settings of the env file.
    pub(super) fn run_wake_command(&self, cmd: &str, reason: Reason) -> Ended {
        self.run_wake_command_with(cmd, reason, crate::agent_env::current(), &|k| {
            std::env::var_os(k)
        })
    }

    /// [`Self::run_wake_command`] with the env file and the environment of this process given
    /// (`inherited`: the value of a variable that the child inherits when the command does not set
    /// it). A test passes its own.
    pub(super) fn run_wake_command_with(
        &self,
        cmd: &str,
        reason: Reason,
        env_file: Option<&crate::agent_env::AgentEnv>,
        inherited: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Ended {
        let mut started = match self.spawn_wake(cmd, reason, env_file, inherited) {
            Ok(c) => c,
            Err(e) => {
                self.log
                    .line(&format!("cannot start the wake command: {e}"));
                return Ended::Exit(127);
            }
        };
        let ended = self.watch(&mut started.child);
        let stdout = started.capture.and_then(|f| self.log_captured(f));
        let usage = started.usage_dir.and_then(|d| {
            let text = super::model_ran::read_runtime_file(&d.join(super::model_ran::USAGE_FILE));
            crate::base::ignore::best_effort_cleanup(std::fs::remove_dir_all(&d));
            text
        });
        // the runtime names the model that it ran
        self.note_model_ran(started.output_from, stdout.as_deref(), usage);
        ended
    }

    /// The dir for the usage file of one Copilot CLI wake, or `None` when the wake adds no
    /// usage file option: the unit is not one of the Copilot CLI, `--runtime-flags` has the
    /// option, the help of the installed CLI does not name the option (a CLI before 1.0.80
    /// refuses an option that it does not know, and a wake must not fail for it), or the dir
    /// cannot be made.
    ///
    /// The dir is new for each wake, for the user only, in the temp dir: outside the work dir,
    /// the state dir and every `--add-dir`, and the wake command has `--disallow-temp-dir`. So
    /// the model of an earlier wake cannot put a link at the place of the file, and the tools
    /// of this run have no access there. The Copilot CLI ends with exit 1 when it cannot write
    /// the file, so the dir must be one that the user can write: the temp dir is.
    fn copilot_usage_dir(
        &self,
        env_file: Option<&crate::agent_env::AgentEnv>,
    ) -> Option<std::path::PathBuf> {
        use super::adapters::COPILOT_USAGE_OPTION;
        let d = self.s.direct.as_ref().filter(|d| d.usage_file)?;
        let mut help = Command::new(wake_job::program(&d.argv[0], d.path.as_deref()));
        help.arg("--help").current_dir(&d.cwd);
        if let Some(env) = env_file {
            env.apply_to_wake(&mut help);
        }
        help.envs(d.env.iter().map(|(k, v)| (k, v)));
        if !help_names(help, COPILOT_USAGE_OPTION, HELP_LIMIT) {
            self.log.line(&format!(
                "the help of the copilot CLI does not name {COPILOT_USAGE_OPTION} (a CLI before 1.0.80, or no answer in {} s): this wake runs without it, and the model is not reported",
                HELP_LIMIT.as_secs()
            ));
            return None;
        }
        let dir = std::env::temp_dir().join(format!(
            "crewboard-usage-{}-{}-{}",
            std::process::id(),
            crate::clock::now_epoch(),
            crate::clock::now_nanos()
        ));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        // not recursive: a name that exists (a dir or a link of another user) is an error
        match b.create(&dir) {
            Ok(()) => Some(dir),
            Err(e) => {
                self.log.line(&format!(
                    "cannot make a dir for the usage file of the copilot CLI ({e}): this wake runs without {COPILOT_USAGE_OPTION}, and the model is not reported"
                ));
                None
            }
        }
    }

    /// A file of the state dir for the standard output of a runtime whose result is JSON (see
    /// `model_ran`), open to read and write. An old file or link of this name goes first, and
    /// the new file is made, never opened: the state dir is a dir that the model of a wake can
    /// write, and a link there must not send the output to another file. The file has no name
    /// any more when this returns: only the wake and the runtime hold it.
    fn capture_file(&self) -> std::io::Result<std::fs::File> {
        let path = self.s.paths.dir.join(super::model_ran::OUTPUT_FILE);
        if std::fs::symlink_metadata(&path).is_ok() {
            std::fs::remove_file(&path)?;
        }
        let mut o = std::fs::OpenOptions::new();
        o.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let f = o.open(&path)?;
        std::fs::remove_file(&path)?;
        Ok(f)
    }

    /// Move the captured standard output of the runtime to the log: the text of a JSON result
    /// (what the runtime prints without the JSON mode), else the output as it is. Returns the
    /// output when it is small enough to parse.
    fn log_captured(&self, mut f: std::fs::File) -> Option<String> {
        use super::model_ran::{MAX_PARSED_BYTES, claude_result, readable};
        use std::io::{Read, Seek, SeekFrom, Write};
        let asked = self.s.direct.as_ref().and_then(|d| d.model.as_deref());
        let mut log = super::state::open_log(&self.s.paths.log).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(0)).ok()?;
        if len > MAX_PARSED_BYTES {
            // too large to parse: the log gets it as it is
            std::io::copy(&mut f, &mut log).ok()?;
            return None;
        }
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).ok()?;
        let Ok(text) = String::from_utf8(buf) else {
            // not text: the log gets the bytes as they are
            let bytes = f
                .seek(SeekFrom::Start(0))
                .and_then(|_| std::io::copy(&mut f, &mut log));
            bytes.ok()?;
            return None;
        };
        let result = claude_result(&text, asked);
        log.write_all(readable(&text, result.as_ref()).as_bytes())
            .ok()?;
        Some(text)
    }

    /// Each model wake of a dev agent starts its write count at 0: empty the count file. `None`
    /// when it is empty (or for a `--tick` unit, which has no count); else the reason why it
    /// could not be emptied. The model then gets `!<reason>` instead of the path, and every
    /// counted write of the wake is refused (spec/agents#write-cap-per-wake).
    pub(super) fn reset_write_count(&self) -> Option<String> {
        if self.s.tick {
            return None;
        }
        let e = std::fs::write(&self.s.paths.wake_writes, "").err()?;
        let why = format!("cannot empty {}: {e}", self.s.paths.wake_writes.display());
        self.log.line(&format!(
            "the write count of this wake is not reset ({why}): with max_writes_per_wake in AUTHORITY.md, every board write of a crewboard command in this wake is refused, but one ask on an own ticket"
        ));
        Some(why)
    }

    /// Does the wake start the Copilot CLI: `--runtime copilot`, or a `--wake-cmd` whose first
    /// word is `copilot` (a name or a path)? A `--wake-cmd` that starts it later in a shell line
    /// is not seen.
    pub(in crate::wake) fn starts_copilot(&self, cmd: &str) -> bool {
        use crate::base::runtime::Runtime;
        let copilot = Runtime::Copilot.name();
        match &self.s.direct {
            Some(d) => d.runtime == Runtime::Copilot,
            None => super::words::split(cmd)
                .ok()
                .and_then(|w| w.into_iter().next())
                .is_some_and(|w| w.rsplit('/').next() == Some(copilot)),
        }
    }

    fn spawn_wake(
        &self,
        cmd: &str,
        reason: Reason,
        env_file: Option<&crate::agent_env::AgentEnv>,
        inherited: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    ) -> std::io::Result<Started> {
        // the Copilot CLI takes GH_TOKEN as its model login when it has no login of its own:
        // the board token must not become it without a word
        if self.starts_copilot(cmd)
            && let Some(why) = super::adapters::copilot_login_conflict(
                &self.wake_child(cmd, reason, env_file),
                inherited,
            )
        {
            return Err(std::io::Error::other(why));
        }
        // the usage file of the Copilot CLI names the model that ran
        let usage_dir = self.copilot_usage_dir(env_file);
        let first: Vec<String> = usage_dir
            .iter()
            .flat_map(|d| {
                [
                    super::adapters::COPILOT_USAGE_OPTION.to_string(),
                    d.join(super::model_ran::USAGE_FILE)
                        .to_string_lossy()
                        .into_owned(),
                ]
            })
            .collect();
        let mut c = self.wake_child_first(cmd, reason, env_file, &first);
        let broken = self.reset_write_count();
        if let Some(why) = broken {
            c.env(
                crate::ctx::WAKE_WRITES_ENV,
                format!("{}{why}", crate::ctx::BROKEN_MARK),
            );
        }
        c.stdin(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }
        // a JSON result goes to a file first: the log gets its text when the command ended
        let capture = match self.s.direct.as_ref().filter(|d| d.result_json) {
            Some(_) => match self.capture_file().and_then(|f| Ok((f.try_clone()?, f))) {
                Ok(pair) => Some(pair),
                Err(e) => {
                    self.log.line(&format!(
                        "cannot keep the output of the runtime in the state dir ({e}): the log gets the JSON result as it is"
                    ));
                    None
                }
            },
            None => None,
        };
        let open = || super::state::open_log(&self.s.paths.log);
        let capture = match (open(), open(), capture) {
            (Ok(_), Ok(e), Some((child_end, ours))) => {
                c.stdout(child_end).stderr(e);
                Some(ours)
            }
            (Ok(o), Ok(e), None) => {
                c.stdout(o).stderr(e);
                None
            }
            _ => {
                c.stdout(Stdio::null()).stderr(Stdio::null());
                None
            }
        };
        // the output of the command starts at the end of the log: no line of this run comes
        // between here and the start
        let output_from = super::model_ran::log_end(&self.s.paths.log);
        match crate::spawn::spawn_retrying(&mut c) {
            Ok(child) => Ok(Started {
                child,
                output_from,
                capture,
                usage_dir,
            }),
            Err(e) => {
                if let Some(d) = usage_dir {
                    crate::base::ignore::best_effort_cleanup(std::fs::remove_dir_all(&d));
                }
                Err(e)
            }
        }
    }

    /// Wait for the child, with the heartbeat ticker beside it. The budget is real elapsed time
    /// of a real process (`Instant`, not the wall clock of the [`Clock`](crate::clock::Clock)
    /// seam): a jump of the wall clock must not stop a wake, and the check polls every 50 ms.
    #[allow(
        clippy::disallowed_methods,
        reason = "real elapsed time of a child process"
    )]
    fn watch(&self, child: &mut Child) -> Ended {
        let note = |m: &str| self.log.line(m);
        let started = std::time::Instant::now();
        let budget = (self.s.max_wake.secs > 0).then(|| Duration::from_secs(self.s.max_wake.secs));
        let every = Duration::from_secs(self.s.heartbeat_every);
        // The model wake of a coordinator (`--tick --runtime`) writes no heartbeat: the
        // heartbeat of the coordinator item says that the interactive coordinator is there, and
        // the tick tells the owner when it is late.
        let beat = (self.s.heartbeat_every > 0 && !self.s.tick)
            .then_some(self.heartbeat_steps)
            .flatten();
        let (ctl, stop_rx, report_tx) = heartbeat::Control::new();
        // the ticker keeps the heartbeat fresh while a long wake runs; it stops with the wake
        std::thread::scope(|sc| {
            let ticker = beat.map(|make| {
                sc.spawn(move || {
                    let mut steps = make();
                    heartbeat::run(
                        &mut || heartbeat::wait_on(&stop_rx, every),
                        &mut *steps,
                        &mut |m| {
                            // the wake has ended when nobody reads any more
                            report_tx.send(m).ok(); // the receiver may be gone
                        },
                    );
                })
            });
            let end = loop {
                for m in ctl.reports.try_iter() {
                    self.log.line(&m);
                }
                match child.try_wait() {
                    Ok(Some(st)) => break Ended::Exit(code_of(st)),
                    Ok(None) => {}
                    Err(e) => {
                        self.log
                            .line(&format!("cannot wait for the wake command: {e}"));
                        break Ended::Exit(127);
                    }
                }
                if let Some(code) = self.signalled() {
                    stop_group(child, &note);
                    break Ended::Signal(code);
                }
                if budget.is_some_and(|b| started.elapsed() >= b) {
                    stop_group(child, &note);
                    break Ended::Budget;
                }
                crate::clock::pause(Duration::from_millis(50));
            };
            ctl.stop();
            if let Some(t) = ticker
                && t.join().is_err()
            {
                self.log.line("the heartbeat thread failed");
            }
            for m in ctl.reports.try_iter() {
                self.log.line(&m);
            }
            end
        })
    }
}
