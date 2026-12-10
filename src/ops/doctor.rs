//! `doctor` (spec/agents#headless-coordinator): a local report of the host and the headless scope.
//!
//! The host block comes first: `gh` (the only line that can fail the report: crewboard needs
//! [`GH_MIN`] or newer), `git` and the installed skill. Then it says whether the `headless` key
//! of the config dir switches the scope on (a guardrail, not a boundary) or not. It reads no
//! board and sends no request.
//!
//! `doctor --board` also reads the board and warns about the built-in project workflows that
//! write Status behind crewboard (spec/board#built-in-project-workflows), and about a default
//! branch that the agent account can push to (`domain::branch_guard`). That part never changes
//! the exit.
//!
//! `doctor --setup` checks the setup of one agent, as that agent: token, push access, plain
//! `gh`, git identity, runtime, board, AUTHORITY.md and approval. It reads, it never writes.

use super::{Backend, Global, new_client, resolve_board_config};
use crate::backend::identity::Identity;
use crate::base::ids;
use crate::board::Board;
use crate::builtin_workflows;
use crate::config::ConfigDir;
use crate::error::{CbError, CbResult};
use crate::fsutil::find_on_path;
use crate::rules::fields::Field;
use std::path::{Path, PathBuf};

/// The oldest `gh` that crewboard works with, as (major, minor).
pub const GH_MIN: (u32, u32) = (2, 17);

/// What the host has: the first line of `gh --version` and of `git --version` (`None`: not on
/// the PATH; the reason when the program gives no version line), and the installed skill
/// (version, shared copy).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Host {
    pub gh: Option<String>,
    pub git: Option<String>,
    pub skill: Option<(String, PathBuf)>,
    /// The OS user that a check of `AUTHORITY.md` runs as on this host (`USER`, `USERNAME`).
    pub user: Option<String>,
    /// The sandbox back end that this host could give a check ([`crate::sandbox::Backend`]);
    /// `None`: not probed.
    pub sandbox: Option<String>,
}

impl Host {
    /// Ask the host: the PATH of this shell, `$HOME` for the skill.
    pub fn probe() -> Host {
        let path = std::env::var("PATH").unwrap_or_default();
        // a program that is found but gives no version line is reported with the reason
        let version = |name: &str| {
            let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            find_on_path(&exe, &path)
                .map(|p| super::update_cmd::version_line(&p).unwrap_or_else(|e| e))
        };
        Host {
            gh: version("gh"),
            git: version("git"),
            skill: super::skill_cmd::home_dir()
                .ok()
                .and_then(|h| super::skill_cmd::installed(&h)),
            user: host_user(),
            sandbox: Some(crate::sandbox::Backend::probe().describe()),
        }
    }
}

/// The `gh` line, and whether `gh` is good enough: missing or older than [`GH_MIN`] is a failure.
/// `version`: the first line of `gh --version` (`gh version 2.x.y (date)`).
pub fn gh_line(version: Option<&str>) -> (String, bool) {
    let (major, minor) = GH_MIN;
    let Some(line) = version else {
        return (
            format!("gh: not found (install GitHub CLI {major}.{minor} or newer)"),
            false,
        );
    };
    let v = version_word(line);
    match major_minor(v) {
        Some(got) if got >= GH_MIN => (format!("gh: {v} ok"), true),
        Some(_) => (format!("gh: {v}, {major}.{minor} or newer needed"), false),
        None => (
            format!("gh: {v}, version not understood ({major}.{minor} or newer needed)"),
            true,
        ),
    }
}

/// The `git` line: informational. `version`: the first line of `git --version`.
pub fn git_line(version: Option<&str>) -> String {
    match version {
        Some(line) => format!("git: {} ok", version_word(line)),
        None => "git: not found".to_string(),
    }
}

/// The skill line: informational. `installed`: the version and the shared copy of the skill.
/// `binary`: the version of this crewboard. A copy of another version gets a warning line: a
/// package manager upgrades the binary only, so the shared copy can be stale.
pub fn skill_line(installed: Option<(&str, &Path)>, binary: &str) -> String {
    match installed {
        Some((v, dir)) if v != binary => format!(
            "skill: {v} at {}\nwarning: skill copy {v} differs from crewboard {binary}: run crewboard skill install",
            dir.display()
        ),
        Some((v, dir)) => format!("skill: {v} at {}", dir.display()),
        None => "skill: not installed (run crewboard skill install)".to_string(),
    }
}

/// The word after `version` in a `--version` line (`gh version 2.4.0 (2024-01-01)` gives
/// `2.4.0`); the whole line when there is none.
fn version_word(line: &str) -> &str {
    let line = line.trim();
    let mut words = line.split_whitespace();
    words
        .by_ref()
        .find(|w| *w == "version")
        .and_then(|_| words.next())
        .unwrap_or(line)
}

