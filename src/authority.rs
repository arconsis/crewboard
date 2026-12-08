//! `AUTHORITY.md` front matter (spec/board#authority). Pure: the caller reads the file from GitHub.
//!
//! The front matter is a small YAML subset: `key: value` lines with a bool, a string, a
//! flow list `[a, b]` or a block list (`- a`), and `#` comments. Anything else is refused,
//! so a typo cannot silently widen what an agent may do (an unknown key is only noted).
//!
//! The file has two kinds of keys (spec/board#authority). ENFORCED keys are read by crewboard,
//! and the command that a key limits refuses what the key forbids (level: loud,
//! [`ENFORCED_KEYS`]). ADVICE keys are not read by crewboard; the models read them as the
//! owner's rules ([`ADVICE_KEYS`]). What the enforced keys do:
//!
//! - `coordinator_may_create_tickets`: `assign` does not add an issue to the board if false.
//! - `dev_may_open_prs`: `done` is refused if false (the evidence is a PR).
//! - `dev_branch_prefix`: the branch of a ticket PR is `<prefix><agent>/<n>-<slug>`.
//! - `protected`: a PR whose head branch is protected is refused as evidence.
//! - `protected_paths`: path globs that join the built-in protected paths (additive, never a
//!   removal): the owner alone merges a PR that changes one ([`crate::rules::protected`]).
//! - `coordinator_may_merge`: `merge` is refused unless the owner allowed
//!   it. `merge` in `needs_owner` is deprecated but still refuses the merge, so an old file is
//!   not loosened silently. Use `coordinator_may_merge: false`.
//! - `ci_ignore`: CI jobs that the CI judgement does not count (spec/ci#jobs-that-ci_ignore-skips).
//! - `ci_mode`: `ci` (default) or `local` (spec/ci#local-run-ci_mode-local). Read from the
//!   default branch only, so a PR cannot switch it.
//! - `coordinator_may_split_tickets`: `ticket split` is refused if false (`authority-split-not-allowed`).
//! - `check_passes`: how many times in a row a check of `checks` must pass on the tested commit
//!   (spec/ci#a-check-that-must-pass-more-than-once). A pass and then a fail on the same commit
//!   is a fail that the tool marks as flaky. A whole number from 1 to [`MAX_CHECK_PASSES`], 1
//!   without the key.
//! - `max_rounds`: the round limit of repair (spec/tickets#round-limit). The failed verify that
//!   spends the last round moves the ticket to Blocked with a question to the owner. Off without
//!   the key.
//! - `owner_wait_days`: after this many days an open question to the owner is named in
//!   `status` and in the daily digest (a warning only: no write, no Status change, no health).
//!   A whole number from 1, [`DEFAULT_OWNER_WAIT_DAYS`] without the key.
//! - `max_writes_per_wake`: the board writes that the commands of a dev agent make inside one
//!   scheduled wake (spec/agents#write-cap-per-wake). At the cap a write is refused
//!   (`wake-write-cap`); only `ask` on the own ticket still goes out. Off without the key.
//! - `unattended_coordinator`: `off` (default), `verify` or `verify-and-merge`
//!   (spec/agents#unattended-coordinator). With a value that is not `off`, a headless config dir
//!   may make the judgments of the unattended scope, and the headless `tick` lists the tickets
//!   that need one. Both values do the same. Read from the default branch only.
//! - `unattended_budget`: the verdicts per UTC day that the unattended coordinator may give
//!   (1 to 50, default 10).
//! - `former_repos`: earlier names of the main repo, each with an exclusive cutoff. A message
//!   that fails under the current name also verifies under such a name if its signed `ts` is
//!   before the cutoff (spec/messages#repository-moves). A block list of
//!   `{ name: old-owner/old-repo, until: 2026-11-01T12:00:00Z }` items.
//! - `rules`: the rules of the owner against a repeated fault, each with the review-fail tag
//!   that it answers, the day it took effect, a day to look again, the evidence, when to retire
//!   it and the rule in one sentence. Information only: crewboard enforces nothing from it, and
//!   it grants nothing. `retro` reads it and shows the tag before and after the rule
//!   ([`RuleEntry`], spec/retro#rules).
//!
//! Whatever the keys say, the owner alone merges a PR that changes a protected path
//! ([`crate::rules::protected`]).

use crate::base::ids;
use crate::protocol::acts::UNATTENDED_BUDGET_MAX;
use crate::protocol::former::FormerRepo;
use crate::rules::{Refusal, Verdict};

/// The keys that crewboard reads and enforces (spec/board#authority).
pub const ENFORCED_KEYS: [&str; 26] = [
    "initiative",
    "owner",
    "coordinator_may_create_tickets",
    "coordinator_may_split_tickets",
    "coordinator_may_merge",
    "dev_may_open_prs",
    "dev_branch_prefix",
    "protected",
    "protected_paths",
    "ci_ignore",
    "ci_mode",
    "checks",
    "check_env",
    "check_timeout",
    "check_passes",
    "check_isolation",
    "check_network",
    "check_read",
    "daily_digest",
    "max_rounds",
    "owner_wait_days",
    "max_writes_per_wake",
    "unattended_coordinator",
    "unattended_budget",
    "former_repos",
    "rules",
];

/// The keys of [`ENFORCED_KEYS`] that crewboard reads but that limit no command and grant
/// nothing: information only. `start` names them apart from the keys that it enforces.
pub const INFORMATION_KEYS: [&str; 1] = ["rules"];

/// The keys that crewboard does not read: the models read them as the owner's rules. (`needs_owner`
/// holds the words of release, credentials and the like; `merge` in it is deprecated and still refuses.)
pub const ADVICE_KEYS: [&str; 1] = ["needs_owner"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    pub initiative: Option<String>,
    /// Deprecated: `owner_login` of the board config is the one source (`start` refuses a login
    /// that differs and prints a note when this key is set).
    pub owner: Option<String>,
    pub coordinator_may_create_tickets: bool,
    pub coordinator_may_split_tickets: bool,
    pub coordinator_may_merge: bool,
    pub dev_may_open_prs: bool,
    pub dev_branch_prefix: String,
    pub protected: Vec<String>,
    /// Path globs added to the built-in protected paths (spec/board#authority).
    pub protected_paths: Vec<String>,
    pub needs_owner: Vec<String>,
    /// Job names that the CI judgement does not count: exact, or a prefix with a final `*`.
    pub ci_ignore: Vec<String>,
    /// How the Gate of a ticket is judged: by CI, or by a local gate of the owner's decision.
    pub ci_mode: CiMode,
    /// The named commands that `verify --run-check` runs (spec/ci#checks-that-the-tool-runs).
    pub checks: Vec<Check>,
    /// The names of more environment variables that a check gets (the values are those of the
    /// host that runs it).
    pub check_env: Vec<String>,
    /// The time limit of one check, in seconds ([`DEFAULT_CHECK_TIMEOUT`] without the key).
    pub check_timeout: u64,
    /// How many times in a row each check must pass on the tested commit (1 without the key).
    /// The time limit is for each run.
    pub check_passes: u32,
    /// The lowest isolation that a run of a check must have (docs/design/proposals/
    /// sandboxed-checks.md). A host that cannot give it refuses with `check-not-run`.
    pub check_isolation: Isolation,
    /// At the level `sandbox`: the check may use the network (IP sockets). Without the key: no.
    pub check_network: bool,
    /// At the level `sandbox`: more paths of the host that a check may read and run (a
    /// toolchain, a read-only cache). Absolute, or from `~/`.
    pub check_read: Vec<String>,
    /// The headless `tick` posts one project status update per day (default: no).
    pub daily_digest: bool,
    /// The round limit: after this many failed verifies that count, a ticket goes to the owner
    /// (spec/tickets#round-limit). `None`: no limit.
    pub max_rounds: Option<u32>,
    /// The days after which an open question to the owner is overdue: `status` and the daily
    /// digest name it ([`DEFAULT_OWNER_WAIT_DAYS`] without the key). A warning only.
    pub owner_wait_days: u32,
    /// The write cap of a wake: the board writes that the commands of a dev agent make inside
    /// one scheduled wake (spec/agents#write-cap-per-wake). `None`: no cap.
    pub max_writes_per_wake: Option<u32>,
    /// The mode of the unattended coordinator (spec/agents#unattended-coordinator): the
    /// judgments of a headless config dir, and the judgment list of the `tick`.
    pub unattended_coordinator: CoordMode,
    /// The verdicts per UTC day of the unattended coordinator ([`DEFAULT_UNATTENDED_BUDGET`]
    /// without the key).
    pub unattended_budget: u32,
    /// Earlier names of the main repo with a cutoff (a transfer or a rename).
    pub former_repos: Vec<FormerRepo>,
    /// The rules of the owner against a repeated fault: information for `retro`, no permission.
    pub rules: Vec<RuleEntry>,
    /// Keys that this version does not know (shown, never obeyed).
    pub unknown_keys: Vec<String>,
}

/// One `checks` item: `<name>: <command line>`. The command runs without a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    /// The words of the command line; the first is the program.
    pub argv: Vec<String>,
}

/// The value of `check_isolation`: how a check of `AUTHORITY.md` must be kept from the files of
/// the host user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Isolation {
    /// As the host user, with its files (the default; no sandbox).
    #[default]
    None,
    /// In a sandbox of the OS: reads only of the system paths, `PATH` and `check_read`, writes
    /// only in the work tree and a temp dir, no network unless `check_network`.
    Sandbox,
}

/// The value of `ci_mode` (spec/ci#local-run-ci_mode-local).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CiMode {
    /// CI judges the head of a PR (the default).
    #[default]
    Ci,
    /// The owner switched CI off: a local gate replaces the CI run.
    Local,
}

impl CiMode {
    pub fn is_local(self) -> bool {
        self == CiMode::Local
    }
}

/// The value of `unattended_coordinator` (spec/agents#unattended-coordinator). With a value
/// that is not `off`, a headless config dir may make the judgments of the unattended scope
/// inside the budget, and the headless `tick` lists the tickets that need a judgment and counts
/// the verdicts of the day. No value alone starts a model: a unit with `wake --tick --runtime`
/// does, and only for a value that is not `off`. Only `verify-and-merge` lets a headless config
/// dir merge a ticket whose Gate is prose, and only after a passing verify result
/// ([`CoordMode::merges`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoordMode {
    /// The default: the `tick` lists nothing and reads nothing for a list.
    #[default]
    Off,
    /// The `tick` shows the judgment list and the count.
    Verify,
    /// [`CoordMode::Verify`], and the headless `tick` and `merge` also merge a ticket whose Gate
    /// is prose, after a passing verify result for the head of its latest `done`.
    VerifyAndMerge,
}

