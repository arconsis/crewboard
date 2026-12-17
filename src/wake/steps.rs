//! The calls of `crewboard wake` to the board, behind one trait. `InProcess` calls the command
//! functions with one agent context; `Subprocess` runs another binary (`BIN [--config-dir D]
//! <command> ...`, the test seam `--crewboard BIN`) and reads its output, its stderr and its exit
//! code. Both give the same values, so the flow that uses them does not know which it has.
//!
//! This is the only file of `wake` that reaches into `ops`.

use super::policy::first_stderr_line;
use crate::ctx::{AgentCtx, Global};
use crate::ops;
use crate::protocol::names::{Kind, To};
use std::path::{Path, PathBuf};

pub use crate::ops::mine::{OpenPrRef, PrHead};
pub use crate::unattended::Listed;

/// The result of one call: the exit code (0 to 4, or the code of the other binary) and the first
/// line of its stderr (at most 200 characters, no control characters, `(no stderr)` if none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRc {
    pub code: u8,
    pub msg: String,
}

impl StepRc {
    pub fn ok() -> StepRc {
        StepRc {
            code: 0,
            msg: String::new(),
        }
    }

    /// A result from the whole stderr text of a call.
    pub fn from_stderr(code: u8, stderr: &str) -> StepRc {
        StepRc {
            code,
            msg: first_stderr_line(stderr),
        }
    }
}

/// What `wake` asks of the board. Standard output of a call goes into `out`.
pub trait Steps {
    /// `poll [--quiet]`: 0 events, 1 none, else an error. Without `quiet` the cursor moves.
    fn poll(&mut self, quiet: bool, out: &mut Vec<u8>) -> StepRc;
    /// The `poll` of the events file: the cursor moves, and the events go to `sink` (written,
    /// then flushed). The calls in this process hand them over before the cursor moves, so a
    /// sink that keeps them on disk loses none when the run ends early. This default is for
    /// calls that give text only (another binary, a test): there the cursor has moved when the
    /// text arrives.
    fn poll_events(&mut self, sink: &mut dyn std::io::Write) -> StepRc {
        let mut out = Vec::new();
        let rc = self.poll(false, &mut out);
        if rc.code == 0
            && let Err(e) = sink.write_all(&out).and_then(|()| sink.flush())
        {
            return StepRc::from_stderr(4, &format!("cannot keep the events: {e}"));
        }
        rc
    }
    /// From now on the polls write no heartbeat (`true`), or write it again (`false`). The
    /// wake asks for it while its wake command fails.
    fn hold_heartbeat(&mut self, _hold: bool) {}
    /// `mine --quiet`: 0 the agent has work to do now, 1 it has none.
    fn mine_quiet(&mut self) -> StepRc;
    /// `mine`: the text of the own tickets.
    fn mine_text(&mut self, out: &mut Vec<u8>) -> StepRc;
    /// `say <ticket> --to coordinator --kind info [--override-unread] --body <body>`.
    fn say(&mut self, ticket: &str, body: &str, anyway: bool) -> StepRc;
    /// `tick`: the lines of the headless coordinator.
    /// `work_dir`: the checkout of the wake, for the checks of a typed Gate.
    fn tick(&mut self, work_dir: Option<&Path>, out: &mut Vec<u8>) -> StepRc;
    /// What the last [`Steps::tick`] found for the unattended coordinator, as values: the mode,
    /// the judgment list and the verdicts of the day. `None`: the mode is `off`, the verdicts
    /// could not be read, the tick failed, or these calls cannot give the values (another
    /// binary gives text only). The wake starts a model from these values only; it parses no
    /// line of the tick.
    fn judgment(&mut self) -> Option<Listed> {
        None
    }
    /// The count of the model wakes that this unit holds (`coordinator-wakes`: a UTC day and
    /// the wakes of that day; an empty day for a unit without a count yet), for the daily
    /// digest of the next [`Steps::tick`]. Only a unit that starts a model calls it. Another
    /// binary takes no such value: its digest names no model wakes.
    fn model_wakes(&mut self, _day: &str, _count: u32) {}
    /// A model of the unattended coordinator starts at `now`: the unread check of the headless
    /// config dir starts a new run, so this model sees each unread message once
    /// ([`crate::state::PollState::start_unread_run`]). An error means: no model starts.
    fn model_run_starts(&mut self, _now: i64) -> StepRc {
        StepRc::ok()
    }
    /// `acted --events-file F --list`: `<repo>#<n> <kind>` per event of the file. No board read.
    fn acted_list(&mut self, events: &Path, out: &mut Vec<u8>) -> StepRc;
    /// `acted --events-file F --since T --redeliver-to U`: the events that need an act and got
    /// none, `<repo>#<n> <kind> again|twice`; those that go to the next wake are appended to `U`.
    fn acted_check(
        &mut self,
        events: &Path,
        since: &str,
        redeliver: &Path,
        out: &mut Vec<u8>,
    ) -> StepRc;
    /// `heartbeat`: one heartbeat now.
    fn heartbeat(&mut self) -> StepRc;
    /// Write the field `Doing` of the own agent item (the wake-failing line, spec/board#fields).
    /// The default writes nothing: another binary has no command for it.
    fn set_doing(&mut self, _text: &str) -> StepRc {
        StepRc::ok()
    }
    /// The head of a PR. `None` when the PR cannot be found.
    fn pr_head(&mut self, repo: &str, number: u64) -> Result<Option<PrHead>, StepRc>;
    /// The open PRs of a repo, every page.
    fn open_prs(&mut self, repo: &str) -> Result<Vec<OpenPrRef>, StepRc>;
}