/// `2.17.1` gives (2, 17).
fn major_minor(v: &str) -> Option<(u32, u32)> {
    let mut parts = v.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// The headless scope line for each state.
pub const GUARDRAIL: &str = "headless scope: per-dir key only (guardrail)";
pub const NONE: &str = "headless scope: none";

/// The line of a plain `doctor`: the board part runs only with `--board`.
pub const BOARD_NOT_READ: &str =
    "built-in workflows: not checked (a local check; `crewboard doctor --board` reads the board)";

/// The last line of a plain `doctor`: the check of a new agent is another mode.
pub const SETUP_HINT: &str = "new agent: check its setup with `crewboard doctor --setup` (as that agent: crewboard agent exec --agent-dir <agent-dir> -- crewboard doctor --setup)";

/// The board part of `doctor --board` (spec/board#built-in-project-workflows). It never fails:
/// a problem gives a "not checked" line or a "could not check" warning. `scope_ok`: the local
/// check passed.
pub fn board_report(g: &Global, scope_ok: bool) -> String {
    if !scope_ok {
        return "built-in workflows: not checked (fix the headless scope first)\n".into();
    }
    let cfg = match resolve_board_config(g) {
        Ok(c) => c,
        Err(e) => return format!("built-in workflows: not checked ({e})\n"),
    };
    let place = format!(
        "the settings of project {} of {}",
        cfg.project_number, cfg.project_owner
    );
    let client = match new_client() {
        Ok(c) => c,
        Err(e) => return builtin_workflows::could_not_check(&place, &e.to_string()),
    };
    // The default branch of the main repo: can the agent account push to it (read once per run)?
    let guard = crate::services::branch_guard::guard_line(&client, cfg.main_repo());
    let board = match Board::load(&client, &cfg.project_owner, cfg.project_number) {
        Ok(b) => b,
        Err(e) => return builtin_workflows::could_not_check(&place, &e.to_string()) + &guard,
    };
    let w = builtin_workflows::check(&client, &board);
    let w = if w.is_empty() {
        format!(
            "built-in workflows: none that writes Status or adds items is on ({}/workflows)\n",
            board.url
        )
    } else {
        w
    };
    w + &guard
}

/// The report of this host, and the result (see [`report`]).
/// The host block, one line each for `gh`, `git` and the skill, and the result: `Ok`, or a
/// config error when `gh` is missing or older than [`GH_MIN`].
pub fn host_report(host: &Host) -> (String, CbResult<()>) {
    let (gh, gh_ok) = gh_line(host.gh.as_deref());
    let out = format!(
        "{gh}\n{}\n{}\n{}\n",
        git_line(host.git.as_deref()),
        skill_line(
            host.skill.as_ref().map(|(v, p)| (v.as_str(), p.as_path())),
            env!("CARGO_PKG_VERSION")
        ),
        isolation_line(host.user.as_deref(), host.sandbox.as_deref())
    );
    let result = if gh_ok {
        Ok(())
    } else {
        Err(CbError::config(gh))
    };
    (out, result)
}

/// The spec of the isolation of checks (stage 0 of the design: the level is always `none`).
pub const ISOLATION_DOC: &str = "docs/design/proposals/sandboxed-checks.md";

/// The OS user of this process, for the isolation line: `USER`, else `USERNAME` (Windows).
pub fn host_user() -> Option<String> {
    ["USER", "USERNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
}

/// The isolation of a check of `AUTHORITY.md` on this host. Stage 0 of the design has no
/// sandbox, so the level is always `none`: a check runs as the OS user of the caller, with every
/// file of that user in reach. No network call. Pure.
pub fn isolation_line(user: Option<&str>, sandbox: Option<&str>) -> String {
    format!(
        "check isolation: none; a check of AUTHORITY.md runs as {}, with its files; sandbox back end of this host: {} ({ISOLATION_DOC})",
        user.map_or_else(
            || "the calling user".to_string(),
            |u| format!("the user {u}")
        ),
        sandbox.unwrap_or("not probed")
    )
}

/// The warning of `doctor --setup` for a board whose `AUTHORITY.md` has `checks`, at the level
/// `none`: the code of a PR then runs on the agent host with the agent's secrets in reach. The
/// way without a local run is `ci_mode: ci`, where the checks are CI jobs. It never changes the
/// exit code. `None`: no `checks`. Pure.
pub fn unsandboxed_checks_warning(
    a: &crate::authority::Authority,
    user: Option<&str>,
) -> Option<String> {
    (!a.checks.is_empty()).then(|| {
        format!(
            "warning: checks of AUTHORITY.md run the code of a pull request on this host as {}, with no sandbox: the agent's signing key, its token and its SSH keys are in reach of a check. For a company, run the checks as CI jobs instead (ci_mode: ci; {ISOLATION_DOC})",
            user.map_or_else(|| "the calling user".to_string(), |u| format!("the user {u}"))
        )
    })
}

/// The headless scope part, and the result: `Ok`, or a config error when the config dir cannot
/// be read.
pub fn run(config_dir: Option<&Path>) -> (String, CbResult<()>) {
    let mut out = String::new();
    let mut result = Ok(());
    let key = per_dir_key(config_dir);
    match &key {
        Ok((dir, true)) => out.push_str(&format!(
            "per-dir key: headless = true in {}\n",
            dir.display()
        )),
        Ok((dir, false)) => out.push_str(&format!("per-dir key: none in {}\n", dir.display())),
        Err(e) => {
            out.push_str(&format!("per-dir key: {e}\n"));
            result = Err(CbError::config(e.to_string()));
        }
    }
    let state = if matches!(key, Ok((_, true))) {
        GUARDRAIL
    } else {
        NONE
    };
    out.push_str(state);
    out.push('\n');
    if state == GUARDRAIL {
        out.push_str(
            "note: the key is a guardrail, not a boundary: the headless user can remove it or pass --config-dir to another dir. The boundary is the OS user and its token\n",
        );
    }
    (out, result)
}

fn per_dir_key(config_dir: Option<&Path>) -> CbResult<(std::path::PathBuf, bool)> {
    let cd = ConfigDir::resolve(config_dir)?;
    let on = cd.has_headless_key()?;
    Ok((cd.0, on))
}

// ---- doctor --setup -------------------------------------------------------------------------
//
// `doctor --setup` (docs/guides/agents.md#check-the-setup): run as the agent, read
// only. One line per check: `ok`, `FAIL` with the fix command, or `skip` when an earlier check
// failed. It reuses the checks of `start` and `selftest` (token, plain `gh`, AUTHORITY.md,
// approval) and adds the ones that only a new agent needs (push access, git identity, the
// runtime on the PATH of the agent).

/// The PATH that cron gives a job.
pub const SCHEDULER_PATH: &str = "/usr/bin:/bin";

/// The verdict of one setup check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckVerdict {
    Ok(String),
    Fail {
        what: String,
        fix: String,
    },
    /// Not checked, because an earlier check failed.
    Skip(String),
}

impl CheckVerdict {
    /// A failed check with its fix, for a check that another layer makes.
    pub fn failed(what: impl Into<String>, fix: impl Into<String>) -> CheckVerdict {
        fail(what, fix)
    }
}

fn fail(what: impl Into<String>, fix: impl Into<String>) -> CheckVerdict {
    CheckVerdict::Fail {
        what: what.into(),
        fix: fix.into(),
    }
}

/// The warning for `checks` of AUTHORITY.md that run a file of the repo which no protected path
/// covers: a PR can change what such a check does (spec/ci#checks-that-the-tool-runs). The files
/// are read from the command lines: the program when it is a path, and each word that names a
/// script (`.sh`, `.py`, `.js`, `.rb`, `.ps1`). Pure.
pub fn unprotected_checks_warning(
    authority_file: &str,
    a: &crate::authority::Authority,
) -> Option<String> {
    let open = unprotected_check_files(authority_file, a);
    (!open.is_empty()).then(|| {
        format!(
            "warning: checks of AUTHORITY.md run files that a PR can change: {}. List them in protected_paths, or read their diff at each verify (docs/design/spec/ci.md#checks-that-the-tool-runs)",
            open.join(", ")
        )
    })
}

/// The files of the repo that `checks` of AUTHORITY.md run and that no protected path covers,
/// each once, in order (see [`unprotected_checks_warning`]). Pure.
pub fn unprotected_check_files(
    authority_file: &str,
    a: &crate::authority::Authority,
) -> Vec<String> {
    let guard = crate::rules::protected::Protect::new(authority_file, &a.protected_paths);
    let mut open: Vec<String> = Vec::new();
    for c in &a.checks {
        for (n, w) in c.argv.iter().enumerate() {
            let rel = w.replace('\\', "/");
            let rel = rel.trim_start_matches("./").to_string();
            let script = [".sh", ".py", ".js", ".rb", ".ps1"]
                .iter()
                .any(|e| rel.ends_with(e));
            let is_file = (n == 0 && rel.contains('/')) || (script && !rel.starts_with('-'));
            if is_file
                && !rel.starts_with('/')
                && crate::rules::protected::protected_hits(std::slice::from_ref(&rel), guard)
                    .is_empty()
                && !open.contains(&rel)
            {
                open.push(rel);
            }
        }
    }
    open
}

/// The lines of `doctor --setup`, in order.
#[derive(Debug, Default)]
pub struct SetupReport {
    pub lines: Vec<(String, CheckVerdict)>,
    /// Warning lines after the checks. They never change the result.
    pub warnings: Vec<String>,
}

/// The warning of a headless coordinator whose `Gate: ci` merges no person reviews, when
/// `protected_paths` in AUTHORITY.md is empty (spec/agents#headless-coordinator).
pub const NO_PROTECTED_PATHS: &str = "warning: Gate: ci tickets merge without a diff review; list the files that define your CI and tests in protected_paths (docs/guides/owner.md#authoritymd)";

/// The warning for this authority, if it applies: the agent config is headless (the only signal
/// this host has of a headless coordinator) and the list is empty.
pub fn protected_paths_warning(headless: bool, a: &crate::authority::Authority) -> Option<String> {
    (headless && a.protected_paths.is_empty()).then(|| NO_PROTECTED_PATHS.to_string())
}

/// The warning when the Status field of the board has no option Dropped (a board made before
/// the option existed): `close --why` is refused there until `init` runs again.
pub const NO_DROPPED_OPTION: &str = "warning: the Status field has no option Dropped, so `close --why` is refused (dropped-option-missing); the owner runs `crewboard init` once more (it adds the option and keeps every other one)";

/// The warning of a board that knows the root owner by its login only (no `owner_id`).
pub const NO_OWNER_ID: &str = "warning: the board knows the root owner by its login only (no owner_id): an account that takes that login after a rename or a deletion would be the root owner; the root owner runs `crewboard init` once more to pin the user id";

/// The "root owner" line from the read of the account `owner_login` (`read`: its user id,
/// `None` for no such account). A failed read is no verdict on the login: a skip that names the
/// error, never the "renamed?" line of a missing account.
pub fn judge_owner_read(
    owner_login: &str,
    pinned: u64,
    read: CbResult<Option<u64>>,
) -> CheckVerdict {
    match read {
        Ok(now) => judge_owner_login(owner_login, pinned, now),
        Err(e) => CheckVerdict::Skip(format!("cannot read the account {owner_login} ({e})")),
    }
}

/// The login `owner_login` of the board against the pinned user id `pinned` of the root owner.
/// `now`: the user id that GitHub gives for that login now (`None`: no account has it). A login
/// of another user id is the attack that the pin stops: another account took the login. Pure.
pub fn judge_owner_login(owner_login: &str, pinned: u64, now: Option<u64>) -> CheckVerdict {
    match now {
        Some(id) if id == pinned => {
            CheckVerdict::Ok(format!("{owner_login}, pinned by the user id {pinned}"))
        }
        Some(id) => CheckVerdict::Fail {
            what: format!(
                "the login {owner_login} belongs to the user id {id} now; the board pins the user id {pinned} for the root owner, so the root account was renamed or deleted and another account has its login. That account gets no power of the root owner"
            ),
            fix: "the root owner logs in with the account of the pinned id and runs `crewboard init` once more (it sets owner_login to the new login); then every agent joins again".into(),
        },
        None => CheckVerdict::Ok(format!(
            "pinned by the user id {pinned}; GitHub names no account {owner_login} now (renamed?): the root owner runs `crewboard init` once more to set the new login"
        )),
    }
}

/// The warning for this board, if it applies.
pub fn dropped_option_warning(has_option: bool) -> Option<String> {
    (!has_option).then(|| NO_DROPPED_OPTION.to_string())
}

impl SetupReport {
    fn push(&mut self, check: impl Into<String>, v: CheckVerdict) {
        self.lines.push((check.into(), v));
    }

    pub fn failed(&self) -> usize {
        self.lines
            .iter()
            .filter(|(_, v)| matches!(v, CheckVerdict::Fail { .. }))
            .count()
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for (check, v) in &self.lines {
            match v {
                CheckVerdict::Ok(t) => out.push_str(&format!("ok    {check}: {t}\n")),
                CheckVerdict::Fail { what, fix } => {
                    out.push_str(&format!("FAIL  {check}: {what}. Fix: {fix}\n"))
                }
                CheckVerdict::Skip(t) => out.push_str(&format!("skip  {check}: {t}\n")),
            }
        }
        for w in &self.warnings {
            out.push_str(w);
            out.push('\n');
        }
        out
    }

    /// The text and the result: a refusal `setup-incomplete` (exit 2) if a check failed.
    pub fn finish(self) -> (String, CbResult<()>) {
        let n = self.failed();
        let text = self.render();
        if n == 0 {
            (text, Ok(()))
        } else {
            (
                text,
                Err(CbError::refused(
                    ids::SETUP_INCOMPLETE,
                    format!(
                        "{n} setup check(s) failed; run the fix of each FAIL line, then `crewboard doctor --setup` again"
                    ),
                )),
            )
        }
    }
}

/// The scopes of a classic token (`x-oauth-scopes`) for a token of a given mode. A fine-grained
/// token has none to show. In trial mode (`trial`: one account for the
/// owner and the agents, `--insecure-one-account`) the token is the owner's, so the `workflow`
/// scope is expected and is a note, not a failure. Every other too-wide scope still fails.
pub fn judge_scopes_in(header: Option<&str>, trial: bool) -> CheckVerdict {
    let Some(h) = header else {
        return CheckVerdict::Ok(
            "GitHub shows no scopes (a fine-grained token); compare its permissions on its GitHub page with the token table of docs/guides/owner.md#the-agent-token".into(),
        );
    };
    let have: Vec<&str> = h
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let missing: Vec<&str> = ["repo", "project"]
        .into_iter()
        .filter(|s| !have.contains(s))
        .collect();
    let too_much: Vec<&str> = have
        .iter()
        .copied()
        .filter(|s| *s == "workflow" || *s == "delete_repo" || s.starts_with("admin:"))
        .filter(|s| !(trial && *s == "workflow"))
        .collect();
    let fix = "make a new classic token as the agent account with the scopes repo and project only, and write it to the env file";
    if !missing.is_empty() {
        return fail(
            format!(
                "the classic token lacks the scope(s) {} (it has: {h})",
                missing.join(", ")
            ),
            fix,
        );
    }
    if !too_much.is_empty() {
        return fail(
            format!(
                "the classic token has the scope(s) {}, which the owner keeps",
                too_much.join(", ")
            ),
            fix,
        );
    }
    if trial && have.contains(&"workflow") {
        return CheckVerdict::Ok(format!(
            "trial mode: one account; the workflow scope is expected (classic token, scopes {h})"
        ));
    }
    CheckVerdict::Ok(format!("classic token, scopes {h}"))
}

/// A warning for the scopes of a classic agent token beyond `repo` and `project`, the two that
/// crewboard needs (docs/guides/owner.md#the-agent-token). The too-wide scopes that the owner
/// keeps (`workflow`, `delete_repo`, `admin:*`) fail in [`judge_scopes_in`]; every other extra
/// scope, for example `write:packages` or `gist`, works but gives a leaked token more power
/// than the agent needs. `None`: a fine-grained token, or no extra scope. Pure.
pub fn extra_scopes_warning(header: Option<&str>) -> Option<String> {
    let extra: Vec<&str> = header?
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| !matches!(*s, "repo" | "project"))
        .filter(|s| !(*s == "workflow" || *s == "delete_repo" || s.starts_with("admin:")))
        .collect();
    if extra.is_empty() {
        return None;
    }
    Some(format!(
        "warning: the classic agent token has the scope(s) {} beyond repo and project; crewboard needs none of them, and a leaked token could use them. Make a new classic token with the scopes repo and project only, write it to the env file, and revoke the old one",
        extra.join(", ")
    ))
}