impl CoordMode {
    /// The mode of the value of the key; `None` for any other text.
    pub fn parse(value: &str) -> Option<CoordMode> {
        match value {
            "off" => Some(CoordMode::Off),
            "verify" => Some(CoordMode::Verify),
            "verify-and-merge" => Some(CoordMode::VerifyAndMerge),
            _ => None,
        }
    }

    /// The value of the key.
    pub fn as_str(self) -> &'static str {
        match self {
            CoordMode::Off => "off",
            CoordMode::Verify => "verify",
            CoordMode::VerifyAndMerge => "verify-and-merge",
        }
    }

    pub fn is_off(self) -> bool {
        self == CoordMode::Off
    }

    /// May a headless config dir merge a ticket whose Gate is prose? Only the value
    /// `verify-and-merge` says so; the owner writes it, and no default does.
    pub fn merges(self) -> bool {
        self == CoordMode::VerifyAndMerge
    }
}

/// `unattended_budget` without the key.
pub const DEFAULT_UNATTENDED_BUDGET: u32 = 10;

/// `owner_wait_days` without the key.
pub const DEFAULT_OWNER_WAIT_DAYS: u32 = 3;

/// The values that `crewboard init` writes (and that apply while a key is missing).
impl Default for Authority {
    fn default() -> Self {
        Authority {
            initiative: None,
            owner: None,
            coordinator_may_create_tickets: true,
            coordinator_may_split_tickets: true,
            coordinator_may_merge: false,
            dev_may_open_prs: true,
            dev_branch_prefix: "crew/".into(),
            protected: vec!["main".into()],
            protected_paths: Vec::new(),
            // `merge` has its own flag; `ci-config` is enforced now (workflows are a protected path).
            needs_owner: ["release", "credentials", "delete", "new-scope", "new-repo"]
                .into_iter()
                .map(String::from)
                .collect(),
            ci_ignore: Vec::new(),
            ci_mode: CiMode::Ci,
            checks: Vec::new(),
            check_env: Vec::new(),
            check_timeout: DEFAULT_CHECK_TIMEOUT,
            check_passes: 1,
            check_isolation: Isolation::None,
            check_network: false,
            check_read: Vec::new(),
            daily_digest: false,
            max_rounds: None,
            owner_wait_days: DEFAULT_OWNER_WAIT_DAYS,
            max_writes_per_wake: None,
            unattended_coordinator: CoordMode::Off,
            unattended_budget: DEFAULT_UNATTENDED_BUDGET,
            former_repos: Vec::new(),
            rules: Vec::new(),
            unknown_keys: Vec::new(),
        }
    }
}

/// One entry of `rules:` (spec/board#authority): a rule of the owner against a repeated fault.
/// crewboard enforces nothing from it; `retro` shows the review fails of `tag` before and after
/// `since`. A rule may add a check, never a permission: a permission is a key of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEntry {
    /// The review-fail tag that the rule answers: a typed tag or `check-<name>` ([`is_rule_tag`]).
    pub tag: String,
    /// The UTC day the rule took effect: `YYYY-MM-DD`.
    pub since: String,
    /// The UTC day to look again: `YYYY-MM-DD`, not before `since`.
    pub review: String,
    /// The evidence: free text of one line, at most [`MAX_RULE_TEXT`] bytes.
    pub evidence: String,
    /// When the rule is removed: free text of one line, at most [`MAX_RULE_TEXT`] bytes.
    pub retire_when: String,
    /// The rule in one sentence: free text of one line, at most [`MAX_RULE_TEXT`] bytes.
    pub rule: String,
}

/// The most entries of `rules:`.
pub const MAX_RULES: usize = 50;

/// The longest free text of a `rules:` entry, in bytes.
pub const MAX_RULE_TEXT: usize = 200;

/// The keys of a `rules:` entry, in the order of the docs. Each one is required.
const RULE_KEYS: [&str; 6] = ["tag", "since", "review", "evidence", "retire_when", "rule"];

fn bad(m: impl Into<String>) -> Refusal {
    Refusal::new(ids::AUTHORITY_BAD_FRONT_MATTER, m)
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    v.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
        .unwrap_or(v)
        .to_string()
}

fn parse_bool(key: &str, v: &str) -> Result<bool, Refusal> {
    match v {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(bad(format!("{key}: '{other}' is not true or false"))),
    }
}

/// The value of `check_isolation`: `none` or `sandbox`; `container` is designed but not built.
fn parse_isolation(v: &str) -> Result<Isolation, Refusal> {
    match unquote(v).as_str() {
        "none" => Ok(Isolation::None),
        "sandbox" => Ok(Isolation::Sandbox),
        "container" => Err(bad(
            "check_isolation: 'container' is not built yet; use none or sandbox",
        )),
        other => Err(bad(format!(
            "check_isolation: '{other}' is not none or sandbox"
        ))),
    }
}

/// The value of `unattended_coordinator`: one of the three words, nothing else.
fn parse_coord_mode(v: &str) -> Result<CoordMode, Refusal> {
    CoordMode::parse(&unquote(v)).ok_or_else(|| {
        bad(format!(
            "unattended_coordinator: '{v}' is not off, verify or verify-and-merge"
        ))
    })
}

/// The value of `unattended_budget`: a whole number from 1 to [`UNATTENDED_BUDGET_MAX`].
fn parse_unattended_budget(v: &str) -> Result<u32, Refusal> {
    unquote(v)
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=UNATTENDED_BUDGET_MAX).contains(n))
        .ok_or_else(|| {
            bad(format!(
                "unattended_budget: '{v}' is not a whole number from 1 to {UNATTENDED_BUDGET_MAX}"
            ))
        })
}

fn parse_flow_list(key: &str, v: &str) -> Result<Vec<String>, Refusal> {
    let inner = v
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .ok_or_else(|| bad(format!("{key}: '{v}' is not a list like [a, b]")))?;
    Ok(inner
        .split(',')
        .map(unquote)
        .filter(|s| !s.is_empty())
        .collect())
}

/// The `ci_ignore` entries: a name, or a prefix with ONE final `*`. A lone `*`, an empty
/// entry or a `*` anywhere else is refused, so that a typo cannot ignore more (or less) than
/// it says.
fn check_ci_ignore(items: Vec<String>) -> Result<Vec<String>, Refusal> {
    for i in &items {
        let body = i.strip_suffix('*').unwrap_or(i);
        if i.trim().is_empty() || body.contains('*') || body.is_empty() {
            return Err(bad(format!(
                "ci_ignore: '{i}' is not a job name or a prefix with a final * (a lone * and a * inside the name are not allowed)"
            )));
        }
    }
    Ok(items)
}

/// The `protected_paths` entries: relative path globs ([`crate::rules::protected::check_globs`]);
/// the refusal names the bad entry.
fn check_protected_paths(items: Vec<String>) -> Result<Vec<String>, Refusal> {
    crate::rules::protected::check_globs(&items)
        .map_err(|e| bad(format!("protected_paths: {e}")))?;
    Ok(items)
}

/// One `former_repos` item: `{ name: old-owner/old-repo, until: 2026-11-01T12:00:00Z }`. Both
/// keys are required and nothing else is allowed, so a typo cannot widen what verifies.
fn parse_former_repo(item: &str) -> Result<FormerRepo, Refusal> {
    let err = |m: &str| bad(format!("former_repos: '{item}': {m}"));
    let inner = item
        .trim()
        .strip_prefix('{')
        .and_then(|x| x.strip_suffix('}'))
        .ok_or_else(|| err("expected { name: owner/repo, until: YYYY-MM-DDTHH:MM:SSZ }"))?;
    let (mut name, mut until) = (None, None);
    for part in inner.split(',') {
        let (k, v) = part
            .split_once(':')
            .ok_or_else(|| err("expected key: value pairs"))?;
        let slot = match k.trim() {
            "name" => &mut name,
            "until" => &mut until,
            other => return Err(err(&format!("unknown key '{other}'"))),
        };
        if slot.replace(unquote(v)).is_some() {
            return Err(err("a key is given twice"));
        }
    }
    let (Some(name), Some(until)) = (name, until) else {
        return Err(err("both name and until are required"));
    };
    FormerRepo::parse(&name, &until).map_err(|e| err(&e.to_string()))
}

/// The `check_env` entries: names of environment variables. A variable that holds a token of
/// GitHub or a setting of crewboard is never passed on.
/// The directories of the home that hold a secret of the host user: SSH and GPG keys, the
/// config and the state dir of crewboard (signing key, token), the login of `gh`.
pub const SECRET_HOME_DIRS: [&[&str]; 5] = [
    &[".ssh"],
    &[".gnupg"],
    &[".config", "crewboard"],
    &[".local", "state", "crewboard"],
    &[".config", "gh"],
];

/// The entries of `check_read`: absolute paths or paths from `~/`, never `/` or `~`, never a
/// path with `..`, never a path inside a secret dir of [`SECRET_HOME_DIRS`], and, from `~/`,
/// never a dir that holds one (`~/.config`). An absolute path above the home (`/home`) is caught
/// on the host, against the real paths. Pure.
fn check_check_read(items: Vec<String>) -> Result<Vec<String>, Refusal> {
    for i in &items {
        let p = i.trim_end_matches('/');
        if p.is_empty() && i.starts_with('/') {
            return Err(bad(format!(
                "check_read: '{i}' would let a check read every file of the host user"
            )));
        }
        let (home, rest) = if let Some(r) = p.strip_prefix("~/") {
            (true, r)
        } else if let Some(r) = p.strip_prefix('/') {
            (false, r)
        } else {
            return Err(bad(format!(
                "check_read: '{i}' is not an absolute path or a path from ~/"
            )));
        };
        let words: Vec<&str> = rest.split('/').filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            return Err(bad(format!(
                "check_read: '{i}' would let a check read every file of the host user"
            )));
        }
        if words.contains(&"..") {
            return Err(bad(format!("check_read: '{i}' has a '..'")));
        }
        let inside = SECRET_HOME_DIRS
            .iter()
            .any(|s| words.windows(s.len()).any(|w| w == *s));
        let holds = home
            && SECRET_HOME_DIRS
                .iter()
                .any(|s| s.len() > words.len() && s[..words.len()] == words[..]);
        if inside || holds {
            return Err(bad(format!(
                "check_read: '{i}' would let a check read a secret of the host user (.ssh, .gnupg, the config or state dir of crewboard, the login of gh)"
            )));
        }
    }
    Ok(items)
}