/// The refusal of `say` in a headless config dir (the first line of what the command prints).
const HEADLESS_SAY: &str = "refused [rule=headless-scope]: `say` changes the board or a ticket; the interactive coordinator does it";

/// The calls in this process. The agent context is loaded on first use and dropped after an
/// exit 3, so the next call starts from the board again.
pub struct InProcess {
    global: Global,
    ac: Option<AgentCtx>,
    hold_heartbeat: bool,
    /// The values of the last tick ([`Steps::judgment`]).
    judgment: Option<Listed>,
    /// The count of the model wakes of the unit ([`Steps::model_wakes`]).
    model_wakes: Option<ops::tickets::ModelWakes>,
}

impl InProcess {
    pub fn new(global: Global) -> InProcess {
        InProcess {
            global,
            ac: None,
            hold_heartbeat: false,
            judgment: None,
            model_wakes: None,
        }
    }

    /// Run `f` with the context; turn its result into a [`StepRc`].
    fn with<T>(
        &mut self,
        f: impl FnOnce(&mut AgentCtx) -> Result<T, (crate::error::CbError, String)>,
    ) -> Result<T, StepRc> {
        if self.ac.is_none() {
            match AgentCtx::load(&self.global) {
                Ok(a) => self.ac = Some(a),
                Err(e) => return Err(self.failed(&e)),
            }
        }
        let Some(ac) = self.ac.as_mut() else {
            return Err(StepRc {
                code: 4,
                msg: "(no stderr)".into(),
            });
        };
        f(ac).map_err(|(e, _status)| self.failed(&e))
    }

    fn failed(&mut self, e: &crate::error::CbError) -> StepRc {
        let rc = StepRc::from_stderr(e.exit().code(), &e.to_string());
        if rc.code == 3 {
            self.ac = None;
        }
        rc
    }
}

fn plain<T>(r: crate::error::CbResult<T>) -> Result<T, (crate::error::CbError, String)> {
    r.map_err(|e| (e, String::new()))
}

impl Steps for InProcess {
    fn hold_heartbeat(&mut self, hold: bool) {
        self.hold_heartbeat = hold;
    }

    fn acted_list(&mut self, events: &Path, out: &mut Vec<u8>) -> StepRc {
        match std::fs::read_to_string(events) {
            Ok(t) => {
                out.extend_from_slice(ops::acted::list(&t).as_bytes());
                StepRc::ok()
            }
            Err(e) => StepRc::from_stderr(4, &format!("cannot read {}: {e}", events.display())),
        }
    }