/// Write access of the agent account to one repo ([`Identity::push_access`]).
pub fn judge_push(
    repo: &str,
    crew: &str,
    got: &Result<Option<bool>, crate::base::BackendError>,
) -> CheckVerdict {
    let collab = format!(
        "the owner adds {crew} to {repo} with the Write role (Settings, Collaborators) and {crew} accepts the invitation"
    );
    match got {
        Ok(v) => match v {
            Some(true) => CheckVerdict::Ok(format!("{repo}: write access")),
            Some(false) => fail(format!("{repo}: the token has no write access"), collab),
            None => fail(
                format!("{repo}: the answer has no permissions"),
                "run the check again with the agent token loaded",
            ),
        },
        Err(e) if e.is_not_found() => fail(
            format!("{repo}: the token cannot see the repo (HTTP 404)"),
            format!(
                "a fine-grained token: add {repo} under Repository access. A classic token: {collab}"
            ),
        ),
        Err(e) => fail(
            format!("{repo}: {e}"),
            "check the network and the token, then run again",
        ),
    }
}

/// The env file behind `<agent-dir>/agent.env` (the shim and `agent with-env` need the file itself,
/// not the link), else the usual name.
fn env_file_of(agent_dir: &Path, initiative: &str) -> String {
    std::fs::canonicalize(agent_dir.join("agent.env"))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| format!("~/.config/crewboard/{initiative}.env"))
}

/// The four checks of the env file of the agent: the file, where the token comes from, the keys
/// that crewboard does not load, and the mode of the agent dir. They read the result of the
/// loader that `cli::run` ran before the command.
fn judge_agent_env(dir: &Path) -> Vec<(&'static str, CheckVerdict)> {
    use crate::agent_env::{FileKind, TokenSource};
    let dir_text = dir.display().to_string();
    let relink = format!(
        "ln -sfn <file> {dir_text}/agent.env; the file needs mode 600 and one line GH_TOKEN=<token of the agent account>"
    );
    let loaded = crate::agent_env::state();
    let mut out = Vec::new();
    // 1. the file
    let env = match loaded {
        Some(Ok(env)) => Some(env),
        _ => None,
    };
    out.push((
        "agent env",
        match (loaded, env) {
            (Some(Err(e)), _) => fail(
                e.to_string()
                    .trim_start_matches("configuration error: ")
                    .to_string(),
                relink.clone(),
            ),
            (_, Some(env)) if env.kind() != FileKind::None => {
                let file = env
                    .file()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let checked = if cfg!(unix) {
                    "mode is private, the owner is you or root"
                } else {
                    "the mode and the owner are not checked on this build"
                };
                CheckVerdict::Ok(format!("{file}: {checked}, it parses and has a token key"))
            }
            (_, Some(_)) => {
                CheckVerdict::Skip(format!("no agent.env in {dir_text}; see the token source"))
            }
            _ => CheckVerdict::Skip("the env file was not loaded".into()),
        },
    ));
    // 2. the token source
    out.push((
        "token source",
        match env {
            None => CheckVerdict::Skip("needs a loadable env file".into()),
            Some(env) => match env.source() {
                TokenSource::AgentEnv => CheckVerdict::Ok("agent.env".into()),
                TokenSource::EnvFile => CheckVerdict::Ok("--env-file".into()),
                TokenSource::CallerVar(v) => CheckVerdict::Ok(format!("env {v}")),
                TokenSource::GhAuth => {
                    CheckVerdict::Ok("gh auth token (this config dir is not an agent dir)".into())
                }
                TokenSource::Refused => fail(
                    "gh auth token in an agent dir: crewboard would use the login of gh, which is the owner",
                    format!("put the agent token in agent.env: {relink}"),
                ),
            },
        },
    ));
    // 3. the keys that crewboard does not load
    out.push((
        "agent env keys",
        match env {
            Some(env) if env.kind() != FileKind::None => {
                if env.ignored_keys().is_empty() {
                    CheckVerdict::Ok(format!(
                        "{} keys, all crewboard settings",
                        env.loaded_keys().len()
                    ))
                } else {
                    CheckVerdict::Ok(format!(
                        "warning: {} (`crewboard wake` hands such a key to the wake command only; remove a key that no wake needs)",
                        env.ignored_warnings().join("; ")
                    ))
                }
            }
            _ => CheckVerdict::Skip("needs a loadable env file".into()),
        },
    ));
    // 4. the mode of the agent dir
    out.push(("agent dir mode", judge_dir_mode(dir)));
    out
}

/// The agent dir holds the env file and the keys: group and others must have no access.
fn judge_dir_mode(dir: &Path) -> CheckVerdict {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(dir) {
            Ok(m) if crate::fsutil::mode_is_private(m.permissions().mode()) => CheckVerdict::Ok(
                format!("{} is {:o}", dir.display(), m.permissions().mode() & 0o777),
            ),
            Ok(m) => fail(
                format!(
                    "{} is {:o}; group or others can enter it",
                    dir.display(),
                    m.permissions().mode() & 0o777
                ),
                format!("chmod 700 {}", dir.display()),
            ),
            Err(e) => fail(
                format!("cannot read {}: {e}", dir.display()),
                "pass --config-dir <agent-dir>",
            ),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        CheckVerdict::Skip("the mode is not checked on this build".into())
    }
}

/// What plain `gh` of this shell is (spec/identity#identity-of-the-agents-own-gh), as a setup
/// check. `account` is the agent's own account (the login of its token on a board with a crew
/// login: the shared agent account or the contributor's own account). Unlike `start`, a `gh` that
/// fails or is missing is a FAIL here: the agent cannot open its pull requests.
pub fn judge_agent_gh(
    cfg: &crate::config::BoardConfig,
    account: Option<&str>,
    got: &crate::agent_gh::GhLogin,
    agent_dir: &Path,
    shim_first: bool,
) -> CheckVerdict {
    use crate::agent_gh::GhLogin;
    if cfg.insecure_one_account {
        return CheckVerdict::Skip(
            "a one-person trial (insecure_one_account); the agents use the owner's login".into(),
        );
    }
    let Some(crew) = account else {
        return CheckVerdict::Skip("needs a working token".into());
    };
    let what = match got {
        GhLogin::Login(l) if crate::base::Login::of(l).is(crew) => {
            return CheckVerdict::Ok(format!("plain `gh` acts as {crew}"));
        }
        GhLogin::Login(l) if crate::base::Login::of(l).is(&cfg.owner_login) => {
            format!("plain `gh` acts as the owner {l}, not as {crew}")
        }
        GhLogin::Login(l) if cfg.maintainers().named(l) => {
            format!("plain `gh` acts as the maintainer {l}, not as {crew}")
        }
        GhLogin::Login(l) => format!("plain `gh` acts as {l}, not as {crew}"),
        GhLogin::Failed(why) => {
            format!("plain `gh` fails ({why}); the agent cannot open pull requests")
        }
        GhLogin::NotInstalled => "no `gh` on the PATH".into(),
    };
    let shim = agent_dir.join("bin").join("gh");
    let env = env_file_of(agent_dir, &cfg.initiative);
    let dir = agent_dir.display();
    let fix = if !shim.exists() {
        if matches!(got, GhLogin::NotInstalled) {
            format!(
                "install gh (https://cli.github.com), then make the shim: crewboard agent shim --agent-dir {dir} --env-file {env}"
            )
        } else {
            format!("make the shim: crewboard agent shim --agent-dir {dir} --env-file {env}")
        }
    } else if !shim_first {
        format!(
            "this shell lacks the agent exports; start the shell or the runtime with them: crewboard agent exec --agent-dir {dir} -- <command>"
        )
    } else {
        format!("the shim loads another token: {env} must hold one line GH_TOKEN=<token of {crew}>")
    };
    fail(what, fix)
}

/// The executable of a runtime label (that `join` wrote): `claude-code/...` is `claude`,
/// `codex/...` is `codex`, `hermes/...` is `hermes` (see `Runtime::from_label`); any other
/// runtime is its first part.
pub fn runtime_binary(runtime: &str) -> String {
    match crate::base::runtime::Runtime::from_label(runtime) {
        Some((rt, _)) => rt.name().to_string(),
        None => runtime
            .split('/')
            .next()
            .unwrap_or(runtime)
            .trim()
            .to_string(),
    }
}

/// The PATH that a scheduler gives the wake scripts: [`SCHEDULER_PATH`], then the install dirs
/// of the `crewboard` binary, `~/.cargo/bin` and `~/.local/bin` (the loop scripts add them to find
/// crewboard itself; they say nothing about the stack of the project).
pub fn scheduler_path(home: Option<&str>) -> String {
    match home {
        Some(h) if !h.is_empty() => format!("{SCHEDULER_PATH}:{h}/.cargo/bin:{h}/.local/bin"),
        _ => SCHEDULER_PATH.to_string(),
    }
}

/// The runtime of the agent. `anywhere`: where the PATH of this shell (the agent's own PATH)
/// finds it; `minimal`: where the minimal PATH of a scheduler finds it. Only a runtime that
/// neither finds is a FAIL. A runtime outside the scheduler PATH (a Homebrew or npm `claude`,
/// the normal case on macOS) is ok: `crewboard wake install` stores its absolute path.
pub fn judge_runtime(bin: &str, minimal: Option<&Path>, anywhere: Option<&Path>) -> CheckVerdict {
    match (anywhere, minimal) {
        (Some(p), Some(_)) => CheckVerdict::Ok(format!(
            "{bin} at {} (also on the PATH of a scheduler)",
            p.display()
        )),
        (Some(p), None) => CheckVerdict::Ok(format!(
            "{bin} at {}; note: a scheduler PATH ({SCHEDULER_PATH}, ~/.cargo/bin, ~/.local/bin) does not find it, so start the wake loop with `crewboard wake install`, which stores this absolute path",
            p.display()
        )),
        (None, Some(m)) => CheckVerdict::Ok(format!(
            "{bin} at {} (on the PATH of a scheduler, not on the PATH of this shell)",
            m.display()
        )),
        (None, None) => fail(
            format!("{bin} is not on the PATH of this agent"),
            format!(
                "install {bin} or put its directory on the PATH, or join again with the --runtime of the runtime you use"
            ),
        ),
    }
}

/// The git identity that the agent account needs in the work dir.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitIdentity {
    pub name: Option<String>,
    pub email: Option<String>,
    /// Every `credential.helper` entry, in order (the last one wins).
    pub helpers: Vec<String>,
    /// The URL of each remote of the checkout.
    pub remotes: Vec<String>,
}

