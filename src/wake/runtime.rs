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
        let mut c = match &self.s.direct {
            Some(d) => {
                let mut c = Command::new(wake_job::program(&d.argv[0], d.path.as_deref()));
                c.args(&d.argv[1..]).current_dir(&d.cwd);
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
        let (mut child, output_from, capture) =
            match self.spawn_wake(cmd, reason, env_file, inherited) {
                Ok(c) => c,
                Err(e) => {
                    self.log
                        .line(&format!("cannot start the wake command: {e}"));
                    return Ended::Exit(127);
                }
            };
        let ended = self.watch(&mut child);
        let stdout = capture.and_then(|f| self.log_captured(f));
        // the runtime names the model that it ran
        self.note_model_ran(output_from, stdout.as_deref());
        ended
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
    ) -> std::io::Result<(Child, Option<u64>, Option<std::fs::File>)> {
        let mut c = self.wake_child(cmd, reason, env_file);
        // the Copilot CLI takes GH_TOKEN as its model login when it has no login of its own:
        // the board token must not become it without a word
        if self.starts_copilot(cmd)
            && let Some(why) = super::adapters::copilot_login_conflict(&c, inherited)
        {
            return Err(std::io::Error::other(why));
        }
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
        // an old usage file is not the usage of this wake
        let usage = self.s.paths.dir.join(super::model_ran::USAGE_FILE);
        if std::fs::symlink_metadata(&usage).is_ok() {
            crate::base::ignore::best_effort_cleanup(std::fs::remove_file(&usage));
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
        Ok((crate::spawn::spawn_retrying(&mut c)?, output_from, capture))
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