    fn acted_check(
        &mut self,
        events: &Path,
        since: &str,
        redeliver: &Path,
        out: &mut Vec<u8>,
    ) -> StepRc {
        match self.with(|ac| plain(ops::acted::run(ac, events, Some(since), Some(redeliver)))) {
            Ok(text) => {
                out.extend_from_slice(text.as_bytes());
                StepRc::ok()
            }
            Err(rc) => rc,
        }
    }

    fn poll(&mut self, quiet: bool, out: &mut Vec<u8>) -> StepRc {
        let opts = ops::watch::PollOpts {
            json: false,
            quiet,
            reset_cursor: false,
            hold_heartbeat: self.hold_heartbeat,
        };
        match self.with(|ac| ops::watch::poll(ac, opts, out)) {
            Ok(exit) => StepRc {
                code: exit.code(),
                msg: String::new(),
            },
            Err(rc) => rc,
        }
    }

    fn poll_events(&mut self, sink: &mut dyn std::io::Write) -> StepRc {
        let opts = ops::watch::PollOpts {
            json: false,
            quiet: false,
            reset_cursor: false,
            hold_heartbeat: self.hold_heartbeat,
        };
        match self.with(|ac| ops::watch::poll_events(ac, opts, sink)) {
            Ok(exit) => StepRc {
                code: exit.code(),
                msg: String::new(),
            },
            Err(rc) => rc,
        }
    }

    fn mine_quiet(&mut self) -> StepRc {
        match self.with(|ac| plain(ops::mine::run(ac))) {
            Ok(view) => StepRc {
                code: u8::from(!view.needs_agent()),
                msg: String::new(),
            },
            Err(rc) => rc,
        }
    }

    fn mine_text(&mut self, out: &mut Vec<u8>) -> StepRc {
        match self.with(|ac| plain(ops::mine::run(ac))) {
            Ok(view) => {
                out.extend_from_slice(view.render().as_bytes());
                StepRc {
                    code: u8::from(!view.needs_agent()),
                    msg: String::new(),
                }
            }
            Err(rc) => rc,
        }
    }

    fn say(&mut self, ticket: &str, body: &str, anyway: bool) -> StepRc {
        // `say` changes the board: a headless config dir refuses it, as the command does
        if crate::headless::in_scope(self.global.config_dir.as_deref()).unwrap_or(true) {
            return StepRc::from_stderr(2, HEADLESS_SAY);
        }
        // the secret scan and the size limit come first, as for the command
        let text = match ops::say::prepare_body(None, Some(body)) {
            Ok(t) => t,
            Err(e) => return StepRc::from_stderr(e.exit().code(), &e.to_string()),
        };
        let args = ops::say::SayArgs {
            issue: ticket,
            to: To::Coordinator,
            kind: Kind::Info,
            re: None,
            body: text,
            anyway,
        };
        match self.with(|ac| plain(ops::say::run(ac, args))) {
            Ok(_) => StepRc::ok(),
            Err(rc) => rc,
        }
    }

    fn tick(&mut self, work_dir: Option<&Path>, out: &mut Vec<u8>) -> StepRc {
        // the output first, then the reported deleted notes are forgotten (`TickOut::settle`)
        self.judgment = None;
        let mut judgment = None;
        let wakes = self.model_wakes.clone();
        let rc = match self.with(|ac| {
            let env = |k: &str| std::env::var(k).ok();
            let root = crate::wake::state::state_root(
                env("XDG_STATE_HOME").as_deref(),
                env("HOME").as_deref(),
            );
            let checks = work_dir.zip(root).map(|(d, r)| ops::tickets::TickChecks {
                repo_dir: d.to_path_buf(),
                log_root: r.join("check-runs"),
            });
            let t = plain(ops::tickets::tick(ac, checks.as_ref(), wakes.as_ref()))?;
            out.extend_from_slice(t.text.as_bytes());
            plain(t.settle(ac))?;
            judgment = t.judgment;
            Ok(())
        }) {
            Ok(()) => StepRc::ok(),
            Err(rc) => rc,
        };
        // only a tick that ended well gives its values
        self.judgment = judgment;
        rc
    }

    fn judgment(&mut self) -> Option<Listed> {
        self.judgment.take()
    }