fn check_check_env(items: Vec<String>) -> Result<Vec<String>, Refusal> {
    for i in &items {
        let ok =
            i.bytes().enumerate().all(|(n, b)| {
                b == b'_' || b.is_ascii_alphabetic() || (n > 0 && b.is_ascii_digit())
            }) && !i.is_empty();
        if !ok {
            return Err(bad(format!(
                "check_env: '{i}' is not the name of an environment variable"
            )));
        }
        let up = i.to_ascii_uppercase();
        if up.starts_with("CREWBOARD_")
            || matches!(
                up.as_str(),
                "GH_TOKEN" | "GITHUB_TOKEN" | "GH_ENTERPRISE_TOKEN" | "GITHUB_ENTERPRISE_TOKEN"
            )
        {
            return Err(bad(format!(
                "check_env: '{i}' is not allowed: a token of GitHub and the variables of crewboard never reach a check"
            )));
        }
    }
    Ok(items)
}

/// A time in seconds: a whole number, with `s`, `m` or `h` after it or with nothing (seconds).
fn parse_time(v: &str) -> Option<u64> {
    let (digits, unit) = match v.char_indices().last()? {
        (i, 's') => (&v[..i], 1),
        (i, 'm') => (&v[..i], 60),
        (i, 'h') => (&v[..i], 3600),
        _ => (v, 1),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(unit)
}

/// The most runs in a row that `check_passes` may ask for: each run can take `check_timeout`.
pub const MAX_CHECK_PASSES: u32 = 10;

/// The time limit of one check without `check_timeout`: one hour.
pub const DEFAULT_CHECK_TIMEOUT: u64 = 3600;

/// The longest name of a check.
const MAX_CHECK_NAME: usize = 32;

/// Is `name` the name of a check of `checks`? Lower-case letters, digits and `-`, 1 to
/// [`MAX_CHECK_NAME`] bytes, not starting with `-`.
fn is_check_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_CHECK_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
}

/// Is `tag` a tag that `retro` can show, so a rule may answer it? A typed tag of a review fail
/// ([`crate::protocol::acts::is_review_tag`], at most 24 bytes), or the tag of a failed check of
/// the tool: `check-` and the name of a check ([`is_check_name`], at most 32 bytes more).
pub fn is_rule_tag(tag: &str) -> bool {
    crate::protocol::acts::is_review_tag(tag)
        || tag.strip_prefix("check-").is_some_and(is_check_name)
}

/// The `checks` items: `<name>: <command line>`. A name is lower-case letters, digits and `-`,
/// and is not used twice. The command line is split like a POSIX shell splits words (quotes and
/// a backslash); nothing else of a shell works, because no shell runs it.
fn check_checks(items: Vec<String>) -> Result<Vec<Check>, Refusal> {
    let mut out: Vec<Check> = Vec::new();
    for item in items {
        let err = |m: &str| bad(format!("checks: '{item}': {m}"));
        let (name, line) = item
            .split_once(':')
            .ok_or_else(|| err("write `<name>: <command line>`"))?;
        let name = name.trim();
        if !is_check_name(name) {
            return Err(err(
                "the name has lower-case letters, digits and `-` only (at most 32)",
            ));
        }
        if out.iter().any(|c| c.name == name) {
            return Err(err("the name is used twice"));
        }
        let argv = crate::base::shell::split_words(line).map_err(|m| err(&m))?;
        if argv.is_empty() {
            return Err(err("the command line is empty"));
        }
        if argv[0].split(['/', '\\']).any(|part| part == "..") {
            return Err(err(
                "the program must not have `..`: it is a file of the checkout or a name in PATH",
            ));
        }
        out.push(Check {
            name: name.to_string(),
            argv,
        });
    }
    Ok(out)
}

/// The `former_repos` items: no name twice.
fn check_former_repos(items: Vec<String>) -> Result<Vec<FormerRepo>, Refusal> {
    let mut out: Vec<FormerRepo> = Vec::new();
    for i in &items {
        let f = parse_former_repo(i)?;
        if out.iter().any(|o| crate::base::same_repo(&o.name, &f.name)) {
            return Err(bad(format!("former_repos: '{}' is listed twice", f.name)));
        }
        out.push(f);
    }
    Ok(out)
}

/// A former name must name no repo of the initiative (`repos`, the main repo first), in any
/// case of the name (spec/messages#repo-names). Such an entry would let a message of one repo
/// of the crew count on another one, and the current name needs no entry. The refusal is
/// `authority-bad-front-matter`.
pub fn check_former_against_repos(former: &[FormerRepo], repos: &[String]) -> Result<(), Refusal> {
    for f in former {
        if let Some(r) = repos.iter().find(|r| crate::base::same_repo(r, &f.name)) {
            let what = if repos.first() == Some(r) {
                "the current main repo"
            } else {
                "a repo of the initiative"
            };
            return Err(bad(format!(
                "former_repos: '{}' names {what} ({r}); list only names that the main repo had before a transfer or rename",
                f.name
            )));
        }
    }
    Ok(())
}

/// Is `v` a day of the calendar in the form `YYYY-MM-DD`?
fn is_day(v: &str) -> bool {
    v.len() == 10 && crate::protocol::names::Timestamp::parse(&format!("{v}T00:00:00Z")).is_ok()
}

/// The value of one `key: value` line of a `rules:` entry. A text in double or single quotes
/// keeps a `#` as text; after the closing quote only a comment (a space, then `#`) may follow. A plain text ends at
/// the first `#`, as every value of the front matter does.
fn rule_value(v: &str) -> Result<String, &'static str> {
    let v = v.trim();
    for q in ['"', '\''] {
        if let Some(rest) = v.strip_prefix(q) {
            let (text, after) = rest.split_once(q).ok_or("a quote is not closed")?;
            // as in YAML: a comment starts with `#` after a space
            let comment =
                after.starts_with(char::is_whitespace) && after.trim_start().starts_with('#');
            if !(after.trim().is_empty() || comment) {
                return Err("only a comment may follow the closing quote");
            }
            return Ok(text.to_string());
        }
    }
    Ok(v.split('#').next().unwrap_or("").trim().to_string())
}

/// One `rules:` entry: its lines (the first one after `- `), joined with a line break. `n` is
/// the place of the entry in the list, from 1, for the refusal.
fn parse_rule(item: &str, n: usize) -> Result<RuleEntry, Refusal> {
    let err = |m: String| bad(format!("rules: entry {n}: {m}"));
    let mut got: Vec<(&str, String)> = Vec::new();
    for l in item.lines() {
        let (k, v) = l.split_once(':').ok_or_else(|| {
            err(format!(
                "'{}' is not key: value",
                crate::base::quoted::plain(l.trim())
            ))
        })?;
        let k = k.trim();
        let Some(key) = RULE_KEYS.iter().find(|x| **x == k) else {
            return Err(err(format!(
                "unknown key '{}' (the keys are {})",
                crate::base::quoted::plain(k),
                RULE_KEYS.join(", ")
            )));
        };
        let v = rule_value(v).map_err(|m| err(format!("{k}: {m}")))?;
        if got.iter().any(|(g, _)| g == key) {
            return Err(err(format!("{k} is given twice")));
        }
        got.push((key, v));
    }
    let mut take = |k: &str| -> Result<String, Refusal> {
        let at = got.iter().position(|(g, _)| *g == k).ok_or_else(|| {
            err(format!(
                "{k} is missing (each entry has {})",
                RULE_KEYS.join(", ")
            ))
        })?;
        Ok(got.remove(at).1)
    };
    let tag = take("tag")?;
    if !is_rule_tag(&tag) {
        return Err(err(format!(
            "tag: '{}' is not a tag (lower-case letters, digits and -, at most {}; or check- and the name of a check, at most {MAX_CHECK_NAME} more)",
            crate::base::quoted::plain(&tag),
            crate::protocol::acts::MAX_REVIEW_TAG
        )));
    }
    let err = |m: String| bad(format!("rules: entry {n} ({tag}): {m}"));
    let day = |k: &str, v: String| {
        if is_day(&v) {
            Ok(v)
        } else {
            Err(err(format!(
                "{k}: '{}' is not a day like 2026-11-20",
                crate::base::quoted::plain(&v)
            )))
        }
    };
    let since = day("since", take("since")?)?;
    let review = day("review", take("review")?)?;
    // both have the fixed form: the text order is the order of the days
    if review < since {
        return Err(err(format!("review {review} is before since {since}")));
    }
    let text = |k: &str, v: String| {
        if v.trim().is_empty() {
            Err(err(format!("{k} is empty")))
        } else if !crate::base::quoted::is_plain(&v) {
            Err(err(format!("{k} has a control character")))
        } else if v.len() > MAX_RULE_TEXT {
            Err(err(format!(
                "{k} has {} bytes; at most {MAX_RULE_TEXT}",
                v.len()
            )))
        } else {
            Ok(v)
        }
    };
    Ok(RuleEntry {
        evidence: text("evidence", take("evidence")?)?,
        retire_when: text("retire_when", take("retire_when")?)?,
        rule: text("rule", take("rule")?)?,
        tag,
        since,
        review,
    })
}

/// The `rules:` entries: at most [`MAX_RULES`], one per tag.
fn check_rules(items: Vec<String>) -> Result<Vec<RuleEntry>, Refusal> {
    if items.len() > MAX_RULES {
        return Err(bad(format!(
            "rules: {} entries; at most {MAX_RULES}",
            items.len()
        )));
    }
    let mut out: Vec<RuleEntry> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let r = parse_rule(item, i + 1)?;
        if out.iter().any(|o| o.tag == r.tag) {
            return Err(bad(format!(
                "rules: the tag '{}' has two entries; write one rule per tag",
                r.tag
            )));
        }
        out.push(r);
    }
    Ok(out)
}

/// Does `ci_ignore` list this job name? An entry matches exactly, or as a prefix when it ends
/// with `*`. Nothing else (no regex, no glob inside the name).
pub fn ci_ignored(list: &[String], name: &str) -> bool {
    list.iter().any(|e| match e.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => e == name,
    })
}

/// The keys whose value may be a block list (`- a` lines after `key:`).
const BLOCK_KEYS: [&str; 9] = [
    "protected",
    "protected_paths",
    "needs_owner",
    "ci_ignore",
    "former_repos",
    "checks",
    "check_env",
    "check_read",
    "rules",
];