/// Is `url` a remote of the GitHub repo `owner/name`? It accepts the https and the ssh form,
/// with or without `.git`, in any case. Pure.
fn remote_is(url: &str, repo: &str) -> bool {
    let u = url.trim().trim_end_matches('/').to_ascii_lowercase();
    let u = u.strip_suffix(".git").unwrap_or(&u);
    let r = repo.to_ascii_lowercase();
    u.ends_with(&format!("github.com/{r}")) || u.ends_with(&format!("github.com:{r}"))
}

/// Judge the git identity of the work dir (`crewboard agent shim --work-dir` sets it).
pub fn judge_git(
    work_dir: &Path,
    id: Option<&GitIdentity>,
    crew: &str,
    email: &str,
    shim: &Path,
    repos: &[String],
) -> CheckVerdict {
    let wd = work_dir.display();
    let repo = repos.first().map(String::as_str).unwrap_or("");
    let Some(id) = id else {
        return fail(
            format!("{wd} is not a git checkout"),
            format!(
                "run this check in the checkout of the agent, or name it with --work-dir <checkout>; if the agent has no checkout yet: git clone https://github.com/{repo} <checkout>"
            ),
        );
    };
    // A checkout of another repo: the shim there would give the agent's identity to the commits
    // of that repo. A checkout without a remote says nothing, so the checks below judge it.
    if !id.remotes.is_empty()
        && !id
            .remotes
            .iter()
            .any(|u| repos.iter().any(|r| remote_is(u, r)))
    {
        return fail(
            format!(
                "{wd} is a checkout of {}, not of a repo of this initiative ({})",
                id.remotes.join(", "),
                repos.join(", ")
            ),
            format!(
                "run this check in the checkout of the agent, or name it with --work-dir <checkout>; if the agent has no checkout yet: git clone https://github.com/{repo} <checkout>"
            ),
        );
    }
    let mut wrong = Vec::new();
    if !id
        .name
        .as_deref()
        // the shim sets `user.name` to the crew login
        .is_some_and(|n| crate::base::Login::of(n).is(crew))
    {
        wrong.push(format!(
            "user.name is {}",
            id.name.as_deref().unwrap_or("not set")
        ));
    }
    if id.email.as_deref() != Some(email) {
        wrong.push(format!(
            "user.email is {}",
            id.email.as_deref().unwrap_or("not set")
        ));
    }
    if !id
        .helpers
        .last()
        .is_some_and(|h| h.starts_with('!') && h.ends_with(" auth git-credential"))
    {
        wrong.push("the last credential.helper is not the gh shim".into());
    }
    if wrong.is_empty() {
        return CheckVerdict::Ok(format!(
            "{wd}: {crew} <{email}>, credentials through the gh shim"
        ));
    }
    fail(
        format!("{wd}: {}", wrong.join(", ")),
        format!(
            "crewboard agent shim --agent-dir {} --work-dir {wd} --crew-login {crew} --email {email}",
            shim.parent()
                .and_then(Path::parent)
                .unwrap_or(shim)
                .display()
        ),
    )
}