    fn model_wakes(&mut self, day: &str, count: u32) {
        self.model_wakes = Some(ops::tickets::ModelWakes {
            day: day.to_string(),
            count,
            limit: super::policy::MAX_COORD_WAKES_PER_DAY,
        });
    }

    fn model_run_starts(&mut self, now: i64) -> StepRc {
        match self.with(|ac| plain(ac.start_unread_run(now))) {
            Ok(()) => StepRc::ok(),
            Err(rc) => rc,
        }
    }

    fn heartbeat(&mut self) -> StepRc {
        match self.with(|ac| plain(ops::lifecycle::heartbeat(ac))) {
            Ok(_) => StepRc::ok(),
            Err(rc) => rc,
        }
    }

    fn set_doing(&mut self, text: &str) -> StepRc {
        match self.with(|ac| plain(ops::lifecycle::wake_doing(ac, text))) {
            Ok(()) => StepRc::ok(),
            Err(rc) => rc,
        }
    }

    fn pr_head(&mut self, repo: &str, number: u64) -> Result<Option<PrHead>, StepRc> {
        self.with(|ac| plain(ops::mine::pr_head(ac, repo, number)))
    }

    fn open_prs(&mut self, repo: &str) -> Result<Vec<OpenPrRef>, StepRc> {
        self.with(|ac| plain(ops::mine::open_prs(ac, repo)))
    }
}

/// The calls through another binary.
pub struct Subprocess {
    pub bin: String,
    pub config_dir: Option<PathBuf>,
    pub initiative: Option<String>,
    /// The polls write no heartbeat ([`Steps::hold_heartbeat`]).
    pub hold_heartbeat: bool,
}

/// The longest a heartbeat call through another binary may take. A heartbeat that hangs must not
/// keep the wake from ending.
const HEARTBEAT_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

impl Subprocess {
    /// `BIN [--config-dir D] <args> [--initiative I]`; `tail` goes after the initiative.
    fn run(&self, args: &[&str], tail: &[&str], out: &mut Vec<u8>) -> StepRc {
        self.run_within(args, tail, out, None)
    }

    /// [`Self::run`] with a limit: a call that takes longer is killed and is exit 124.
    fn run_within(
        &self,
        args: &[&str],
        tail: &[&str],
        out: &mut Vec<u8>,
        limit: Option<std::time::Duration>,
    ) -> StepRc {
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(&self.bin);
        if let Some(d) = &self.config_dir {
            cmd.arg("--config-dir").arg(d);
            cmd.env("CREWBOARD_CONFIG_DIR", d);
        }
        cmd.args(args);
        if let Some(i) = &self.initiative {
            cmd.arg("--initiative").arg(i);
        }
        cmd.args(tail).stdin(Stdio::null());
        // the other binary gets the token and the settings of the env file
        if let Some(env) = crate::agent_env::current() {
            env.apply(&mut cmd);
        }
        let result = match limit {
            Some(l) => crate::spawn::output_within(&mut cmd, l),
            None => crate::spawn::output_retrying(&mut cmd),
        };
        match result {
            Ok(o) => {
                out.clear();
                out.extend_from_slice(&o.stdout);
                StepRc::from_stderr(code_of(o.status), &String::from_utf8_lossy(&o.stderr))
            }
            Err(e) => {
                let code = match e.kind() {
                    std::io::ErrorKind::NotFound => 127,
                    std::io::ErrorKind::TimedOut => 124,
                    _ => 126,
                };
                StepRc::from_stderr(code, &format!("cannot run {}: {e}", self.bin))
            }
        }
    }
}

/// The exit code of a child as a byte (see `spawn::code_of`); a code that is no byte gives 1.
pub fn code_of(st: std::process::ExitStatus) -> u8 {
    u8::try_from(crate::spawn::code_of(st)).unwrap_or(1)
}

impl Steps for Subprocess {
    fn hold_heartbeat(&mut self, hold: bool) {
        self.hold_heartbeat = hold;
    }

    fn acted_list(&mut self, events: &Path, out: &mut Vec<u8>) -> StepRc {
        let e = events.to_string_lossy();
        self.run(&["acted", "--events-file", &e, "--list"], &[], out)
    }