/// One line of the front matter while the block list of `rules:` is open. An entry is a line
/// `- key: value`, then indented `key: value` lines of the same entry; they join `items` (one
/// item per entry, its lines joined with a line break), and the answer is `true`. The value
/// parser of an entry reads a `#` in quotes as text ([`rule_value`]), so the line is taken
/// before its comment is cut. Any other line (a key at column 0, a blank line, a comment) is
/// not taken: `false`.
fn rules_line(raw: &str, items: &mut Vec<String>) -> Result<bool, Refusal> {
    let t = raw.trim();
    let first = raw.trim_start().strip_prefix("- ");
    if !(first.is_some() || raw.starts_with(char::is_whitespace))
        || t.is_empty()
        || t.starts_with('#')
    {
        return Ok(false);
    }
    match (first, items.last_mut()) {
        (Some(f), _) => items.push(f.to_string()),
        (None, Some(last)) => {
            last.push('\n');
            last.push_str(t);
        }
        (None, None) => {
            return Err(bad(format!(
                "rules: '{}' comes before the first `- tag: ...` line",
                crate::base::quoted::plain(t)
            )));
        }
    }
    Ok(true)
}

/// The value of a key that is a whole number from 1 (`max_rounds`, `owner_wait_days`,
/// `max_writes_per_wake`, `check_passes`). `without` says what no key means.
fn whole_from_one(k: &str, v: &str, without: &str) -> Result<u32, Refusal> {
    unquote(v)
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            bad(format!(
                "{k}: '{v}' is not a whole number from 1 (leave the key out for {without})"
            ))
        })
}

/// Parse the front matter. `Ok(None)`: the text has no front matter (no `---` first line).
pub fn parse(text: &str) -> Result<Option<Authority>, Refusal> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Ok(None);
    }
    let mut a = Authority::default();
    let mut closed = false;
    // A key whose value is a block list: its name and the items so far.
    let mut block: Option<(String, Vec<String>)> = None;
    let flush = |a: &mut Authority, b: &mut Option<(String, Vec<String>)>| -> Result<(), Refusal> {
        if let Some((k, items)) = b.take() {
            match k.as_str() {
                "protected" => a.protected = items,
                "protected_paths" => a.protected_paths = check_protected_paths(items)?,
                "needs_owner" => a.needs_owner = items,
                "ci_ignore" => a.ci_ignore = check_ci_ignore(items)?,
                "check_env" => a.check_env = check_check_env(items)?,
                "check_read" => a.check_read = check_check_read(items)?,
                "former_repos" => a.former_repos = check_former_repos(items)?,
                "checks" => a.checks = check_checks(items)?,
                "rules" => a.rules = check_rules(items)?,
                other => return Err(bad(format!("{other}: a list is not allowed here"))),
            }
        }
        Ok(())
    };
    for raw in lines {
        let line = raw.split('#').next().unwrap_or("").trim_end();
        if raw.trim() == "---" {
            closed = true;
            break;
        }
        if let Some((k, items)) = block.as_mut()
            && k.as_str() == "rules"
            && rules_line(raw, items)?
        {
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if let Some(item) = line.trim_start().strip_prefix("- ") {
            match block.as_mut() {
                Some((_, items)) => items.push(unquote(item)),
                None => return Err(bad(format!("list item without a key: '{}'", line.trim()))),
            }
            continue;
        }
        flush(&mut a, &mut block)?;
        if line.starts_with(char::is_whitespace) {
            return Err(bad(format!(
                "nested value is not supported: '{}'",
                line.trim()
            )));
        }
        let (k, v) = line
            .split_once(':')
            .ok_or_else(|| bad(format!("'{}' is not key: value", line.trim())))?;
        let (k, v) = (k.trim(), v.trim());
        if v.is_empty() {
            if BLOCK_KEYS.contains(&k) {
                block = Some((k.to_string(), Vec::new()));
                continue;
            }
            return Err(bad(format!("{k} has no value")));
        }
        match k {
            "initiative" => a.initiative = Some(unquote(v)),
            "owner" => a.owner = Some(unquote(v)),
            "coordinator_may_create_tickets" => {
                a.coordinator_may_create_tickets = parse_bool(k, v)?
            }
            "coordinator_may_split_tickets" => a.coordinator_may_split_tickets = parse_bool(k, v)?,
            "coordinator_may_merge" => a.coordinator_may_merge = parse_bool(k, v)?,
            "daily_digest" => a.daily_digest = parse_bool(k, v)?,
            "dev_may_open_prs" => a.dev_may_open_prs = parse_bool(k, v)?,
            "dev_branch_prefix" => {
                let p = unquote(v);
                if p.is_empty() || p.contains(char::is_whitespace) {
                    return Err(bad("dev_branch_prefix must be a non-empty word like crew/"));
                }
                a.dev_branch_prefix = p;
            }
            "protected" => a.protected = parse_flow_list(k, v)?,
            "protected_paths" => a.protected_paths = check_protected_paths(parse_flow_list(k, v)?)?,
            "needs_owner" => a.needs_owner = parse_flow_list(k, v)?,
            "ci_ignore" => a.ci_ignore = check_ci_ignore(parse_flow_list(k, v)?)?,
            "check_env" => a.check_env = check_check_env(parse_flow_list(k, v)?)?,
            "check_read" => a.check_read = check_check_read(parse_flow_list(k, v)?)?,
            "check_network" => a.check_network = parse_bool(k, v)?,
            "check_isolation" => a.check_isolation = parse_isolation(v)?,
            "former_repos" if v == "[]" => a.former_repos = Vec::new(),
            "former_repos" => {
                return Err(bad(
                    "former_repos: write one `- { name: owner/repo, until: ...Z }` item per line",
                ));
            }
            "check_timeout" => {
                a.check_timeout = parse_time(&unquote(v)).filter(|s| *s > 0).ok_or_else(|| {
                    bad(format!(
                        "check_timeout: '{v}' is not a time like 90s, 30m or 2h"
                    ))
                })?;
            }
            "check_passes" => {
                a.check_passes = Some(whole_from_one(k, v, "one pass")?)
                    .filter(|n| *n <= MAX_CHECK_PASSES)
                    .ok_or_else(|| {
                        bad(format!(
                            "check_passes: '{v}' is more than {MAX_CHECK_PASSES} (a whole number from 1 to {MAX_CHECK_PASSES})"
                        ))
                    })?
            }
            "max_rounds" => a.max_rounds = Some(whole_from_one(k, v, "no limit")?),
            "owner_wait_days" => {
                a.owner_wait_days = whole_from_one(k, v, &DEFAULT_OWNER_WAIT_DAYS.to_string())?
            }
            "max_writes_per_wake" => a.max_writes_per_wake = Some(whole_from_one(k, v, "no cap")?),
            "unattended_coordinator" => a.unattended_coordinator = parse_coord_mode(v)?,
            "unattended_budget" => a.unattended_budget = parse_unattended_budget(v)?,
            "rules" if v == "[]" => a.rules = Vec::new(),
            "rules" => {
                return Err(bad(
                    "rules: write one `- tag: <tag>` line per rule, then its keys on indented lines",
                ));
            }
            "checks" if v == "[]" => a.checks = Vec::new(),
            "checks" => {
                return Err(bad(
                    "checks: write one `- <name>: <command line>` item per line",
                ));
            }
            "ci_mode" => {
                a.ci_mode = match unquote(v).as_str() {
                    "ci" => CiMode::Ci,
                    "local" => CiMode::Local,
                    other => {
                        return Err(bad(format!("ci_mode: '{other}' is not ci or local")));
                    }
                }
            }
            other => a.unknown_keys.push(other.to_string()),
        }
    }
    flush(&mut a, &mut block)?;
    if !closed {
        return Err(bad("the front matter has no closing ---"));
    }
    Ok(Some(a))
}

impl Authority {
    /// `crew/` always ends with a slash (`crew` and `crew/` mean the same).
    pub fn branch_prefix(&self) -> String {
        let p = &self.dev_branch_prefix;
        if p.ends_with('/') {
            p.clone()
        } else {
            format!("{p}/")
        }
    }

    fn owner_only(&self, what: &str) -> bool {
        self.needs_owner.iter().any(|n| n == what)
    }

    /// `assign` of an issue that is not yet on the board creates a board ticket.
    pub fn check_create_ticket(&self) -> Verdict {
        if self.coordinator_may_create_tickets {
            Ok(())
        } else {
            Err(Refusal::new(
                ids::AUTHORITY_NO_TICKET_CREATION,
                "AUTHORITY.md: coordinator_may_create_tickets is false; the owner adds the ticket to the board",
            ))
        }
    }

    /// `ticket split` moves the open part of a ticket to a new ticket.
    pub fn check_split_ticket(&self) -> Verdict {
        if self.coordinator_may_split_tickets {
            Ok(())
        } else {
            Err(Refusal::new(
                ids::AUTHORITY_SPLIT_NOT_ALLOWED,
                "AUTHORITY.md: coordinator_may_split_tickets is false; the owner splits the ticket",
            ))
        }
    }

    /// `done` delivers a PR.
    pub fn check_open_pr(&self) -> Verdict {
        if self.dev_may_open_prs {
            Ok(())
        } else {
            Err(Refusal::new(
                ids::AUTHORITY_NO_PRS,
                "AUTHORITY.md: dev_may_open_prs is false; ask the owner how to deliver",
            ))
        }
    }

    /// A PR from a protected branch is no evidence (spec/tickets#branches: no agent pushes there).
    pub fn check_head_branch(&self, head_ref: &str) -> Verdict {
        if self.protected.iter().any(|p| p == head_ref) {
            Err(Refusal::new(
                ids::EVIDENCE_BRANCH_PROTECTED,
                format!("the PR head '{head_ref}' is a protected branch (AUTHORITY.md: protected)"),
            ))
        } else {
            Ok(())
        }
    }

    /// `merge`: never without the owner's permission. Two keys decide:
    /// `merge` in `needs_owner` (deprecated advice that still wins) over
    /// `coordinator_may_merge: true`.
    pub fn check_merge(&self) -> Verdict {
        if self.owner_only("merge") {
            return Err(Refusal::new(
                ids::AUTHORITY_NEEDS_OWNER,
                "AUTHORITY.md: merge is in needs_owner; only the owner merges (needs_owner is advice from 0.4: set coordinator_may_merge: false instead)",
            ));
        }
        if !self.coordinator_may_merge {
            return Err(Refusal::new(
                ids::AUTHORITY_MERGE_NOT_ALLOWED,
                "AUTHORITY.md: coordinator_may_merge is false; the owner merges",
            ));
        }
        Ok(())
    }
}