/// Read the git identity of a work dir. `None`: not a git checkout.
pub fn read_git_identity(work_dir: &Path) -> Option<GitIdentity> {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(work_dir)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
    };
    let inside = git(&["rev-parse", "--git-dir"])?;
    if !inside.status.success() {
        return None;
    }
    let value = |args: &[&str]| {
        git(args)
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    };
    let one = |key: &str| {
        value(&["config", "--get", key])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    Some(GitIdentity {
        name: one("user.name"),
        email: one("user.email"),
        helpers: value(&["config", "--get-all", "credential.helper"])
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default(),
        remotes: value(&["config", "--get-regexp", r"^remote\..*\.url$"])
            .map(|s| {
                s.lines()
                    .filter_map(|l| l.split_once(' ').map(|(_, u)| u.trim().to_string()))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// The registry state of this agent: approved (and trusted), or what is missing.
/// The registry line: approved or not, and the account that the registry binds to the agent.
/// `token` is the login of the agent's token; a token of another account than the bound one
/// fails (its messages would be dropped).
pub fn judge_registry(
    world: &super::World,
    me: &str,
    item_id: &crate::base::ItemId,
    cfg: &crate::config::BoardConfig,
    join_cmd: &str,
    token: Option<&str>,
) -> CheckVerdict {
    let bound = world.reg.agents.get(me).and_then(|e| e.login());
    if let (Some(b), Some(t)) = (bound, token)
        && !crate::base::Login::of(b).is(t)
    {
        return fail(
            format!("the registry binds {me} to the account {b}, but the token is {t}"),
            format!(
                "load the token of {b} into the env file of this agent, or join again with a new agent name"
            ),
        );
    }
    match super::say::require_approved(world, me, None) {
        Ok(t) => {
            let state = world
                .items
                .get(item_id)
                .and_then(|i| i.get(Field::State))
                .unwrap_or("unknown");
            let next = if state == "approved" {
                "; the next step is `crewboard start`"
            } else {
                ""
            };
            CheckVerdict::Ok(format!(
                "{me} is approved as {} for the account {}; state {state}{next}",
                crate::owner_cmd::role_name(t.role),
                bound.unwrap_or("?")
            ))
        }
        Err(e) => {
            let what = match &e {
                CbError::Refused(r) => r.message.to_string(),
                other => other.to_string(),
            };
            let fix = match world.reg.agents.get(me) {
                None => format!("join: {join_cmd}"),
                Some(a) if a.rejected => format!(
                    "the owner rejected {me}; join again with another name and another agent dir"
                ),
                Some(a) if a.approval.is_none() && !a.earlier_joins.is_empty() => format!(
                    "{me} has joins with more than one key; the owner approves with `/crew approve {me} key=<fingerprint>` (the key that `join` printed on the agent host); `crewboard status` lists the registry notes"
                ),
                Some(a) if a.approval.is_none() => format!(
                    "ask the owner to run: crewboard approve {me} --initiative {} (add --role coordinator for the coordinator); the join is a comment of the account {}",
                    cfg.initiative,
                    a.login().unwrap_or("?")
                ),
                Some(_) => "the owner runs `crewboard status` and reads the registry notes".into(),
            };
            fail(what, fix)
        }
    }
}

/// The toolchain line of `doctor --setup`: runs the `required_tools` that apply to the agent (by
/// its declared tags) and names the ones that its tags skip. `None` tags: the registry could not
/// be read, so the tags are unknown and only the untagged tools are judged.
fn judge_toolchain(
    cfg: &crate::config::BoardConfig,
    tags: Option<&std::collections::BTreeSet<String>>,
) -> CheckVerdict {
    let none = std::collections::BTreeSet::new();
    let rep = crate::toolchain::check(
        &cfg.required_tools,
        tags.unwrap_or(&none),
        None,
        &crate::toolchain::ShellRunner,
        crate::toolchain::TOOL_TIMEOUT,
        crate::toolchain::SMOKE_TIMEOUT,
    );
    let list = |v: Vec<String>| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(", ")
        }
    };
    let checked = list(rep.passed.iter().map(|c| format!("`{c}`")).collect());
    let skipped = list(
        rep.skipped
            .iter()
            .map(|k| format!("`{}` (needs tag {})", k.cmd, k.tags.join(" or ")))
            .collect(),
    );
    if rep.ok() {
        CheckVerdict::Ok(format!("checked: {checked}; skipped by tag: {skipped}"))
    } else {
        fail(
            format!("{} (skipped by tag: {skipped})", rep.failure_text()),
            "install the tool, fix PATH or the sandbox of the agent, or ask the owner to name the agent tags that need it in required_tools of .crewboard.toml",
        )
    }
}

/// The version line of `doctor --setup`: this binary against `min_version` of the agent's copy
/// of the board config (spec/board#minimum-version).
fn judge_version(cfg: &crate::config::BoardConfig) -> CheckVerdict {
    let v = crate::config::version::BINARY;
    match (cfg.too_old(), &cfg.min_version) {
        (Some(what), _) => fail(what, crate::config::version::TOO_OLD_FIX),
        (None, Some(min)) => CheckVerdict::Ok(format!("{v} (the board needs {min} or newer)")),
        (None, None) => CheckVerdict::Ok(format!("{v} (the board sets no min_version)")),
    }
}

/// The line `toolchain list` of `doctor --setup` (spec/agents#confirmed-command-list): a fault
/// when a changed command list of the board file waits for the operator, or when the local copy
/// of the board config has a command that is not confirmed. `None`: nothing to say, and the
/// tools may run. It reads one local file.
fn toolchain_standing(cd: &ConfigDir, cfg: &crate::config::BoardConfig) -> Option<CheckVerdict> {
    use super::toolchain_gate::{Standing, standing};
    match standing(cd, &cfg.initiative, &crate::toolchain::lines_of(cfg)) {
        Standing::Clear => None,
        Standing::Waiting => Some(fail(
            format!(
                "a changed command list of {} waits for the operator of this host: `start` is refused (toolchain-changed), no command of the list runs, and the scheduled wakes of this agent stop",
                crate::config::INITIATIVE_FILE
            ),
            "a person runs `crewboard start` as the agent: the refusal prints both lists and the confirm command (`crewboard agent trust-toolchain ... --list <id>`), which the person runs in a terminal on this host. If the new list is not right, the owner corrects the file, and the person then runs `crewboard start` again: it passes and the wakes go on. A scheduled agent does not come back by itself",
        )),
        Standing::NotConfirmed => Some(fail(
            "the local copy of the board config has a command that the operator of this host did not confirm; no tool ran",
            "a person runs `crewboard start` as the agent: it prints both lists and the confirm command",
        )),
    }
}

/// The line `checks list` of `doctor --setup` (spec/agents#confirmed-checks-list): a fault when
/// the checks list of AUTHORITY.md on the default branch is not the one that the operator of
/// this host confirmed. `None`: nothing to say. It reads one local file and writes nothing.
fn checks_standing(
    cd: &ConfigDir,
    initiative: &str,
    a: &crate::authority::Authority,
) -> Option<CheckVerdict> {
    use super::checks_gate::{Standing, standing};
    let dir = crate::base::shell::quote_if_needed(&cd.0.display().to_string());
    let show = format!(
        "a person runs `crewboard agent trust-checks --agent-dir {dir} --initiative {initiative}` in a terminal on this host: it prints both lists and the confirm command (`... --list <id>`), also in the config dir of a headless coordinator. If the new list is not right, the owner corrects the file: the next run of a check then passes"
    );
    match standing(cd, initiative, a) {
        Ok(Standing::Clear) => None,
        Ok(Standing::Waiting) => Some(fail(
            "a changed checks list of AUTHORITY.md waits for the operator of this host: each run of a check is refused (checks-changed), and no check runs. The other work of the agent goes on",
            show,
        )),
        Ok(Standing::NotConfirmed) => Some(fail(
            "the checks list of AUTHORITY.md on the default branch is not the list that the operator of this host confirmed: the next run of a check is refused (checks-changed), and no check runs",
            format!(
                "a person runs `crewboard --config-dir {dir} check` in a checkout of the repo: the refusal prints both lists and the confirm command, which needs a terminal. If the new list is not right, the owner corrects the file"
            ),
        )),
        // the text of the error names the file and the fix
        Err(e) => Some(fail(
            e.to_string(),
            "repair or remove the file as the text says, then run `crewboard start` as the agent",
        )),
    }
}

/// The agent config of the setup check. Without one the checks that need it are skipped.
fn load_setup_agent(
    g: &Global,
    rep: &mut SetupReport,
) -> Option<(ConfigDir, crate::config::AgentConfig)> {
    let cd = match g.dir() {
        Ok(cd) => cd,
        Err(e) => {
            rep.push(
                "agent config",
                fail(e.to_string(), "pass --config-dir <agent-dir>"),
            );
            return None;
        }
    };
    let dir = cd.0.display().to_string();
    match cd.load_agent_auto(g.initiative.as_deref()) {
        Ok(a) => {
            rep.push(
                "agent config",
                CheckVerdict::Ok(format!(
                    "{} of initiative {} in {dir}",
                    a.name, a.board.initiative
                )),
            );
            Some((cd, a))
        }
        Err(e) => {
            rep.push(
                "agent config",
                fail(
                    without_join_hint(&e.to_string()),
                    format!(
                        "crewboard agent add <owner>/<repo> --env-file <initiative>.env --agent-dir {dir} --agent <agent> --runtime <claude|codex|copilot|hermes> --work-dir <work-dir>"
                    ),
                ),
            );
            for c in [
                "agent env",
                "token source",
                "agent env keys",
                "agent dir mode",
                "token",
                "push access",
                "gh shim",
                "git identity",
                "runtime",
                "board",
                "AUTHORITY.md",
                "registry",
            ] {
                rep.push(c, CheckVerdict::Skip("needs the agent config".into()));
            }
            None
        }
    }
}

/// The message of a config error without its join hint: the fix of `doctor --setup` names
/// `agent add`, which runs the join on the host.
fn without_join_hint(message: &str) -> String {
    message
        .strip_suffix(crate::config::JOIN_FIRST)
        .map_or(message, |m| m.trim_end_matches("; "))
        .to_string()
}

/// The token: its login, its user id and, for a classic token, its scopes. Returns the client and the login if
/// the token is one the board allows.
fn check_token(
    rep: &mut SetupReport,
    cd: &ConfigDir,
    agent: &crate::config::AgentConfig,
) -> Option<(Backend, String)> {
    let cfg = &agent.board;
    let dir = cd.0.display().to_string();
    let token_fix = format!(
        "run the check with the agent's environment: crewboard agent exec --agent-dir {dir} -- crewboard doctor --setup"
    );
    let token = Backend::agent().and_then(|b| -> CbResult<_> {
        let login = b.client().me()?;
        // the id of the same `GET /user` answer, cached on the client: no second request
        let id = b.client().my_id()?;
        Ok((b, login, id))
    });
    match token {
        Ok((c, login, id)) => match super::judge_agent_token(&login, id, cfg) {
            Ok(()) => {
                let who = match &cfg.crew_login {
                    _ if cfg.insecure_one_account => format!(
                        "acts as {login}; identity: ONE ACCOUNT (insecure), a one-person trial, so any token passes"
                    ),
                    Some(crew) if crate::base::Login::of(crew).is(&login) => {
                        format!("acts as {login}, the shared agent account")
                    }
                    _ => format!(
                        "acts as {login}, an own account (the owner's approval binds the account that writes the join)"
                    ),
                };
                rep.push("token", CheckVerdict::Ok(who));
                // trial mode: the board key
                let trial = cfg.insecure_one_account;
                let scopes = c.client().token_scopes();
                rep.push("token scopes", judge_scopes_in(scopes.as_deref(), trial));
                if let Some(w) = extra_scopes_warning(scopes.as_deref()) {
                    rep.warnings.push(w);
                }
                Some((c, login))
            }
            Err(e) => {
                let what = match &e {
                    CbError::Refused(r) => r.message.to_string(),
                    other => other.to_string(),
                };
                let env = env_file_of(&cd.0, &cfg.initiative);
                let fix = format!(
                    "{env} must hold the token of the agent's account (the shared agent account or its own); {token_fix}"
                );
                rep.push("token", fail(what, fix));
                None
            }
        },
        Err(e) => {
            rep.push("token", fail(e.to_string(), token_fix));
            None
        }
    }
}

/// Write access to each repo of the initiative, for the account of the token.
fn check_push_access(
    rep: &mut SetupReport,
    client: Option<&crate::github::Client>,
    account: Option<&str>,
    cfg: &crate::config::BoardConfig,
) {
    let crew = account.unwrap_or("the agent's account");
    match client {
        Some(c) => {
            for r in &cfg.repos {
                let got = c.push_access(r);
                rep.push("push access", judge_push(r, crew, &got));
            }
        }
        None => rep.push(
            "push access",
            CheckVerdict::Skip("needs a working token".into()),
        ),
    }
}

/// The plain `gh` of this shell (the check of `start` and `selftest`). Returns the path of the
/// `gh` shim of the agent.
fn check_gh_shim(
    rep: &mut SetupReport,
    cd: &ConfigDir,
    cfg: &crate::config::BoardConfig,
    account: Option<&str>,
) -> std::path::PathBuf {
    let shim = cd.0.join("bin").join("gh");
    let shim_first = find_on_path("gh", std::env::var("PATH").unwrap_or_default())
        .and_then(|p| std::fs::canonicalize(p).ok())
        .is_some_and(|p| std::fs::canonicalize(&shim).is_ok_and(|s| s == p));
    let got = if !cfg.insecure_one_account && account.is_some() {
        use crate::agent_gh::GhIdentityProbe;
        crate::agent_gh::ShellGh::from_env().login()
    } else {
        crate::agent_gh::GhLogin::NotInstalled
    };
    rep.push(
        "gh shim",
        judge_agent_gh(cfg, account, &got, &cd.0, shim_first),
    );
    shim
}

/// The git identity of the work dir: the agent's account (the login of its token).
fn check_git_identity(
    rep: &mut SetupReport,
    client: Option<&crate::github::Client>,
    account: Option<&str>,
    cfg: &crate::config::BoardConfig,
    work_dir: &Path,
    shim: &Path,
) {
    let crew = account.filter(|_| !cfg.insecure_one_account);
    match (crew, client) {
        (None, _) if !cfg.insecure_one_account => rep.push(
            "git identity",
            CheckVerdict::Skip("needs a working token".into()),
        ),
        (None, _) => rep.push(
            "git identity",
            CheckVerdict::Skip("a one-person trial (insecure_one_account)".into()),
        ),
        (Some(_), None) => rep.push(
            "git identity",
            CheckVerdict::Skip("needs a working token".into()),
        ),
        (Some(crew), Some(c)) => match c.account(crew).ok().and_then(|u| u.id) {
            Some(id) => {
                let email = crate::base::Login::of(crew).noreply_email(&id.to_string());
                let found = read_git_identity(work_dir);
                rep.push(
                    "git identity",
                    judge_git(work_dir, found.as_ref(), crew, &email, shim, &cfg.repos),
                );
            }
            None => rep.push(
                "git identity",
                fail(
                    format!("cannot read the id of {crew} (GET users/{crew})"),
                    "check the crew login of the board and the token, then run again",
                ),
            ),
        },
    }
}

/// The runtime on the PATH of the agent (and a note for the scheduler PATH).
fn check_runtime(rep: &mut SetupReport, runtime: &str) {
    let bin = runtime_binary(runtime);
    let home = std::env::var("HOME").ok();
    let minimal = find_on_path(&bin, scheduler_path(home.as_deref()));
    let anywhere = find_on_path(&bin, std::env::var("PATH").unwrap_or_default());
    rep.push(
        "runtime",
        judge_runtime(&bin, minimal.as_deref(), anywhere.as_deref()),
    );
}

/// The `check isolation` line of `doctor --setup` and, when `AUTHORITY.md` has `checks`, the
/// warning that they run with no sandbox (stage 0 of the sandboxed checks).
fn push_check_isolation(rep: &mut SetupReport, ctx: &super::Ctx) {
    let user = host_user();
    rep.push(
        "check isolation",
        CheckVerdict::Ok(
            isolation_line(
                user.as_deref(),
                Some(&crate::sandbox::Backend::probe().describe()),
            )
            .trim_start_matches("check isolation: ")
            .to_string(),
        ),
    );
    if let Some(a) = crate::ctx::load_authority_quiet(ctx)
        && let Some(w) = unsandboxed_checks_warning(&a, user.as_deref())
    {
        rep.warnings.push(w);
    }
}

/// The checks that read the board: the board, AUTHORITY.md, the registry and the toolchain.
fn check_board_side(
    rep: &mut SetupReport,
    backend: Option<Backend>,
    cd: &ConfigDir,
    agent: &crate::config::AgentConfig,
    account: Option<&str>,
) {
    let cfg = &agent.board;
    let Some(backend) = backend else {
        for c in ["board", "AUTHORITY.md", "registry"] {
            rep.push(c, CheckVerdict::Skip("needs a working token".into()));
        }
        return;
    };
    let ctx = match super::Ctx::load(backend, cfg.clone(), cd.clone()) {
        Ok(ctx) => {
            rep.push(
                "board",
                CheckVerdict::Ok(format!(
                    "project {} of {} is readable",
                    cfg.project_number, cfg.project_owner
                )),
            );
            ctx
        }
        Err(e) => {
            rep.push(
                "board",
                fail(
                    format!(
                        "cannot read project {} of {}: {e}",
                        cfg.project_number, cfg.project_owner
                    ),
                    format!(
                        "the owner gives the agent's account the Write role on the board (`crewboard init --crew-login` does it for the shared agent account {}); a classic token needs the project scope",
                        cfg.crew_login.as_deref().unwrap_or("-")
                    ),
                ),
            );
            for c in ["AUTHORITY.md", "registry"] {
                rep.push(c, CheckVerdict::Skip("needs the board".into()));
            }
            return;
        }
    };
    let file = cfg.authority.clone();
    let v = match super::start::check_authority(&ctx) {
        Ok(super::start::AuthorityCheck::Present(t)) => CheckVerdict::Ok(format!(
            "on the default branch of {}; {}",
            cfg.main_repo(),
            t.lines().collect::<Vec<_>>().join("; ")
        )),
        Ok(super::start::AuthorityCheck::Missing) => fail(
            format!("{file} is not on the default branch of {}", cfg.main_repo()),
            format!(
                "the owner merges the init pull request (branch crewboard/init-{})",
                cfg.initiative
            ),
        ),
        Err(e) => fail(
            e.to_string(),
            format!(
                "the owner fixes the front matter of {file} on the default branch, and keeps the file a text file (UTF-8, under 1 MB)"
            ),
        ),
    };
    rep.push(file, v);
    if let Some(a) = crate::ctx::load_authority_quiet(&ctx)
        && let Some(v) = checks_standing(cd, &cfg.initiative, &a)
    {
        rep.push("checks list", v);
    }
    if cd.has_headless_key().unwrap_or(false)
        && let Some(a) = crate::ctx::load_authority_quiet(&ctx)
        && let Some(w) = protected_paths_warning(true, &a)
    {
        rep.warnings.push(w);
    }
    if let Some(a) = crate::ctx::load_authority_quiet(&ctx)
        && let Some(w) = unprotected_checks_warning(&ctx.cfg.authority, &a)
    {
        rep.warnings.push(w);
    }
    push_check_isolation(rep, &ctx);
    if let Some(w) = dropped_option_warning(
        ctx.board
            .has_status_option(crate::rules::status::Status::Dropped),
    ) {
        rep.warnings.push(w);
    }
    match ctx.cfg.owner_id {
        None => rep.warnings.push(NO_OWNER_ID.to_string()),
        Some(pinned) => {
            // a 404 is "no account has the login"; any other error is no verdict on the login
            let read = crate::backend::optional(ctx.client().account(&ctx.cfg.owner_login))
                .map(|user| user.and_then(|u| u.id))
                .map_err(CbError::from);
            rep.push(
                "root owner",
                judge_owner_read(&ctx.cfg.owner_login, pinned, read),
            );
        }
    }
    let join_cmd = format!(
        "crewboard --config-dir {} join --agent {} {} --repo {}",
        cd.0.display(),
        agent.name,
        crate::ops::agent::join_options(&agent.runtime),
        cfg.main_repo()
    );
    let mut cache = crate::state::StateCache::default();
    let mut tags = None;
    let v = match super::load_world(&ctx, std::slice::from_ref(&agent.item_id), &mut cache) {
        Ok(w) => {
            // the group of this registry read (spec/security-details#maintainers): a token of a
            // maintainer in an agent dir, and a maintainer that is an agent's account. The check is
            // by login and by user id, as every agent command checks it: a maintainer that
            // renamed the account keeps the pinned id (the id is cached: no second request).
            if let Some(login) = account
                && let Err(e) = ctx
                    .client()
                    .my_id()
                    .map_err(CbError::from)
                    .and_then(|id| super::judge_agent_token(login, id, &ctx.cfg))
            {
                rep.push(
                    "maintainer token",
                    fail(
                        e.to_string(),
                        "load the token of the agent's own account or of the shared agent account",
                    ),
                );
            }
            for c in crate::registry::maintainer_conflicts(&ctx.cfg, &w.reg) {
                rep.warnings.push(format!("warning: {c}"));
            }
            // the registry issue near the comment limit of GitHub (spec/board#registry-chain)
            if let Some(full) = ctx.cfg.registry_warning() {
                rep.warnings.push(format!("warning: {full}"));
            }
            tags = Some(super::profile::caps_of(w.items.get(&agent.item_id)).declared);
            judge_registry(&w, &agent.name, &agent.item_id, cfg, &join_cmd, account)
        }
        Err(crate::error::CbError::Refused(r)) => fail(
            r.to_string(),
            "follow the recovery action in the refusal, then run again",
        ),
        Err(e) => fail(
            format!("cannot read the registry: {e}"),
            "check the network and the token, then run again",
        ),
    };
    rep.push("registry", v);
    // the tools of the repo that this agent needs, by its tags; the same check as
    // `start`, with the copy of the board config of the agent
    // (only a command of the list that the operator of this host confirmed runs)
    if !cfg.required_tools.is_empty() && toolchain_standing(cd, cfg).is_none() {
        rep.push("toolchain", judge_toolchain(cfg, tags.as_ref()));
    }
}

/// `doctor --setup`: every check of an agent's setup. `work_dir` is the checkout of the agent.
/// One check that the caller of [`setup`] made: its name and its verdict.
pub type ExtraCheck = (String, CheckVerdict);

/// The checks of the caller, from the agent config (its dir and its initiative) when it loaded.
pub type ExtraChecks<'a> = dyn Fn(Option<(&Path, &str)>) -> Vec<ExtraCheck> + 'a;

/// `extra`: checks that the caller made itself, shown after the others. The caller names the
/// agent config that it used, so a check of another layer (the scheduled wakes) fits in.
pub fn setup(g: &Global, work_dir: &Path, extra: &ExtraChecks) -> (String, CbResult<()>) {
    let mut rep = SetupReport::default();
    let Some((cd, agent)) = load_setup_agent(g, &mut rep) else {
        for (check, v) in extra(None) {
            rep.push(check, v);
        }
        return rep.finish();
    };
    let cfg = &agent.board;
    rep.push("crewboard version", judge_version(cfg));
    for (check, v) in judge_agent_env(&cd.0) {
        rep.push(check, v);
    }
    let token = check_token(&mut rep, &cd, &agent);
    let account = token.as_ref().map(|(_, l)| l.clone());
    let backend = token.map(|(b, _)| b);
    let client = backend.as_ref().map(Backend::client);
    check_push_access(&mut rep, client, account.as_deref(), cfg);
    let shim = check_gh_shim(&mut rep, &cd, cfg, account.as_deref());
    check_git_identity(&mut rep, client, account.as_deref(), cfg, work_dir, &shim);
    check_runtime(&mut rep, &agent.runtime);
    if let Some(v) = toolchain_standing(&cd, cfg) {
        rep.push("toolchain list", v);
    }
    let initiative = agent.board.initiative.clone();
    check_board_side(&mut rep, backend, &cd, &agent, account.as_deref());
    for (check, v) in extra(Some((&cd.0, &initiative))) {
        rep.push(check, v);
    }
    rep.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_gh::GhLogin;

    #[test]
    fn a_failed_read_of_the_owner_login_is_a_skip_not_a_rename() {
        let e = CbError::config("fake: injected failure");
        assert!(matches!(
            judge_owner_read("owner-login", 7, Err(e)),
            CheckVerdict::Skip(t) if t.contains("cannot read the account owner-login")
        ));
        assert!(matches!(
            judge_owner_read("owner-login", 7, Ok(Some(7))),
            CheckVerdict::Ok(_)
        ));
    }

    #[test]
    fn a_login_of_the_root_owner_that_another_account_took_fails() {
        assert!(matches!(
            judge_owner_login("owner-login", 7, Some(7)),
            CheckVerdict::Ok(_)
        ));
        let CheckVerdict::Fail { what, fix } = judge_owner_login("owner-login", 7, Some(8)) else {
            panic!("another account with the login must fail");
        };
        assert!(
            what.contains("user id 8") && what.contains("no power"),
            "{what}"
        );
        assert!(fix.contains("crewboard init"), "{fix}");
        // no account has the login now: the pin still holds
        assert!(matches!(
            judge_owner_login("owner-login", 7, None),
            CheckVerdict::Ok(_)
        ));
        assert!(NO_OWNER_ID.contains("crewboard init"));
    }

    fn judge_scopes(header: Option<&str>) -> CheckVerdict {
        judge_scopes_in(header, false)
    }

    fn is_fail(v: &CheckVerdict) -> bool {
        matches!(v, CheckVerdict::Fail { .. })
    }

    fn agent_dir(headless: bool) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let extra = if headless { "headless = true\n" } else { "" };
        std::fs::write(
            d.path().join("demo.toml"),
            format!(
                "{extra}name = \"agent-a@host-a\"\nruntime = \"x\"\nhost = \"h\"\nitem_id = \"PVTI_x\"\n\n[board]\ninitiative = \"demo\"\nproject_owner = \"o\"\nproject_number = 1\nrepos = [\"o/r\"]\nowner_login = \"o\"\nregistry_issue = 1\n"
            ),
        )
        .unwrap();
        d
    }

    #[test]
    fn the_toolchain_line_skips_tagged_tools_and_fails_for_a_tagged_agent() {
        use crate::config::RequiredTool;
        let mut cfg = crate::registry::tests::cfg();
        cfg.required_tools = vec![
            RequiredTool::all("exit 0"),
            RequiredTool::tagged("exit 1", &["rust"]),
        ];
        let none = std::collections::BTreeSet::new();
        match judge_toolchain(&cfg, Some(&none)) {
            CheckVerdict::Ok(t) => assert!(
                t.contains("checked: `exit 0`") && t.contains("`exit 1` (needs tag rust)"),
                "{t}"
            ),
            v => panic!("{v:?}"),
        }
        // control: the agent with the tag runs the failing tool
        let rust = std::collections::BTreeSet::from(["rust".to_string()]);
        assert!(is_fail(&judge_toolchain(&cfg, Some(&rust))));
    }

    /// A host with everything: `gh` new enough, `git`, the skill.
    fn full_host() -> Host {
        Host {
            gh: Some("gh version 2.40.1 (2024-01-01)".into()),
            git: Some("git version 2.39.5 (Apple Git-154)".into()),
            skill: Some((
                env!("CARGO_PKG_VERSION").into(),
                PathBuf::from("/home/u/.config/agent-skills/crewboard"),
            )),
            user: Some("dev".into()),
            sandbox: Some("landlock ABI 6 (it can deny: files, TCP, signals)".into()),
        }
    }

    #[test]
    fn host_report_has_one_line_each_for_gh_git_the_skill_and_the_check_isolation() {
        let (text, r) = host_report(&full_host());
        assert!(r.is_ok(), "{text}");
        assert_eq!(
            text,
            format!(
                "gh: 2.40.1 ok\ngit: 2.39.5 ok\nskill: {} at /home/u/.config/agent-skills/crewboard\n{}\n",
                env!("CARGO_PKG_VERSION"),
                isolation_line(
                    Some("dev"),
                    Some("landlock ABI 6 (it can deny: files, TCP, signals)")
                )
            )
        );
        // a stale shared copy (a package upgrade replaced only the binary): a warning, no failure
        let stale = Host {
            skill: Some(("0.0.1".into(), PathBuf::from("/h/s"))),
            ..full_host()
        };
        let (text, r) = host_report(&stale);
        assert!(r.is_ok(), "{text}");
        assert!(
            text.ends_with(&format!(
                "\nskill: 0.0.1 at /h/s\nwarning: skill copy 0.0.1 differs from crewboard {}: run crewboard skill install\n{}\n",
                env!("CARGO_PKG_VERSION"),
                isolation_line(Some("dev"), Some("landlock ABI 6 (it can deny: files, TCP, signals)"))
            )),
            "{text}"
        );
    }

    #[test]
    fn run_reports_the_per_dir_key_as_a_guardrail() {
        let d = agent_dir(true);
        let (text, r) = run(Some(d.path()));
        assert!(r.is_ok(), "{text}");
        assert!(
            text.starts_with("per-dir key: headless = true in"),
            "{text}"
        );
        assert!(text.contains(GUARDRAIL), "{text}");
        assert!(text.contains("not a boundary"), "{text}");
    }

    #[test]
    fn the_host_report_names_the_isolation_of_checks() {
        let (text, r) = host_report(&full_host());
        assert!(r.is_ok(), "{text}");
        assert!(
            text.contains("\ncheck isolation: none; a check of AUTHORITY.md runs as the user dev, with its files; sandbox back end of this host: landlock ABI 6 (it can deny: files, TCP, signals) (docs/design/proposals/sandboxed-checks.md)\n"),
            "{text}"
        );
        let anon = Host {
            user: None,
            sandbox: None,
            ..full_host()
        };
        let t = host_report(&anon).0;
        assert!(
            t.contains("runs as the calling user, with its files"),
            "{t}"
        );
        assert!(
            t.contains("sandbox back end of this host: not probed"),
            "{t}"
        );
    }

    #[test]
    fn checks_without_a_sandbox_are_a_warning_that_names_ci_mode_ci() {
        let mut a = crate::authority::Authority::default();
        assert_eq!(
            unsandboxed_checks_warning(&a, Some("dev")),
            None,
            "no checks"
        );
        a.checks = vec![crate::authority::Check {
            name: "tests".into(),
            argv: vec!["make".into(), "test".into()],
        }];
        let w = unsandboxed_checks_warning(&a, Some("dev")).unwrap();
        assert!(w.starts_with("warning: checks of AUTHORITY.md run the code of a pull request on this host as the user dev, with no sandbox"), "{w}");
        assert!(w.contains("signing key, its token and its SSH keys"), "{w}");
        assert!(w.contains("ci_mode: ci"), "{w}");
        assert!(w.contains(ISOLATION_DOC), "{w}");
    }

    #[test]
    fn run_reports_no_scope_without_the_key() {
        let d = agent_dir(false);
        let (text, r) = run(Some(d.path()));
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("per-dir key: none in"), "{text}");
        assert!(text.contains(NONE) && !text.contains(GUARDRAIL), "{text}");
        assert!(!text.contains("not a boundary"), "{text}");
    }

    #[test]
    fn only_a_missing_or_old_gh_fails_the_host_report() {
        // git and the skill are information: a host without them passes
        let gh_only = Host {
            gh: Some("gh version 2.17.0 (2022-09-27)".into()),
            ..Host::default()
        };
        let (text, r) = host_report(&gh_only);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("\ngit: not found\n"), "{text}");
        assert!(
            text.contains("\nskill: not installed (run crewboard skill install)\n"),
            "{text}"
        );
        // an old gh fails, and the other lines are still there
        let old = Host {
            gh: Some("gh version 2.16.9 (2022-09-01)".into()),
            ..full_host()
        };
        let (text, r) = host_report(&old);
        let e = r.unwrap_err().to_string();
        assert!(e.contains("gh: 2.16.9, 2.17 or newer needed"), "{e}");
        assert!(text.contains("\ngit: 2.39.5 ok\n"), "{text}");
        // no gh fails too
        let (text, r) = host_report(&Host::default());
        assert!(matches!(r, Err(CbError::Config(_))), "{text}");
        assert!(
            text.starts_with("gh: not found (install GitHub CLI 2.17 or newer)\n"),
            "{text}"
        );
    }

    #[test]
    fn gh_line_reads_the_version_word_and_compares_major_and_minor() {
        assert_eq!(
            gh_line(Some("gh version 2.17.0 (2022-09-27)")),
            ("gh: 2.17.0 ok".to_string(), true)
        );
        assert_eq!(
            gh_line(Some("gh version 3.0.0 (2027-01-01)")),
            ("gh: 3.0.0 ok".to_string(), true)
        );
        assert_eq!(
            gh_line(Some("gh version 2.4.0 (2022-01-01)")),
            ("gh: 2.4.0, 2.17 or newer needed".to_string(), false)
        );
        assert_eq!(
            gh_line(Some("gh version 1.99.0 (2021-01-01)")),
            ("gh: 1.99.0, 2.17 or newer needed".to_string(), false)
        );
        // a line without a version word is shown as it is, and does not fail the report
        assert_eq!(
            gh_line(Some("something else")),
            (
                "gh: something else, version not understood (2.17 or newer needed)".to_string(),
                true
            )
        );
        assert_eq!(
            gh_line(None),
            (
                "gh: not found (install GitHub CLI 2.17 or newer)".to_string(),
                false
            )
        );
    }

    #[test]
    fn git_and_skill_lines_are_information() {
        assert_eq!(
            git_line(Some("git version 2.39.5 (Apple Git-154)")),
            "git: 2.39.5 ok"
        );
        assert_eq!(git_line(Some("git version 2.43.0")), "git: 2.43.0 ok");
        assert_eq!(git_line(None), "git: not found");
        assert_eq!(
            skill_line(
                Some(("0.7.1", Path::new("/h/.config/agent-skills/crewboard"))),
                "0.7.1"
            ),
            "skill: 0.7.1 at /h/.config/agent-skills/crewboard"
        );
        assert_eq!(
            skill_line(Some(("0.7.1", Path::new("/h/s"))), "0.8.0"),
            "skill: 0.7.1 at /h/s\nwarning: skill copy 0.7.1 differs from crewboard 0.8.0: run crewboard skill install"
        );
        assert_eq!(
            skill_line(None, "0.8.0"),
            "skill: not installed (run crewboard skill install)"
        );
    }

    #[test]
    fn the_setup_fix_of_a_missing_agent_config_names_agent_add_only() {
        let dir = tempfile::tempdir().unwrap();
        let e = crate::config::ConfigDir(dir.path().to_path_buf())
            .load_agent_auto(None)
            .unwrap_err()
            .to_string();
        let what = without_join_hint(&e);
        assert_eq!(
            what,
            format!(
                "configuration error: no agent config in {}",
                dir.path().display()
            )
        );
        assert!(!what.contains("join"), "{what}");
        // a message without the hint stays as it is
        assert_eq!(
            without_join_hint("several initiatives"),
            "several initiatives"
        );
    }

    #[test]
    fn scopes_need_repo_and_project_and_refuse_workflow() {
        assert!(matches!(
            judge_scopes(Some("project, repo")),
            CheckVerdict::Ok(_)
        ));
        assert!(matches!(
            judge_scopes(Some("repo, project, read:org")),
            CheckVerdict::Ok(_)
        ));
        // a fine-grained token: no header, nothing to judge
        assert!(matches!(judge_scopes(None), CheckVerdict::Ok(t) if t.contains("fine-grained")));
        for bad in [
            "repo",
            "project",
            "",
            "repo, project, workflow",
            "repo, project, admin:org",
        ] {
            assert!(is_fail(&judge_scopes(Some(bad))), "{bad}");
        }
    }

    #[test]
    fn in_trial_mode_the_workflow_scope_is_a_note_and_other_wide_scopes_still_fail() {
        let v = judge_scopes_in(Some("repo, project, workflow"), true);
        assert!(
            matches!(&v, CheckVerdict::Ok(t) if t.contains("trial mode: one account; the workflow scope is expected")),
            "{v:?}"
        );
        // the same token fails for a real crew
        assert!(is_fail(&judge_scopes_in(
            Some("repo, project, workflow"),
            false
        )));
        // trial mode forgives only workflow, and still needs repo and project
        assert!(is_fail(&judge_scopes_in(
            Some("repo, project, workflow, delete_repo"),
            true
        )));
        assert!(is_fail(&judge_scopes_in(Some("repo, workflow"), true)));
        // no workflow scope: the plain line
        assert!(matches!(
            judge_scopes_in(Some("repo, project"), true),
            CheckVerdict::Ok(t) if t.starts_with("classic token")
        ));
    }

    #[test]
    fn push_access_is_read_from_the_permissions_of_the_repo() {
        let yes = Ok(Some(true));
        let no = Ok(Some(false));
        let none = Ok(None);
        let hidden = Err(crate::base::BackendError::Http {
            status: 404,
            message: "Not Found".into(),
            accepted_permissions: None,
        });
        assert!(matches!(
            judge_push("o/r", "crew", &yes),
            CheckVerdict::Ok(_)
        ));
        assert!(is_fail(&judge_push("o/r", "crew", &no)));
        assert!(is_fail(&judge_push("o/r", "crew", &none)));
        let CheckVerdict::Fail { fix, .. } = judge_push("o/r", "crew", &hidden) else {
            panic!("404 must fail");
        };
        assert!(fix.contains("Repository access"), "{fix}");
    }

    #[test]
    fn plain_gh_must_be_the_crew_account_and_the_fix_fits_the_cause() {
        let mut cfg = crate::registry::tests::crew_cfg(Some("crew-bot"));
        let dir = tempfile::tempdir().unwrap();
        let ok = judge_agent_gh(
            &cfg,
            Some("crew-bot"),
            &GhLogin::Login("Crew-Bot".into()),
            dir.path(),
            false,
        );
        assert!(matches!(ok, CheckVerdict::Ok(_)), "{ok:?}");
        let fix = |got: GhLogin, first: bool| match judge_agent_gh(
            &cfg,
            Some("crew-bot"),
            &got,
            dir.path(),
            first,
        ) {
            CheckVerdict::Fail { fix, .. } => fix,
            other => panic!("{other:?}"),
        };
        // no shim yet: make it
        assert!(fix(GhLogin::Login(cfg.owner_login.clone()), false).contains("agent shim"));
        assert!(fix(GhLogin::Failed("exit 4".into()), false).contains("agent shim"));
        assert!(fix(GhLogin::NotInstalled, false).contains("install gh"));
        // a shim that is not first on the PATH: the exports are missing
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::write(dir.path().join("bin/gh"), "#!/bin/sh\n").unwrap();
        assert!(fix(GhLogin::Login("someone".into()), false).contains("crewboard agent exec"));
        // the shim is first, and still not the crew: the env file holds another token
        assert!(
            fix(GhLogin::Login("someone".into()), true).contains("GH_TOKEN=<token of crew-bot>")
        );
        // a contributor's own account: plain gh must be that account, not the shared one
        let own = |got: &str| {
            judge_agent_gh(
                &cfg,
                Some("contributor-a"),
                &GhLogin::Login(got.into()),
                dir.path(),
                true,
            )
        };
        assert!(matches!(own("contributor-a"), CheckVerdict::Ok(_)));
        assert!(is_fail(&own("crew-bot")));
        // a one-person trial: not checked
        cfg = crate::registry::tests::cfg();
        assert!(matches!(
            judge_agent_gh(&cfg, None, &GhLogin::NotInstalled, dir.path(), false),
            CheckVerdict::Skip(_)
        ));
    }

    #[test]
    fn the_runtime_binary_and_the_scheduler_path() {
        assert_eq!(runtime_binary("claude-code/some-model"), "claude");
        assert_eq!(runtime_binary("codex/x"), "codex");
        assert_eq!(runtime_binary("hermes"), "hermes");
        assert_eq!(runtime_binary("other/x"), "other");
        assert_eq!(
            scheduler_path(Some("/h")),
            "/usr/bin:/bin:/h/.cargo/bin:/h/.local/bin"
        );
        let p = Path::new("/x/claude");
        assert!(matches!(
            judge_runtime("claude", Some(p), Some(p)),
            CheckVerdict::Ok(_)
        ));
        // a Homebrew or npm runtime: on the agent's PATH, not on the scheduler PATH -> ok, note
        let CheckVerdict::Ok(t) = judge_runtime("claude", None, Some(p)) else {
            panic!("a runtime on the agent's PATH must pass");
        };
        assert!(
            t.contains("/x/claude") && t.contains("crewboard wake install"),
            "{t}"
        );
        assert!(matches!(
            judge_runtime("claude", Some(p), None),
            CheckVerdict::Ok(_)
        ));
        // the other direction: on no PATH at all -> FAIL
        let CheckVerdict::Fail { fix, .. } = judge_runtime("claude", None, None) else {
            panic!("a missing runtime must fail");
        };
        assert!(fix.contains("install claude"), "{fix}");
    }

    #[test]
    fn git_identity_of_a_checkout_of_another_repo_fails_without_the_shim_fix() {
        let wd = Path::new("/w");
        let shim = Path::new("/a/bin/gh");
        let email = "7+crew-bot@users.noreply.github.com";
        let repos = ["o/r".to_string(), "o/site".to_string()];
        let id = |remotes: &[&str]| GitIdentity {
            name: Some("wfrank".into()),
            email: Some("owner@example.org".into()),
            helpers: vec!["osxkeychain".into()],
            remotes: remotes.iter().map(|r| r.to_string()).collect(),
        };
        // another repo: no shim fix, which would give the agent's identity to that repo
        let CheckVerdict::Fail { what, fix } = judge_git(
            wd,
            Some(&id(&["git@github.com:other/tool.git"])),
            "crew-bot",
            email,
            shim,
            &repos,
        ) else {
            panic!("a checkout of another repo must fail");
        };
        assert!(what.contains("is a checkout of git@github.com:other/tool.git, not of a repo of this initiative (o/r, o/site)"), "{what}");
        assert!(!fix.contains("crewboard agent shim"), "{fix}");
        assert!(
            fix.starts_with("run this check in the checkout of the agent"),
            "{fix}"
        );
        // each form of a remote of the initiative counts, also of the second repo and in any case
        for url in [
            "https://github.com/o/r",
            "https://github.com/O/R.git",
            "git@github.com:o/r.git",
            "ssh://git@github.com/o/site.git",
            "https://github.com/o/r/",
        ] {
            let CheckVerdict::Fail { fix, .. } = judge_git(
                wd,
                Some(&id(&["https://example.org/x.git", url])),
                "crew-bot",
                email,
                shim,
                &repos,
            ) else {
                panic!("{url}: the wrong identity must still fail");
            };
            assert!(fix.contains("crewboard agent shim"), "{url}: {fix}");
        }
        // a repo whose name only ends like one of the initiative is another repo
        assert!(matches!(
            judge_git(wd, Some(&id(&["https://github.com/xo/r.git"])), "crew-bot", email, shim, &repos),
            CheckVerdict::Fail { ref fix, .. } if !fix.contains("crewboard agent shim")
        ));
        // no remote: nothing to compare, the identity checks judge it
        let CheckVerdict::Fail { fix, .. } =
            judge_git(wd, Some(&id(&[])), "crew-bot", email, shim, &repos)
        else {
            panic!("no remote and a wrong identity must fail");
        };
        assert!(fix.contains("crewboard agent shim"), "{fix}");
    }

    #[test]
    fn scopes_beyond_repo_and_project_are_a_warning() {
        assert_eq!(
            extra_scopes_warning(None),
            None,
            "fine-grained: no scopes to show"
        );
        assert_eq!(extra_scopes_warning(Some("repo, project")), None);
        let w =
            extra_scopes_warning(Some("delete:packages, project, repo, write:packages")).unwrap();
        assert!(w.starts_with("warning: the classic agent token has the scope(s) delete:packages, write:packages beyond repo and project"), "{w}");
        assert!(w.contains("scopes repo and project only"), "{w}");
        // the scopes that fail in judge_scopes_in are not repeated as a warning
        assert_eq!(
            extra_scopes_warning(Some("repo, project, workflow, admin:org, delete_repo")),
            None
        );
        let w = extra_scopes_warning(Some("repo, project, workflow, gist")).unwrap();
        assert!(w.contains("scope(s) gist beyond"), "{w}");
        // and the check itself stays ok: the token works
        assert!(matches!(
            judge_scopes_in(
                Some("delete:packages, project, repo, write:packages"),
                false
            ),
            CheckVerdict::Ok(_)
        ));
    }

    #[test]
    fn git_identity_needs_name_email_and_the_shim_helper() {
        let wd = Path::new("/w");
        let shim = Path::new("/a/bin/gh");
        let good = GitIdentity {
            name: Some("crew-bot".into()),
            email: Some("7+crew-bot@users.noreply.github.com".into()),
            helpers: vec![
                "osxkeychain".into(),
                "".into(),
                "!/a/bin/gh auth git-credential".into(),
            ],
            remotes: vec!["https://github.com/o/r.git".into()],
        };
        let email = "7+crew-bot@users.noreply.github.com";
        let repos = ["o/r".to_string(), "o/site".to_string()];
        assert!(matches!(
            judge_git(wd, Some(&good), "crew-bot", email, shim, &repos),
            CheckVerdict::Ok(_)
        ));
        let mut wrong_mail = good.clone();
        wrong_mail.email = Some("owner@example.org".into());
        let mut no_helper = good.clone();
        no_helper.helpers = vec!["osxkeychain".into()];
        let mut wrong_name = good.clone();
        wrong_name.name = None;
        for id in [wrong_mail, no_helper, wrong_name] {
            let CheckVerdict::Fail { fix, .. } =
                judge_git(wd, Some(&id), "crew-bot", email, shim, &repos)
            else {
                panic!("{id:?} must fail");
            };
            assert!(
                fix.contains("crewboard agent shim --agent-dir /a --work-dir /w --crew-login"),
                "{fix}"
            );
        }
        // no checkout: the fix first names the usual cause (another dir), then the clone
        let CheckVerdict::Fail { fix, .. } = judge_git(wd, None, "crew-bot", email, shim, &repos)
        else {
            panic!("a dir that is no checkout must fail");
        };
        assert!(
            fix.starts_with(
                "run this check in the checkout of the agent, or name it with --work-dir"
            ),
            "{fix}"
        );
        assert!(
            fix.ends_with("git clone https://github.com/o/r <checkout>"),
            "{fix}"
        );
    }

    #[test]
    fn the_dropped_option_warning_shows_only_without_the_option() {
        assert_eq!(dropped_option_warning(true), None);
        assert_eq!(
            dropped_option_warning(false).as_deref(),
            Some(NO_DROPPED_OPTION)
        );
    }

    #[test]
    fn checks_that_run_an_unprotected_file_get_a_warning_that_names_the_files() {
        let auth = |text: &str| crate::authority::parse(text).unwrap().unwrap();
        let checks = "checks:\n  - a: tools/gate.sh all\n  - b: uv run python tools/guard.py --diff origin/main\n  - c: cargo test --workspace\n";
        let open = auth(&format!("---\n{checks}---\n"));
        let w = unprotected_checks_warning("AUTHORITY.md", &open).unwrap();
        assert!(w.contains("tools/gate.sh, tools/guard.py"), "{w}");
        assert!(!w.contains("origin/main") && !w.contains("cargo"), "{w}");
        let half = auth(&format!(
            "---\nprotected_paths: [tools/gate.sh]\n{checks}---\n"
        ));
        let w = unprotected_checks_warning("AUTHORITY.md", &half).unwrap();
        assert!(
            w.contains("tools/guard.py") && !w.contains("gate.sh"),
            "{w}"
        );
        let closed = auth(&format!("---\nprotected_paths: [tools/**]\n{checks}---\n"));
        assert_eq!(unprotected_checks_warning("AUTHORITY.md", &closed), None);
        // no checks, or only programs of the host: no warning
        let none = auth("---\nchecks:\n  - c: cargo test\n---\n");
        assert_eq!(unprotected_checks_warning("AUTHORITY.md", &none), None);
    }

    #[test]
    fn the_protected_paths_warning_needs_headless_and_an_empty_list() {
        let mut a = crate::authority::Authority::default();
        assert_eq!(
            protected_paths_warning(true, &a).as_deref(),
            Some(NO_PROTECTED_PATHS)
        );
        assert_eq!(protected_paths_warning(false, &a), None);
        a.protected_paths = vec!["tests/**".into()];
        assert_eq!(protected_paths_warning(true, &a), None);
    }

    #[test]
    fn the_report_counts_failures_and_refuses() {
        let mut r = SetupReport::default();
        r.push("a", CheckVerdict::Ok("fine".into()));
        r.push("b", CheckVerdict::Skip("later".into()));
        let (t, res) = SetupReport {
            lines: r.lines.clone(),
            ..SetupReport::default()
        }
        .finish();
        assert!(
            res.is_ok() && t.contains("ok    a: fine") && t.contains("skip  b: later"),
            "{t}"
        );
        r.push("c", fail("broken", "do x"));
        let (t, res) = r.finish();
        assert!(t.contains("FAIL  c: broken. Fix: do x"), "{t}");
        assert!(matches!(res, Err(CbError::Refused(ref x)) if x.rule == "setup-incomplete"));
    }
}