    fn acted_check(
        &mut self,
        events: &Path,
        since: &str,
        redeliver: &Path,
        out: &mut Vec<u8>,
    ) -> StepRc {
        let (e, r) = (events.to_string_lossy(), redeliver.to_string_lossy());
        self.run(
            &[
                "acted",
                "--events-file",
                &e,
                "--since",
                since,
                "--redeliver-to",
                &r,
            ],
            &[],
            out,
        )
    }

    fn poll(&mut self, quiet: bool, out: &mut Vec<u8>) -> StepRc {
        let mut args = vec!["poll"];
        if quiet {
            args.push("--quiet");
        }
        if self.hold_heartbeat {
            args.push("--hold-heartbeat");
        }
        self.run(&args, &[], out)
    }

    fn mine_quiet(&mut self) -> StepRc {
        self.run(&["mine", "--quiet"], &[], &mut Vec::new())
    }

    fn mine_text(&mut self, out: &mut Vec<u8>) -> StepRc {
        self.run(&["mine"], &[], out)
    }

    fn say(&mut self, ticket: &str, body: &str, anyway: bool) -> StepRc {
        let mut head = vec!["say", ticket, "--to", "coordinator", "--kind", "info"];
        if anyway {
            head.push("--override-unread");
        }
        self.run(&head, &["--body", body], &mut Vec::new())
    }

    fn tick(&mut self, work_dir: Option<&Path>, out: &mut Vec<u8>) -> StepRc {
        match work_dir.map(|d| d.to_string_lossy().into_owned()) {
            Some(d) => self.run(&["tick"], &["--work-dir", &d], out),
            None => self.run(&["tick"], &[], out),
        }
    }

    fn heartbeat(&mut self) -> StepRc {
        self.run_within(&["heartbeat"], &[], &mut Vec::new(), Some(HEARTBEAT_LIMIT))
    }

    // The other binary has no PR calls: through the seam the wake knows no PR.
    fn pr_head(&mut self, _repo: &str, _number: u64) -> Result<Option<PrHead>, StepRc> {
        Ok(None)
    }

    fn open_prs(&mut self, _repo: &str) -> Result<Vec<OpenPrRef>, StepRc> {
        Ok(Vec::new())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_call_that_hangs_is_killed_at_its_limit_and_is_exit_124() {
        let sub = Subprocess {
            bin: "sleep".into(),
            config_dir: None,
            initiative: None,
            hold_heartbeat: false,
        };
        let t0 = Instant::now();
        let rc = sub.run_within(
            &["30"],
            &[],
            &mut Vec::new(),
            Some(Duration::from_millis(300)),
        );
        assert_eq!(rc.code, 124, "{rc:?}");
        assert!(rc.msg.contains("cannot run sleep"), "{rc:?}");
        assert!(t0.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_call_inside_its_limit_gives_its_output_and_code() {
        let sub = Subprocess {
            bin: "sh".into(),
            config_dir: None,
            initiative: None,
            hold_heartbeat: false,
        };
        let mut out = Vec::new();
        let rc = sub.run_within(
            &["-c", "echo out; echo err >&2; exit 3", "x"],
            &[],
            &mut out,
            Some(Duration::from_secs(20)),
        );
        assert_eq!(rc.code, 3);
        assert_eq!(rc.msg, "err");
        assert_eq!(String::from_utf8_lossy(&out), "out\n");
    }

    /// The hook makes no output of a failed poll of this code (`src/wake/hook.rs`, hk4).
    #[test]
    fn hk4b_a_binary_that_is_not_there_is_exit_127() {
        let sub = Subprocess {
            bin: "/nonexistent/crewboard".into(),
            config_dir: None,
            initiative: None,
            hold_heartbeat: false,
        };
        let mut out = Vec::new();
        let rc = sub.run(&["poll"], &[], &mut out);
        assert_eq!(rc.code, 127, "{rc:?}");
        assert!(
            rc.msg.contains("cannot run /nonexistent/crewboard"),
            "{rc:?}"
        );
        assert!(out.is_empty());
    }
}