/// Keys of AUTHORITY.md that contradict each other (spec/board#contradicting-keys-in-authoritymd).
/// The file is still obeyed; the loader and `start`/`selftest` warn, so the owner's ruling does not
/// look ignored.
impl Authority {
    pub fn contradictions(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.coordinator_may_merge && self.owner_only("merge") {
            v.push(
                "coordinator_may_merge is true, but `merge` is in needs_owner. Effective rule in this release: needs_owner wins, only the owner merges, and the coordinator may NOT merge (nothing is loosened). needs_owner is advice from 0.4, and a later release makes `start` refuse a file with both. Fix: remove `merge` from needs_owner to allow the coordinator, or set coordinator_may_merge: false to say that only the owner merges"
                    .to_string(),
            );
        }
        v
    }

    /// The warning lines of [`Authority::contradictions`], each ending with a newline.
    pub fn contradiction_warnings(&self) -> String {
        self.contradictions()
            .iter()
            .map(|c| format!("warning: AUTHORITY.md contradicts itself: {c}\n"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT_TEMPLATE: &str = "---\n\
initiative: sandbox\n\
owner: owner-login\n\
coordinator_may_create_tickets: true\n\
coordinator_may_split_tickets: true\n\
coordinator_may_merge: false        # true only if the owner allows it\n\
dev_may_open_prs: true\n\
dev_branch_prefix: crew/\n\
protected: [main]\n\
needs_owner: [release, credentials, delete, new-scope, new-repo]\n\
---\n\n# text\n";

    fn parsed(t: &str) -> Authority {
        parse(t).unwrap().unwrap()
    }

    #[test]
    fn the_template_of_init_parses_to_its_own_defaults() {
        let a = parsed(INIT_TEMPLATE);
        assert_eq!(a.owner.as_deref(), Some("owner-login"));
        assert_eq!(a.initiative.as_deref(), Some("sandbox"));
        let d = Authority {
            initiative: a.initiative.clone(),
            owner: a.owner.clone(),
            ..Authority::default()
        };
        assert_eq!(a, d);
        assert!(a.unknown_keys.is_empty());
    }

    #[test]
    fn values_are_read_not_defaulted() {
        let t = INIT_TEMPLATE
            .replace(
                "coordinator_may_create_tickets: true",
                "coordinator_may_create_tickets: false",
            )
            .replace("dev_may_open_prs: true", "dev_may_open_prs: false")
            .replace("dev_branch_prefix: crew/", "dev_branch_prefix: team/x")
            .replace("protected: [main]", "protected: [main, release]")
            .replace(
                "coordinator_may_merge: false",
                "coordinator_may_merge: true",
            );
        let a = parsed(&t);
        assert!(!a.coordinator_may_create_tickets && !a.dev_may_open_prs);
        assert!(a.coordinator_may_merge);
        assert_eq!(a.branch_prefix(), "team/x/");
        assert_eq!(a.protected, vec!["main".to_string(), "release".into()]);
    }

    #[test]
    fn protected_paths_is_a_flow_or_block_list_and_defaults_to_empty() {
        assert!(parsed(INIT_TEMPLATE).protected_paths.is_empty());
        let a = parsed("---\nprotected_paths: [tests/**, \"scripts/ci-*.sh\"]\n---\n");
        assert_eq!(a.protected_paths, vec!["tests/**", "scripts/ci-*.sh"]);
        let b = parsed("---\nprotected_paths:\n  - Makefile\n  - ci/\n---\n");
        assert_eq!(b.protected_paths, vec!["Makefile", "ci/"]);
        // `protected` (branch names) is a different key and stays separate
        assert_eq!(b.protected, vec!["main".to_string()]);
    }

    #[test]
    fn a_bad_protected_paths_entry_is_named_in_the_refusal() {
        for (list, entry) in [
            ("[tests/**, /etc/x]", "'/etc/x'"),
            ("[a/../b]", "'a/../b'"),
            ("[ok, ]x", ""),
        ] {
            let r = parse(&format!("---\nprotected_paths: {list}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter");
            assert!(r.message.contains("protected_paths"), "{}", r.message);
            assert!(r.message.contains(entry), "{}", r.message);
        }
        let r = parse("---\nprotected_paths:\n  - ok\n  - \"\"\n---\n").unwrap_err();
        assert!(
            r.message.contains("protected_paths: an entry is empty"),
            "{}",
            r.message
        );
    }

    #[test]
    fn block_lists_comments_quotes_and_unknown_keys() {
        let a = parsed(
            "---\nowner: \"w\"  # me\nprotected:\n  - main\n  - 'rel'\nneeds_owner: []\nfuture_flag: yes\n---\n",
        );
        assert_eq!(a.owner.as_deref(), Some("w"));
        assert_eq!(a.protected, vec!["main".to_string(), "rel".into()]);
        assert!(a.needs_owner.is_empty());
        assert_eq!(a.unknown_keys, vec!["future_flag".to_string()]);
    }

    #[test]
    fn no_front_matter_is_none_and_a_broken_one_is_refused() {
        assert_eq!(parse("# just text\n").unwrap(), None);
        assert_eq!(parse("").unwrap(), None);
        for bad in [
            "---\ncoordinator_may_merge: maybe\n---\n",
            "---\ndev_may_open_prs: yes\n---\n",
            "---\nprotected: main\n---\n",
            "---\nowner: x\n",
            "---\n- orphan\n---\n",
            "---\n  nested: 1\n---\n",
            "---\nno colon here\n---\n",
            "---\ndev_branch_prefix: a b\n---\n",
            "---\ndev_branch_prefix:\n---\n",
        ] {
            let e = parse(bad).expect_err(bad);
            assert_eq!(e.rule, "authority-bad-front-matter", "{bad}");
        }
    }

    #[test]
    fn ci_ignore_is_read_as_a_block_or_flow_list_and_is_empty_by_default() {
        assert!(Authority::default().ci_ignore.is_empty());
        assert!(parsed("---\nowner: o\n---\n").ci_ignore.is_empty());
        let block = parsed("---\nci_ignore:\n  - deploy-preview\n  - \"lint*\"\n---\n");
        assert_eq!(block.ci_ignore, vec!["deploy-preview", "lint*"]);
        let flow = parsed("---\nci_ignore: [deploy-preview, 'lint*']\n---\n");
        assert_eq!(flow.ci_ignore, block.ci_ignore);
        assert!(flow.unknown_keys.is_empty());
    }

    #[test]
    fn check_timeout_is_one_hour_by_default_and_reads_a_time() {
        assert_eq!(parsed(INIT_TEMPLATE).check_timeout, 3600);
        assert_eq!(parsed("---\ncheck_timeout: 90m\n---\n").check_timeout, 5400);
        assert_eq!(parsed("---\ncheck_timeout: 45\n---\n").check_timeout, 45);
        for v in ["0", "soon", "-5m"] {
            let r = parse(&format!("---\ncheck_timeout: {v}\n---\n")).unwrap_err();
            assert!(r.message.contains("check_timeout"), "{v}: {}", r.message);
        }
    }

    #[test]
    fn check_env_is_a_list_of_variable_names_and_never_a_token() {
        assert!(parsed(INIT_TEMPLATE).check_env.is_empty());
        let a = parsed("---\ncheck_env: [APP_WORDS, _x1]\n---\n");
        assert_eq!(a.check_env, ["APP_WORDS", "_x1"]);
        let b = parsed("---\ncheck_env:\n  - CARGO_TARGET_DIR\n---\n");
        assert_eq!(b.check_env, ["CARGO_TARGET_DIR"]);
        for (v, part) in [
            ("[\"A B\"]", "not the name"),
            ("[1A]", "not the name"),
            ("[A=b]", "not the name"),
            ("[GH_TOKEN]", "not allowed"),
            ("[github_token]", "not allowed"),
            ("[CREWBOARD_API_BASE]", "not allowed"),
        ] {
            let r = parse(&format!("---\ncheck_env: {v}\n---\n")).unwrap_err();
            assert!(r.message.contains(part), "{v}: {}", r.message);
        }
    }

    #[test]
    fn checks_are_named_command_lines_without_a_shell() {
        assert!(parsed(INIT_TEMPLATE).checks.is_empty());
        let a = parsed(
            "---\nchecks:\n  - app: ./check.sh all\n  - \"private: tools/check.py --diff 'origin/main x'\"\n---\n",
        );
        assert_eq!(a.checks.len(), 2);
        assert_eq!(a.checks[0].name, "app");
        assert_eq!(a.checks[0].argv, ["./check.sh", "all"]);
        assert_eq!(
            a.checks[1].argv,
            ["tools/check.py", "--diff", "origin/main x"]
        );
        assert!(parsed("---\nchecks: []\n---\n").checks.is_empty());
        for (text, part) in [
            ("checks:\n  - app\n", "<name>: <command line>"),
            ("checks:\n  - App: x\n", "lower-case"),
            ("checks:\n  - a: x\n  - a: y\n", "used twice"),
            ("checks:\n  - a:\n", "empty"),
            ("checks:\n  - \"a: 'x\"\n", "single quote"),
            ("checks:\n  - a: ../x.sh\n", "must not have `..`"),
            ("checks:\n  - a: t/../../x.sh\n", "must not have `..`"),
            (
                "checks: [a]\n",
                "one `- <name>: <command line>` item per line",
            ),
        ] {
            let r = parse(&format!("---\n{text}---\n")).unwrap_err();
            assert!(r.message.contains(part), "{text}: {}", r.message);
        }
    }

    #[test]
    fn ci_mode_is_ci_by_default_and_reads_ci_and_local() {
        assert_eq!(Authority::default().ci_mode, CiMode::Ci);
        assert_eq!(parsed("---\nowner: o\n---\n").ci_mode, CiMode::Ci);
        assert_eq!(parsed("---\nci_mode: ci\n---\n").ci_mode, CiMode::Ci);
        let local = parsed("---\nci_mode: local   # CI is down\n---\n");
        assert_eq!(local.ci_mode, CiMode::Local);
        assert!(local.ci_mode.is_local() && local.unknown_keys.is_empty());
        assert_eq!(
            parsed("---\nci_mode: \"local\"\n---\n").ci_mode,
            CiMode::Local
        );
        // a commented line is no setting
        assert_eq!(parsed("---\n# ci_mode: local\n---\n").ci_mode, CiMode::Ci);
    }

    #[test]
    fn ci_mode_refuses_any_other_value() {
        for bad in [
            "---\nci_mode: off\n---\n",
            "---\nci_mode: Local\n---\n",
            "---\nci_mode: true\n---\n",
            "---\nci_mode: [local]\n---\n",
            "---\nci_mode:\n---\n",
            "---\nci_mode:\n  - local\n---\n",
        ] {
            let e = parse(bad).expect_err(bad);
            assert_eq!(e.rule, "authority-bad-front-matter", "{bad}");
        }
    }

    #[test]
    fn ci_ignore_refuses_a_lone_star_and_a_star_inside_the_name() {
        for bad in [
            "---\nci_ignore: [\"*\"]\n---\n",
            "---\nci_ignore:\n  - \"*\"\n---\n",
            "---\nci_ignore: [\"a*b\"]\n---\n",
            "---\nci_ignore: [\"*a\"]\n---\n",
            "---\nci_ignore: [\"a**\"]\n---\n",
            "---\nci_ignore: true\n---\n",
        ] {
            let e = parse(bad).expect_err(bad);
            assert_eq!(e.rule, "authority-bad-front-matter", "{bad}");
        }
    }

    #[test]
    fn ci_ignored_matches_exactly_or_by_prefix_and_nothing_else() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = l(&["deploy-preview", "lint*"]);
        assert!(ci_ignored(&list, "deploy-preview"));
        assert!(ci_ignored(&list, "lint"));
        assert!(ci_ignored(&list, "lint (ubuntu)"));
        assert!(!ci_ignored(&list, "deploy-preview-2"));
        assert!(!ci_ignored(&list, "Deploy-Preview"));
        assert!(!ci_ignored(&list, "my-lint"));
        assert!(!ci_ignored(&[], "deploy-preview"));
    }

    #[test]
    fn ticket_creation_follows_the_flag_in_both_directions() {
        assert!(Authority::default().check_create_ticket().is_ok());
        let off = Authority {
            coordinator_may_create_tickets: false,
            ..Authority::default()
        };
        assert_eq!(
            off.check_create_ticket().unwrap_err().rule,
            "authority-no-ticket-creation"
        );
    }

    #[test]
    fn splitting_follows_the_flag_in_both_directions() {
        assert!(Authority::default().check_split_ticket().is_ok());
        let off = Authority {
            coordinator_may_split_tickets: false,
            ..Authority::default()
        };
        assert_eq!(
            off.check_split_ticket().unwrap_err().rule,
            "authority-split-not-allowed"
        );
    }

    #[test]
    fn prs_follow_the_flag_in_both_directions() {
        assert!(Authority::default().check_open_pr().is_ok());
        let off = Authority {
            dev_may_open_prs: false,
            ..Authority::default()
        };
        assert_eq!(off.check_open_pr().unwrap_err().rule, "authority-no-prs");
    }

    #[test]
    fn a_protected_head_branch_is_refused_and_another_passes() {
        let a = Authority::default();
        assert_eq!(
            a.check_head_branch("main").unwrap_err().rule,
            "evidence-branch-protected"
        );
        assert!(a.check_head_branch("crew/x@y/3-work").is_ok());
        assert!(a.check_head_branch("main-fix").is_ok());
    }

    #[test]
    fn the_branch_prefix_always_ends_with_a_slash() {
        let mut a = Authority::default();
        assert_eq!(a.branch_prefix(), "crew/");
        a.dev_branch_prefix = "crew".into();
        assert_eq!(a.branch_prefix(), "crew/");
    }

    fn with_merge_advice() -> Authority {
        Authority {
            needs_owner: vec!["merge".into(), "release".into()],
            ..Authority::default()
        }
    }

    #[test]
    fn merge_is_refused_by_the_flag_and_by_a_merge_entry_of_needs_owner_and_allowed_only_by_both_keys()
     {
        // default: the flag is false, and `merge` is not in the default advice list
        assert!(
            !Authority::default()
                .needs_owner
                .iter()
                .any(|n| n == "merge")
        );
        assert_eq!(
            Authority::default().check_merge().unwrap_err().rule,
            "authority-merge-not-allowed"
        );
        // flag false and `merge` listed: the flag refuses first, the file still holds both
        let a = Authority {
            coordinator_may_merge: false,
            ..with_merge_advice()
        };
        assert_eq!(a.check_merge().unwrap_err().rule, "authority-needs-owner");
        // flag true and no `merge` entry: allowed
        let b = Authority {
            coordinator_may_merge: true,
            ..Authority::default()
        };
        assert!(b.check_merge().is_ok());
        // flag true but `merge` still listed: the old file keeps its stricter meaning
        let c = Authority {
            coordinator_may_merge: true,
            ..with_merge_advice()
        };
        let r = c.check_merge().unwrap_err();
        assert_eq!(r.rule, "authority-needs-owner");
        assert!(
            r.message
                .contains("set coordinator_may_merge: false instead"),
            "{}",
            r.message
        );
    }

    #[test]
    fn check_passes_is_a_whole_number_from_one_and_one_without_the_key() {
        assert_eq!(parsed("---\ninitiative: x\n---\n").check_passes, 1);
        assert_eq!(parsed(INIT_TEMPLATE).check_passes, 1);
        assert_eq!(Authority::default().check_passes, 1);
        assert_eq!(parsed("---\ncheck_passes: 3\n---\n").check_passes, 3);
        assert_eq!(parsed("---\ncheck_passes: 10\n---\n").check_passes, 10);
        let r = parse("---\ncheck_passes: 11\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
        assert!(
            r.message.contains("check_passes: '11' is more than 10"),
            "{}",
            r.message
        );
        assert_eq!(
            parsed("---\ncheck_passes: \"2\" # two passes\n---\n").check_passes,
            2
        );
        for v in ["0", "-1", "three", "2.5", "[3]", "true"] {
            let r = parse(&format!("---\ncheck_passes: {v}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter", "{v}");
            assert!(r.message.contains("check_passes"), "{v}: {}", r.message);
        }
        let r = parse("---\ncheck_passes:\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
    }

    #[test]
    fn max_rounds_is_a_whole_number_from_one_and_off_without_the_key() {
        assert_eq!(parsed("---\ninitiative: x\n---\n").max_rounds, None);
        assert_eq!(Authority::default().max_rounds, None);
        assert_eq!(parsed("---\nmax_rounds: 3\n---\n").max_rounds, Some(3));
        assert_eq!(parsed("---\nmax_rounds: 1\n---\n").max_rounds, Some(1));
        assert_eq!(
            parsed("---\nmax_rounds: \"2\" # two rounds\n---\n").max_rounds,
            Some(2)
        );
        // refused: 0 (no limit is "no key"), a negative number, a word, a fraction, no value
        for v in ["0", "-1", "three", "2.5", "[3]", "true"] {
            let r = parse(&format!("---\nmax_rounds: {v}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter", "{v}");
            assert!(r.message.contains("max_rounds"), "{}", r.message);
        }
        let r = parse("---\nmax_rounds:\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
    }

    #[test]
    fn owner_wait_days_is_a_whole_number_from_one_and_three_without_the_key() {
        assert_eq!(parsed("---\ninitiative: x\n---\n").owner_wait_days, 3);
        assert_eq!(
            Authority::default().owner_wait_days,
            DEFAULT_OWNER_WAIT_DAYS
        );
        for (v, n) in [("1", 1), ("3", 3), ("14", 14), ("\"7\" # a week", 7)] {
            assert_eq!(
                parsed(&format!("---\nowner_wait_days: {v}\n---\n")).owner_wait_days,
                n,
                "{v}"
            );
        }
        // refused: 0, a negative number, a word, a fraction, a list, a bool, no value
        for v in ["0", "-1", "three", "2.5", "[3]", "true"] {
            let r = parse(&format!("---\nowner_wait_days: {v}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter", "{v}");
            assert!(r.message.contains("owner_wait_days"), "{}", r.message);
        }
        let r = parse("---\nowner_wait_days:\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
    }

    #[test]
    fn max_writes_per_wake_is_a_whole_number_from_one_and_off_without_the_key() {
        assert_eq!(
            parsed("---\ninitiative: x\n---\n").max_writes_per_wake,
            None
        );
        assert_eq!(Authority::default().max_writes_per_wake, None);
        assert_eq!(
            parsed("---\nmax_writes_per_wake: 40\n---\n").max_writes_per_wake,
            Some(40)
        );
        assert_eq!(
            parsed("---\nmax_writes_per_wake: \"1\" # one write\n---\n").max_writes_per_wake,
            Some(1)
        );
        for v in ["0", "-1", "forty", "2.5", "[3]", "true"] {
            let r = parse(&format!("---\nmax_writes_per_wake: {v}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter", "{v}");
            assert!(r.message.contains("max_writes_per_wake"), "{}", r.message);
        }
        let r = parse("---\nmax_writes_per_wake:\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
    }

    #[test]
    fn unattended_coordinator_is_off_by_default_and_takes_three_values() {
        assert_eq!(
            parsed("---\ninitiative: x\n---\n").unattended_coordinator,
            CoordMode::Off
        );
        assert_eq!(Authority::default().unattended_coordinator, CoordMode::Off);
        for (v, mode) in [
            ("off", CoordMode::Off),
            ("verify", CoordMode::Verify),
            ("verify-and-merge", CoordMode::VerifyAndMerge),
            ("\"verify\" # with a budget", CoordMode::Verify),
        ] {
            let a = parsed(&format!("---\nunattended_coordinator: {v}\n---\n"));
            assert_eq!(a.unattended_coordinator, mode, "{v}");
            assert_eq!(a.unattended_coordinator.is_off(), mode == CoordMode::Off);
            // only the one value that names the merge allows it
            assert_eq!(
                a.unattended_coordinator.merges(),
                mode == CoordMode::VerifyAndMerge
            );
        }
        assert!(!Authority::default().unattended_coordinator.merges());
        for mode in [CoordMode::Off, CoordMode::Verify, CoordMode::VerifyAndMerge] {
            assert_eq!(CoordMode::parse(mode.as_str()), Some(mode));
        }
        // refused: every other value, so a typo cannot switch the coordinator on or leave the
        // owner in the belief that it is on
        for v in [
            "true",
            "on",
            "yes",
            "Verify",
            "merge",
            "verify-and-merge-all",
            "[verify]",
        ] {
            let r = parse(&format!("---\nunattended_coordinator: {v}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter", "{v}");
            assert!(
                r.message.contains("unattended_coordinator"),
                "{}",
                r.message
            );
        }
        let r = parse("---\nunattended_coordinator:\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
    }

    #[test]
    fn unattended_budget_is_a_whole_number_from_1_to_50_and_10_without_the_key() {
        assert_eq!(parsed("---\ninitiative: x\n---\n").unattended_budget, 10);
        assert_eq!(Authority::default().unattended_budget, 10);
        for (v, n) in [
            ("1", 1),
            ("10", 10),
            ("50", 50),
            ("\"7\" # a week of one", 7),
        ] {
            assert_eq!(
                parsed(&format!("---\nunattended_budget: {v}\n---\n")).unattended_budget,
                n,
                "{v}"
            );
        }
        for v in ["0", "51", "-1", "ten", "2.5", "[3]", "true"] {
            let r = parse(&format!("---\nunattended_budget: {v}\n---\n")).unwrap_err();
            assert_eq!(r.rule, "authority-bad-front-matter", "{v}");
            assert!(r.message.contains("unattended_budget"), "{}", r.message);
        }
        let r = parse("---\nunattended_budget:\n---\n").unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
    }

    #[test]
    fn every_enforced_key_is_read_and_needs_owner_is_advice_only() {
        for k in ENFORCED_KEYS {
            let value = match k {
                "coordinator_may_create_tickets"
                | "coordinator_may_split_tickets"
                | "coordinator_may_merge"
                | "dev_may_open_prs"
                | "daily_digest" => "true",
                "protected" | "ci_ignore" | "protected_paths" | "check_env" => "[a]",
                "check_read" => "[/opt/sdk]",
                "check_network" => "false",
                "check_isolation" => "sandbox",
                "former_repos" | "checks" | "rules" => "[]",
                "ci_mode" => "ci",
                "check_timeout" => "30m",
                "max_rounds" | "owner_wait_days" | "max_writes_per_wake" | "check_passes" => "3",
                "unattended_coordinator" => "verify",
                "unattended_budget" => "5",
                _ => "x",
            };
            let a = parsed(&format!("---\n{k}: {value}\n---\n"));
            assert!(
                a.unknown_keys.is_empty(),
                "{k} is unknown: {:?}",
                a.unknown_keys
            );
        }
        assert_eq!(ADVICE_KEYS, ["needs_owner"]);
        assert!(!ENFORCED_KEYS.contains(&"needs_owner"));
        // control: a key that is in neither list is noted as unknown
        assert_eq!(
            parsed("---\nmade_up: 1\n---\n").unknown_keys,
            vec!["made_up".to_string()]
        );
    }

    /// One `rules:` entry with the keys of `keys` (`key: value` lines, the first one after `- `).
    fn rule_item(keys: &[(&str, &str)]) -> String {
        keys.iter()
            .enumerate()
            .map(|(i, (k, v))| {
                let lead = if i == 0 { "  - " } else { "    " };
                format!("{lead}{k}: {v}\n")
            })
            .collect()
    }

    /// The six keys of a valid entry for `tag`.
    fn rule_keys(tag: &str) -> Vec<(&str, &str)> {
        vec![
            ("tag", tag),
            ("since", "2026-11-20"),
            ("review", "2026-12-20"),
            ("evidence", "\"#41, #44, #47\"  # the tickets"),
            ("retire_when", "no fail in 30 days"),
            ("rule", "'checks: fmt in every Gate'"),
        ]
    }

    fn rules_text(items: &[String]) -> String {
        format!(
            "---\nowner: o\nrules:\n{}needs_owner: []\n---\n",
            items.concat()
        )
    }

    #[test]
    fn rules_is_a_block_list_of_entries_with_six_keys_and_empty_by_default() {
        assert!(parsed(INIT_TEMPLATE).rules.is_empty());
        assert!(Authority::default().rules.is_empty());
        assert!(parsed("---\nrules: []\n---\n").rules.is_empty());
        let mut second = rule_keys("gate-part");
        second.reverse();
        let t = rules_text(&[
            rule_item(&rule_keys("formatter")),
            // a comment line and a blank line inside the list
            "    # a comment of the owner\n\n".to_string(),
            rule_item(&second),
        ]);
        let a = parsed(&t);
        assert_eq!(a.rules.len(), 2);
        assert_eq!(
            a.rules[0],
            RuleEntry {
                tag: "formatter".into(),
                since: "2026-11-20".into(),
                review: "2026-12-20".into(),
                // a `#` inside quotes is text; the comment after the quote is not
                evidence: "#41, #44, #47".into(),
                retire_when: "no fail in 30 days".into(),
                rule: "checks: fmt in every Gate".into(),
            }
        );
        // the order of the keys of an entry does not matter
        assert_eq!(a.rules[1].tag, "gate-part");
        assert_eq!(a.rules[1].rule, a.rules[0].rule);
        // the key after the list is read as before
        assert!(a.needs_owner.is_empty() && a.unknown_keys.is_empty());
        // an item at column 0, a plain text that ends at a comment, review on the day of since
        let t = "---\nrules:\n- tag: check-tests\n  since: 2026-11-20\n  review: 2026-11-20\n  evidence: tickets 4 and 5 # where\n  retire_when: never\n  rule: one more check\n---\n";
        let r = &parsed(t).rules[0];
        assert_eq!(
            (r.tag.as_str(), r.evidence.as_str()),
            ("check-tests", "tickets 4 and 5")
        );
        assert_eq!(r.review, r.since);
    }

    #[test]
    fn a_bad_rules_entry_is_refused_with_its_cause() {
        let with = |k: &str, v: &str| {
            let keys: Vec<(&str, &str)> = rule_keys("formatter")
                .into_iter()
                .map(|(kk, vv)| if kk == k { (kk, v) } else { (kk, vv) })
                .collect();
            rules_text(&[rule_item(&keys)])
        };
        let without = |k: &str| {
            let keys: Vec<(&str, &str)> = rule_keys("formatter")
                .into_iter()
                .filter(|(kk, _)| *kk != k)
                .collect();
            rules_text(&[rule_item(&keys)])
        };
        let long = "x".repeat(MAX_RULE_TEXT + 1);
        let at_limit = "x".repeat(MAX_RULE_TEXT);
        let tag_25 = "a".repeat(25);
        for (text, part) in [
            (with("tag", "Formatter"), "is not a tag"),
            (with("tag", &tag_25), "is not a tag"),
            (with("tag", "fmt_x"), "is not a tag"),
            (with("tag", "\"\""), "is not a tag"),
            (
                with("since", "2026-02-30"),
                "since: '2026-02-30' is not a day",
            ),
            (with("since", "2026-11-2"), "is not a day"),
            (
                with("review", "2026/12/20"),
                "review: '2026/12/20' is not a day",
            ),
            (with("review", "2026-12-20T00:00:00Z"), "is not a day"),
            (
                with("review", "2026-11-19"),
                "review 2026-11-19 is before since 2026-11-20",
            ),
            (with("rule", &long), "rule has 201 bytes; at most 200"),
            (with("evidence", "\"\""), "evidence is empty"),
            (
                with("retire_when", "\"a\u{7}b\""),
                "retire_when has a control character",
            ),
            (
                with("rule", "\"a\u{2028}b\""),
                "rule has a control character",
            ),
            (with("rule", "\"open"), "rule: a quote is not closed"),
            (with("rule", "\"a\" b"), "only a comment may follow"),
            (without("review"), "review is missing"),
            (without("tag"), "tag is missing"),
            (
                rules_text(&[format!(
                    "{}    tag: other\n",
                    rule_item(&rule_keys("formatter"))
                )]),
                "tag is given twice",
            ),
            (
                rules_text(&[format!(
                    "{}    owner: x\n",
                    rule_item(&rule_keys("formatter"))
                )]),
                "unknown key 'owner'",
            ),
            (
                rules_text(&[format!(
                    "{}    no colon\n",
                    rule_item(&rule_keys("formatter"))
                )]),
                "is not key: value",
            ),
            (
                rules_text(&[
                    rule_item(&rule_keys("formatter")),
                    rule_item(&rule_keys("formatter")),
                ]),
                "the tag 'formatter' has two entries",
            ),
            (
                "---\nrules:\n    tag: formatter\n---\n".to_string(),
                "comes before the first",
            ),
            (
                "---\nrules: [formatter]\n---\n".to_string(),
                "one `- tag: <tag>` line per rule",
            ),
            (
                "---\nrules: formatter\n---\n".to_string(),
                "one `- tag: <tag>` line per rule",
            ),
            (
                "---\nrules:\n  - { tag: formatter }\n---\n".to_string(),
                "unknown key",
            ),
        ] {
            let r = parse(&text).expect_err(&text);
            assert_eq!(r.rule, "authority-bad-front-matter", "{text}");
            assert!(r.message.contains(part), "{part:?} not in {:?}", r.message);
            assert!(r.message.starts_with("rules: "), "{}", r.message);
            // a refusal never prints a control character of the file
            assert!(crate::base::quoted::is_plain(&r.message), "{:?}", r.message);
        }
        // the limits themselves pass
        assert_eq!(parsed(&with("rule", &at_limit)).rules[0].rule, at_limit);
        assert_eq!(parsed(&with("tag", &"a".repeat(24))).rules[0].tag.len(), 24);
    }

    #[test]
    fn a_rule_tag_is_a_typed_tag_or_check_and_the_name_of_a_check() {
        // `check-` and a check name of 20 bytes: 26 bytes, more than a typed tag may have
        let long_check = format!("check-{}", "a".repeat(20));
        assert_eq!(long_check.len(), 26);
        let t = rules_text(&[rule_item(&rule_keys(&long_check))]);
        assert_eq!(parsed(&t).rules[0].tag, long_check);
        // the longest check name, 32 bytes
        let longest = format!("check-{}", "b".repeat(32));
        assert_eq!(
            parsed(&rules_text(&[rule_item(&rule_keys(&longest))])).rules[0].tag,
            longest
        );
        // refused: a check name of 33 bytes, a check name that starts with `-`, and a typed tag
        // of 25 bytes that does not start with `check-`
        for tag in [
            format!("check-{}", "c".repeat(33)),
            format!("check--{}", "d".repeat(20)),
            "e".repeat(25),
        ] {
            let r = parse(&rules_text(&[rule_item(&rule_keys(&tag))])).unwrap_err();
            assert!(r.message.contains("is not a tag"), "{tag}: {}", r.message);
        }
    }

    #[test]
    fn a_quoted_rule_value_takes_only_a_comment_after_a_space_behind_it() {
        let value = |v: &str| {
            let keys: Vec<(&str, &str)> = rule_keys("formatter")
                .into_iter()
                .map(|(k, x)| if k == "rule" { (k, v) } else { (k, x) })
                .collect();
            parse(&rules_text(&[rule_item(&keys)]))
        };
        assert_eq!(
            value("\"a # b\" # c").unwrap().unwrap().rules[0].rule,
            "a # b"
        );
        assert_eq!(value("'a'\t# c").unwrap().unwrap().rules[0].rule, "a");
        assert_eq!(value("\"a\"   ").unwrap().unwrap().rules[0].rule, "a");
        for v in ["\"a\"#c", "'a'#", "\"a\"b", "\"a\" b # c"] {
            let r = value(v).unwrap_err();
            assert!(
                r.message.contains("only a comment may follow"),
                "{v}: {}",
                r.message
            );
        }
    }

    #[test]
    fn the_keys_after_a_rules_block_are_read_as_before_and_none_hides_in_an_entry() {
        let entry = rule_item(&rule_keys("formatter"));
        // (a) a key at column 0 after an entry is a key of the front matter
        let a = parsed(&format!(
            "---\nrules:\n{entry}coordinator_may_merge: true\n---\n"
        ));
        assert!(a.coordinator_may_merge);
        assert_eq!(a.rules.len(), 1);
        // (b) the same key indented inside an entry is no key of the front matter: refused
        let r = parse(&format!(
            "---\nrules:\n{entry}    coordinator_may_merge: true\n---\n"
        ))
        .unwrap_err();
        assert!(
            r.message.contains("unknown key 'coordinator_may_merge'"),
            "{}",
            r.message
        );
        // (c) a list item at column 0 inside the block is an entry with an unknown key: refused
        let r = parse(&format!(
            "---\nrules:\n{entry}- coordinator_may_merge: true\n---\n"
        ))
        .unwrap_err();
        assert!(
            r.message
                .contains("rules: entry 2: unknown key 'coordinator_may_merge'"),
            "{}",
            r.message
        );
        // (d) a block list after `rules:` gets its own items
        let d = parsed(&format!(
            "---\nrules:\n{entry}protected_paths:\n  - tests/**\n  - ci/\n---\n"
        ));
        assert_eq!(d.protected_paths, ["tests/**", "ci/"]);
        assert_eq!(d.rules.len(), 1);
        // (e) a plain value after the block still ends at its comment
        let e = parsed(&format!(
            "---\nrules:\n{entry}dev_branch_prefix: team/ # c\n---\n"
        ));
        assert_eq!(e.dev_branch_prefix, "team/");
        // control: a key at column 0 before `rules:` is read too
        let f = parsed(&format!(
            "---\ncoordinator_may_merge: true\nrules:\n{entry}---\n"
        ));
        assert!(f.coordinator_may_merge && f.rules.len() == 1);
    }

    #[test]
    fn rules_has_at_most_fifty_entries() {
        let items = |n: usize| -> Vec<String> {
            (0..n)
                .map(|i| rule_item(&rule_keys(&format!("tag-{i}"))))
                .collect()
        };
        assert_eq!(parsed(&rules_text(&items(MAX_RULES))).rules.len(), 50);
        let r = parse(&rules_text(&items(MAX_RULES + 1))).unwrap_err();
        assert_eq!(r.rule, "authority-bad-front-matter");
        assert!(
            r.message.contains("rules: 51 entries; at most 50"),
            "{}",
            r.message
        );
    }

    #[test]
    fn contradicting_merge_keys_warn_and_a_consistent_file_is_silent() {
        // a file that contradicts itself: coordinator_may_merge true and merge still in needs_owner
        let c = Authority {
            coordinator_may_merge: true,
            ..with_merge_advice()
        };
        let w = c.contradiction_warnings();
        assert!(
            w.contains("coordinator_may_merge") && w.contains("needs_owner") && w.contains("wins"),
            "{w}"
        );
        // control: the defaults, and a file that allows the merge cleanly, are silent
        assert_eq!(Authority::default().contradiction_warnings(), "");
        let ok = Authority {
            coordinator_may_merge: true,
            needs_owner: vec!["release".into()],
            ..Authority::default()
        };
        assert_eq!(ok.contradiction_warnings(), "");
        // the file text parses to the same verdict
        let t = "---\ncoordinator_may_merge: true\nneeds_owner: [merge, release]\n---\n";
        assert_eq!(parse(t).unwrap().unwrap().contradictions().len(), 1);
        // the note names the effective rule, and the behaviour is unchanged: merge stays refused
        assert!(w.contains("Effective rule"), "{w}");
        assert!(w.contains("coordinator may NOT merge"), "{w}");
        assert!(w.contains("nothing is loosened"), "{w}");
        assert_eq!(c.check_merge().unwrap_err().rule, "authority-needs-owner");
    }

    #[test]
    fn former_repos_is_a_block_list_of_name_and_cutoff() {
        let t = "---\nowner: o\nformer_repos:\n  - { name: old-owner/old-repo, until: 2026-11-01T12:00:00Z }  # moved\n  - {name: \"first/one\", until: 2026-06-01T00:00:00Z}\n---\n";
        let a = parsed(t);
        assert_eq!(a.former_repos.len(), 2);
        assert_eq!(a.former_repos[0].name, "old-owner/old-repo");
        assert_eq!(a.former_repos[0].until.as_str(), "2026-11-01T12:00:00Z");
        assert_eq!(a.former_repos[1].name, "first/one");
        assert!(a.unknown_keys.is_empty());
        // control: absent or empty means none
        assert!(parsed("---\nowner: o\n---\n").former_repos.is_empty());
        assert!(
            parsed("---\nowner: o\nformer_repos: []\n---\n")
                .former_repos
                .is_empty()
        );
    }

    #[test]
    fn a_bad_former_repos_entry_is_refused_not_ignored() {
        for item in [
            "{ name: old-owner/old-repo }",
            "{ until: 2026-11-01T12:00:00Z }",
            "{ name: old, until: 2026-11-01T12:00:00Z }",
            "{ name: a/b/c, until: 2026-11-01T12:00:00Z }",
            "{ name: a/b, until: 2026-11-01 }",
            "{ name: a/b, until: 2026-11-01T12:00:00+01:00 }",
            "{ name: a/b, until: 2026-11-01T12:00:00Z, extra: 1 }",
            "{ name: a/b, name: c/d, until: 2026-11-01T12:00:00Z }",
            "name: a/b",
            "old-owner/old-repo",
        ] {
            let t = format!("---\nformer_repos:\n  - {item}\n---\n");
            let e = parse(&t).unwrap_err();
            assert_eq!(e.rule, "authority-bad-front-matter", "{item}");
        }
        // the same name twice, and a flow list of maps (not supported)
        let twice = "---\nformer_repos:\n  - { name: a/b, until: 2026-11-01T12:00:00Z }\n  - { name: A/B, until: 2026-12-01T12:00:00Z }\n---\n";
        assert!(parse(twice).is_err());
        let flow = "---\nformer_repos: [{ name: a/b, until: 2026-11-01T12:00:00Z }]\n---\n";
        assert!(parse(flow).is_err());
    }

    #[test]
    fn a_former_name_of_a_repo_of_the_initiative_is_refused_in_any_case() {
        let t =
            "---\nformer_repos:\n  - { name: Acme/Widgets, until: 2026-11-01T12:00:00Z }\n---\n";
        let former = parse(t).unwrap().unwrap().former_repos;
        let repos = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let e = check_former_against_repos(&former, &repos(&["acme/widgets", "acme/gadgets"]))
            .unwrap_err();
        assert_eq!(e.rule, "authority-bad-front-matter");
        assert!(
            e.message.contains("the current main repo (acme/widgets)"),
            "{}",
            e.message
        );
        let e =
            check_former_against_repos(&former, &repos(&["acme/new", "ACME/WIDGETS"])).unwrap_err();
        assert!(
            e.message
                .contains("a repo of the initiative (ACME/WIDGETS)"),
            "{}",
            e.message
        );
        // control: a name that no repo of the initiative has
        assert!(check_former_against_repos(&former, &repos(&["acme/new", "acme/gadgets"])).is_ok());
    }

    #[test]
    fn the_sandbox_keys_parse_and_check_read_keeps_the_secrets_out() {
        let a = parsed(
            "---\ncheck_isolation: sandbox\ncheck_network: true\ncheck_read: [~/.cargo, /opt/sdk]\n---\n",
        );
        assert_eq!(a.check_isolation, Isolation::Sandbox);
        assert!(a.check_network);
        assert_eq!(
            a.check_read,
            vec!["~/.cargo".to_string(), "/opt/sdk".to_string()]
        );
        let d = parsed("---\ninitiative: x\n---\n");
        assert_eq!(d.check_isolation, Isolation::None);
        assert!(!d.check_network && d.check_read.is_empty());
        let block = parsed("---\ncheck_read:\n  - ~/.rustup\n  - /nix/store\n---\n");
        assert_eq!(
            block.check_read,
            vec!["~/.rustup".to_string(), "/nix/store".to_string()]
        );
        for (v, want) in [
            ("check_isolation: container", "not built yet"),
            ("check_isolation: strong", "is not none or sandbox"),
            ("check_network: yes", "is not true or false"),
            ("check_read: [relative/dir]", "not an absolute path"),
            ("check_read: [/]", "every file of the host user"),
            ("check_read: [~]", "not an absolute path"),
            ("check_read: [~/]", "not an absolute path"),
            ("check_read: [~/.ssh]", "a secret of the host user"),
            (
                "check_read: [/home/u/.ssh/keys]",
                "a secret of the host user",
            ),
            ("check_read: [~/.config]", "a secret of the host user"),
            ("check_read: [~/.config/gh]", "a secret of the host user"),
            ("check_read: [~/.local/state]", "a secret of the host user"),
            ("check_read: [~/.gnupg]", "a secret of the host user"),
            ("check_read: [/opt/../home]", "has a '..'"),
        ] {
            let r = parse(&format!("---\n{v}\n---\n")).unwrap_err();
            assert!(r.message.contains(want), "{v}: {}", r.message);
        }
        // a path that only looks near a secret is fine
        let ok =
            parsed("---\ncheck_read: [~/.config/rustup, ~/.local/share/x, /srv/ssh-tools]\n---\n");
        assert_eq!(ok.check_read.len(), 3);
    }
}
