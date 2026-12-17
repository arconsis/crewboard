//! The contexts of a command: the options of the CLI (`Global`), the board client (`Ctx`), an
//! agent's own context (`AgentCtx`) and the registry world (`World`). The token checks are in
//! `token`.
//!
//! This module sits below the commands (`ops`), the wake flow and the unread helpers: they all
//! import it, and it imports none of them.

mod authority_file;
mod backend;
mod registry_view;
mod token;

use crate::backend::hosting::Hosting;
use crate::backend::optional;
use crate::base::BackendError;
use crate::board::{Board, FieldValue, ItemRef};
use crate::comments::Comment;
use crate::config::{AgentConfig, BoardConfig, ConfigDir, load_key};
use crate::error::{CbError, CbResult};
use crate::feed;
use crate::github::Client;
use crate::items::ItemSnapshot;
use crate::protocol::names::AgentName;
use crate::registry::{Registry, Trust, build_trust, resolve};
use crate::rules::fields::{Field, WriteCtx};
use crate::rules::lifecycle::State;
use crate::services::Reader;
use crate::state::StateCache;
use ssh_key::PrivateKey;
use std::collections::HashMap;
use std::path::PathBuf;

pub use authority_file::{authority_text, load_authority, load_authority_quiet};
pub use backend::{Backend, TokenRole};
pub use registry_view::{
    agent_liveness, agent_since, agent_wake_failing, is_coordinator, registry_late_msgs,
    registry_msgs,
};
pub use token::{
    IdentityMode, judge_agent, judge_agent_account, judge_agent_token, judge_owner, require_agent,
    require_maintainer, require_root_owner,
};

/// The text of the authority file on the default branch of the main repo; `None` if it is not
/// there. A REST read by `owner/name`, so it follows a transfer or rename redirect. A file that
/// is there but has no text (a directory, a file over the size limit of the API, text that is
/// not UTF-8) is an error ([`trust_text`]), never an empty file: an empty file would mean the
/// defaults.
pub fn fetch_authority_text(client: &Client, repo: &str, path: &str) -> CbResult<Option<String>> {
    let got = optional(client.default_branch_file(repo, path))?;
    got.map(|f| trust_text(repo, path, f.text)).transpose()
}

/// The text of a trust file that is there (`AUTHORITY.md`, the board file, a file that `init`
/// compares), or the error `<repo>/<path> <why>` when the answer has no text. The one rule for
/// every read of a trust file: a file that cannot be read is never taken as empty.
pub fn trust_text(repo: &str, path: &str, text: Result<String, String>) -> CbResult<String> {
    text.map_err(|why| CbError::config(format!("{repo}/{path} {why}")))
}

/// Read AUTHORITY.md of the main repo once where the context loads. The text is kept in the
/// context ([`Ctx::authority_text_cached`]) and the former repo names (`former_repos`) come
/// from it; the signature checks get them as an argument (`BoardConfig::former_for`) and read
/// nothing. A read that fails, a missing file or a bad front matter give no former names (fail
/// closed: a message signed under a former name stays invalid) and one warning. A failed read
/// is not kept: a later [`authority_text`] reads again and reports its own error.
fn read_authority(
    client: &Client,
    cfg: &BoardConfig,
) -> (
    Vec<crate::protocol::former::FormerRepo>,
    Option<Option<String>>,
) {
    let read = fetch_authority_text(client, cfg.main_repo(), &cfg.authority);
    let former = read
        .as_ref()
        .map_err(|e| CbError::Network(BackendError::Shape(e.to_string())))
        .and_then(|t| Ok(t.as_deref().map(crate::authority::parse).transpose()?))
        .and_then(|a| {
            if let Some(Some(a)) = &a {
                crate::authority::check_former_against_repos(&a.former_repos, &cfg.repos)?;
            }
            Ok(a)
        });
    let (former, kept) = match (&read, former) {
        (Ok(t), Ok(Some(Some(a)))) => (a.former_repos, Some(t.clone())),
        (Ok(t), Ok(_)) => (Vec::new(), Some(t.clone())),
        (Ok(t), Err(e)) => {
            warn_former(&cfg.authority, &e);
            (Vec::new(), Some(t.clone()))
        }
        (Err(e), _) => {
            warn_former(&cfg.authority, e);
            (Vec::new(), None)
        }
    };
    (former, kept)
}

/// The variable that names the count file of the write cap of a wake; the wake sets it.
pub use crate::github::write_cap::{BROKEN_MARK, WAKE_WRITES_ENV, WAKE_WRITES_FILE};

/// Set the write cap of a wake on the client (spec/agents#write-cap-per-wake): in a child of a
/// wake that has a count file, for an agent whose board item does not have the `Role`
/// Coordinator (a coordinator keeps its own daily caps), with `max_writes_per_wake` in the
/// AUTHORITY.md that the context read. The item is read only when the key is set. When the cap
/// cannot be set up, one line `write cap off: <reason>` goes to stderr: AUTHORITY.md not read,
/// a front matter that does not parse, a count file that is missing or not writable.
fn install_write_cap(ctx: &Ctx, item_id: &crate::base::ItemId) {
    use crate::github::write_cap::{WakeWrites, WriteCap, check_file, wake_writes};
    let ww = wake_writes();
    // outside a wake nothing counts; a `--tick` unit gives its model no count file
    if matches!(ww, WakeWrites::NotInWake | WakeWrites::NoFile) {
        return;
    }
    let off = |why: &str| eprintln!("write cap off: {why}");
    let a = match ctx.authority_text_cached() {
        None => return off("AUTHORITY.md could not be read"),
        Some(None) => return,
        Some(Some(t)) => match crate::authority::parse(&t) {
            Ok(Some(a)) => a,
            Ok(None) => return,
            Err(e) => {
                return off(&format!(
                    "the front matter of AUTHORITY.md does not parse: {e}"
                ));
            }
        },
    };
    let Some(cap) = a.max_writes_per_wake else {
        return;
    };
    // a read that fails caps the agent: a coordinator is known only from its item
    if let Ok(item) = ctx.board.read_item(ctx.client(), item_id)
        && item
            .get(Field::Role)
            .is_some_and(|r| r.eq_ignore_ascii_case("coordinator"))
    {
        return;
    }
    match ww {
        WakeWrites::File(f) => match check_file(&f) {
            Ok(()) => ctx.client().set_write_cap(WriteCap::new(f, cap)),
            Err(why) => off(&why),
        },
        WakeWrites::Broken(why) => ctx.client().set_write_cap(WriteCap::broken(why, cap)),
        WakeWrites::NotInWake | WakeWrites::NoFile => {}
    }
}

fn warn_former(authority: &str, e: &dyn std::fmt::Display) {
    eprintln!("warning: former repo names not read from {authority}: {e}");
}

/// Options shared by all commands.
#[derive(Debug, Clone, Default)]
pub struct Global {
    pub config_dir: Option<PathBuf>,
    pub initiative: Option<String>,
    pub initiative_file: Option<PathBuf>,
    /// `start` or `join` with `--insecure-one-account`: the agent's consent to a trial board
    /// (`insecure_one_account`), for this run. It never makes a crew board a trial.
    pub insecure_one_account: bool,
}

impl Global {
    pub fn dir(&self) -> CbResult<ConfigDir> {
        ConfigDir::resolve(self.config_dir.as_deref())
    }
}

/// A client, the board config and the board schema.
pub struct Ctx {
    /// The client and the order of its token. Private: the client of a context is the one that
    /// [`Ctx::load`] got; [`Ctx::client`] lends it out.
    backend: Backend,
    pub cfg: BoardConfig,
    pub board: Board,
    pub cd: ConfigDir,
    /// The heartbeat interval that judges every agent, in seconds (spec/board#fields):
    /// `heartbeat_interval` of the initiative file, else 10 minutes. Late, dead and the late scan
    /// use only this value, and so does the heartbeat that an agent writes.
    pub hb_interval: i64,
    /// The context of an agent command ([`AgentCtx::load`]): [`load_world`] refuses the token of
    /// any login of the maintainer group (`agent-uses-owner-token`).
    pub(crate) agent: bool,
    /// The state file of the agent of this context, for a refusal that names it
    /// (`registry-chain-cut`). `None` for a command without an agent.
    pub(crate) state_file: Option<PathBuf>,
    /// The text of AUTHORITY.md (default branch of the main repo) that the context read when it
    /// loaded: `None` outer = not read (read failed, or forgotten); `Some(None)` = no such file.
    /// [`authority_text`] hands it out, so a command reads the file once.
    authority: std::sync::Mutex<Option<Option<String>>>,
}

impl Ctx {
    /// The kept text of AUTHORITY.md, if the context has it.
    pub(crate) fn authority_text_cached(&self) -> Option<Option<String>> {
        self.authority.lock().ok().and_then(|g| g.clone())
    }

    /// Keep `text` as the current AUTHORITY.md.
    pub(crate) fn keep_authority_text(&self, text: Option<String>) {
        if let Ok(mut g) = self.authority.lock() {
            *g = Some(text);
        }
    }

    /// Drop the kept text: the next read goes to GitHub. A loop (`watch`) calls it between
    /// cycles, so an edit of the owner reaches a running loop.
    pub fn forget_authority(&self) {
        if let Ok(mut g) = self.authority.lock() {
            *g = None;
        }
    }
}

/// The hidden test variable (for example `20s`): it sets the heartbeat interval of the board.
/// Not documented for users; the sandbox and component tests use it. Only a build with debug
/// assertions (the builds of `cargo test`) reads it; a release build ignores it.
pub const TEST_HEARTBEAT_ENV: &str = "CREWBOARD_TEST_HEARTBEAT_INTERVAL";

/// The value of [`TEST_HEARTBEAT_ENV`]; always `None` in a release build.
fn test_heartbeat_interval() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    crate::agent_env::var(TEST_HEARTBEAT_ENV)
}

/// The client of an agent command without a context ([`Backend::agent`]).
pub fn new_client() -> CbResult<Client> {
    Backend::agent().map(Backend::into_client)
}

/// The client of an owner command without a context ([`Backend::owner`]). The caller checks the
/// login against the maintainer group ([`require_maintainer`]).
pub fn new_owner_client() -> CbResult<Client> {
    Backend::owner().map(Backend::into_client)
}

impl Ctx {
    /// The context of a command over `backend`: only [`Backend::agent`] and [`Backend::owner`]
    /// make one, so the client of every context comes from one of the two orders of a token.
    pub fn load(backend: Backend, cfg: BoardConfig, cd: ConfigDir) -> CbResult<Ctx> {
        let hb_interval = crate::late::liveness::resolve_interval(
            cfg.heartbeat_interval.as_deref(),
            test_heartbeat_interval().as_deref(),
        )?;
        let board = Board::load(backend.client(), &cfg.project_owner, cfg.project_number)?;
        let mut cfg = cfg;
        let (former, kept) = read_authority(backend.client(), &cfg);
        cfg.former_repos = former;
        Ok(Ctx {
            authority: std::sync::Mutex::new(kept),
            agent: false,
            state_file: None,
            backend,
            cfg,
            board,
            cd,
            hb_interval,
        })
    }

    /// The client of this context.
    pub fn client(&self) -> &Client {
        self.backend.client()
    }

    /// The board schema to change and the client that writes the change, borrowed at once (a
    /// write of the options or of a field of the board).
    pub fn board_and_client(&mut self) -> (&mut Board, &Client) {
        (&mut self.board, self.backend.client())
    }

    /// The order that gave the token of this context (`TokenRole`).
    pub fn token_role(&self) -> TokenRole {
        self.backend.role()
    }

    pub fn main_repo(&self) -> &str {
        self.cfg.main_repo()
    }

    /// The parts of this context that the ticket services read with.
    pub(crate) fn reader(&self) -> Reader<'_> {
        Reader {
            client: self.client(),
            cfg: &self.cfg,
            board: &self.board,
        }
    }
}

/// What the unattended coordinator may still post in this command
/// (spec/agents#unattended-coordinator): the counts of the UTC day when the command was let in.
/// `say::send_signed` writes the line `unattended: <n>/<budget>` from it and counts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    /// The UTC day (`YYYY-MM-DD`) of the counts.
    pub day: String,
    /// The verdicts of the day so far.
    pub used: u32,
    /// `unattended_budget` of AUTHORITY.md.
    pub budget: u32,
    /// The stamped messages of the day so far.
    pub messages: u32,
    /// The stamped questions to the owner of the day so far.
    pub asks: u32,
    /// The reservations that no message used yet: a command reserves its messages before its
    /// first write (`ops::unattended::reserve_message`, `reserve_verdict`), and each message
    /// then takes the reservation of its class and reserves nothing.
    pub pending: Vec<StampClass>,
    /// For a verdict: what the command read about the unattended verdicts of its ticket. The
    /// floor of the ticket is noted from it before the post.
    pub ticket: Option<StampTicket>,
}

/// What a message of the unattended coordinator counts as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StampClass {
    /// A verify result.
    Verdict,
    /// A question to the owner.
    Ask,
    /// Any other message.
    Other,
}

/// The unattended verdicts of one ticket as a command read them ([`Stamp::ticket`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StampTicket {
    /// The key of the ticket in the state (`ops::unattended::floor_key`).
    pub key: String,
    /// The unattended verdicts that the signed log of the ticket has.
    pub count: u32,
    /// The highest comment id that the command read on the ticket.
    pub after: u64,
    /// The highest comment id of a message that starts the count again (an owner comment, an
    /// assignment without the `unattended:` line); 0 without one. A floor of the state that was
    /// noted at a lower id ended with that message.
    pub release: u64,
}

/// The place of the [`Stamp`] in an [`AgentCtx`]. Empty for every command but a judgment of the
/// unattended coordinator: only `ops::unattended::admit` fills it, and only in a headless
/// config dir. No flag and no environment variable does.
#[derive(Debug, Default)]
pub struct StampCell(std::sync::Mutex<Option<Stamp>>);

impl StampCell {
    /// The stamp, when this command is a judgment of the unattended coordinator.
    pub(crate) fn get(&self) -> Option<Stamp> {
        self.0.lock().ok().and_then(|g| g.clone())
    }

    pub(crate) fn set(&self, s: Stamp) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some(s);
        }
    }
}

/// The `min_version` that binds an agent command of this binary, or the refusal
/// `version-too-old` (spec/board#minimum-version). The copy of the agent decides while this
/// binary meets it: no read. When it does not, the file of the default branch decides (one
/// read): the owner can lower a minimum, and an agent whose every command is refused never runs
/// the `start` that reads the change. A failed read keeps the copy.
fn agent_min_version(client: &Client, board: &BoardConfig) -> CbResult<Option<String>> {
    if board.too_old().is_none() {
        return Ok(board.min_version.clone());
    }
    let repo = board.main_repo();
    let fresh = client
        .default_branch_file(repo, crate::config::INITIATIVE_FILE)
        .map_err(CbError::from)
        .and_then(|f| trust_text(repo, crate::config::INITIATIVE_FILE, f.text))
        .and_then(|t| BoardConfig::parse(&t));
    let now = fresh.as_ref().unwrap_or(board);
    now.require_version()?;
    Ok(now.min_version.clone())
}

/// An agent's own context: config, key, and the board.
pub struct AgentCtx {
    pub ctx: Ctx,
    pub agent: AgentConfig,
    pub name: AgentName,
    pub key: PrivateKey,
    /// `--insecure-one-account` of this run (`Global.insecure_one_account`).
    pub consent_flag: bool,
    /// The stamp of the unattended coordinator; empty for every other command.
    pub stamp: StampCell,
}

impl AgentCtx {
    pub fn load(g: &Global) -> CbResult<AgentCtx> {
        let cd = g.dir()?;
        let agent = cd.load_agent_auto(g.initiative.as_deref())?;
        let name = agent.agent_name()?;
        let key = load_key(&cd.key_path(&name))?;
        let backend = Backend::agent()?;
        // the copy on disk keeps its own value: `start` writes the change of the file
        let mut board = agent.board.clone();
        board.min_version = agent_min_version(backend.client(), &board)?;
        require_agent(backend.client(), &board)?;
        let mut ctx = Ctx::load(backend, board, cd)?;
        // the check above knows the root owner only; the registry read of `load_world` knows the
        // whole group and checks the token again
        ctx.agent = true;
        ctx.state_file = Some(ctx.cd.state_path(&ctx.cfg.initiative, &name));
        install_write_cap(&ctx, &agent.item_id);
        Ok(AgentCtx {
            ctx,
            agent,
            name,
            key,
            consent_flag: g.insecure_one_account,
            stamp: StampCell::default(),
        })
    }

    /// The context of the agent of this config dir over a context that is loaded already, for a
    /// command that read the registry before it knew whether the token is an agent's
    /// (`stop --force`). The token is judged again against the group of that read.
    pub fn from_ctx(g: &Global, mut ctx: Ctx) -> CbResult<AgentCtx> {
        let agent = ctx.cd.load_agent_auto(g.initiative.as_deref())?;
        let name = agent.agent_name()?;
        let key = load_key(&ctx.cd.key_path(&name))?;
        ctx.cfg.min_version = agent_min_version(ctx.client(), &ctx.cfg)?;
        require_agent(ctx.client(), &ctx.cfg)?;
        ctx.agent = true;
        ctx.state_file = Some(ctx.cd.state_path(&ctx.cfg.initiative, &name));
        install_write_cap(&ctx, &agent.item_id);
        Ok(AgentCtx {
            ctx,
            agent,
            name,
            key,
            consent_flag: g.insecure_one_account,
            stamp: StampCell::default(),
        })
    }

    pub fn state_path(&self) -> PathBuf {
        self.ctx.cd.state_path(&self.ctx.cfg.initiative, &self.name)
    }

    /// A model run of the unattended coordinator starts at `now`: the unread check of this
    /// config dir starts a new run (`PollState::start_unread_run`), under the lock of the state
    /// file. An error means that the run is not stored.
    pub fn start_unread_run(&self, now: i64) -> crate::error::CbResult<()> {
        StateCache::update_locked(&self.state_path(), |cache| {
            cache.poll.start_unread_run(now);
            Ok(())
        })
    }

    pub fn load_cache(&self) -> StateCache {
        StateCache::load(&self.state_path())
    }

    /// Save the cache; a failure is a warning. For caches that only hold what a run read
    /// (indexes, etags): a lost save repeats work at the next run.
    pub fn save_cache(&self, c: &mut StateCache) {
        // A lost save repeats work at the next run: say so, never stay silent.
        if let Err(e) = c.save(&self.state_path()) {
            eprintln!("warning: {e}");
        }
    }

    /// Write a field of this agent's own item: the agent itself is the writer
    /// (spec/board#fields). The field-writer table checks the write ([`Board::write`]). The
    /// write cap of a wake does not count it: the own item is bookkeeping, not work.
    pub fn write_own(&self, field: Field, value: FieldValue<'_>) -> CbResult<()> {
        crate::github::write_cap::uncounted(|| {
            self.ctx.board.write(
                self.ctx.client(),
                ItemRef::agent(&self.agent.item_id),
                field,
                value,
                &WriteCtx::own_item(),
            )
        })
    }

    /// Write the `State` of this agent's own item. The lifecycle check is the caller's. The
    /// write cap of a wake does not count it, but checks the command first: `stop`, `pause`,
    /// `resume` and `start` write the State before their signed notice, and a command that the
    /// cap refuses must leave no write at all.
    pub fn write_own_state(&self, to: State) -> CbResult<()> {
        self.ctx.client().admit_writes()?;
        crate::github::write_cap::uncounted(|| {
            self.ctx
                .board
                .write_state(self.ctx.client(), &self.agent.item_id, to)
        })
    }

    /// Save the cache; a failure is an error (the message names the path). For `watch` (cursor,
    /// selftest nonces) and `tick` (throttle): a lost save would repeat events or work.
    pub fn save_cache_required(&self, c: &mut StateCache) -> crate::error::CbResult<()> {
        c.save(&self.state_path())
    }
}

/// The registry, the items it names, and who is trusted.
pub struct World {
    pub reg: Registry,
    pub trust: Trust,
    /// Items by id, for every id that the registry (and the caller) named.
    pub items: HashMap<crate::base::ItemId, ItemSnapshot>,
    /// Ids that were asked for but that GitHub did not return.
    pub unreadable: Vec<crate::base::ItemId>,
    pub registry_comments: Vec<Comment>,
}

impl World {
    /// The agents that left as the log says: a signed left marker, and the State `left` or no
    /// readable item any more. Such an agent is not trusted for ever (`registry::build_trust`
    /// refuses its commands), and that is no problem of the crew: the judgement of `audit`,
    /// which has no finding for it. A left agent whose State was set back is not in this set.
    /// The text of `status` and of `watch` uses it; no JSON output and no check does.
    pub fn left_as_logged(&self) -> std::collections::BTreeSet<&str> {
        self.reg
            .agents
            .values()
            .filter(|e| matches!(e.departure, Some(crate::registry::Departure::Left(_))))
            .filter(|e| {
                let state = e
                    .join
                    .as_ref()
                    .and_then(|j| self.items.get(&j.item_id))
                    .and_then(|i| i.get(Field::State));
                matches!(state, Some("left") | None)
            })
            .map(|e| e.name.as_str())
            .collect()
    }
}

/// True for the trust problem of an agent of `left` ([`World::left_as_logged`]). A trust
/// problem starts with the name of its agent (`registry::build_trust`).
pub fn of_left_agent<S: AsRef<str>>(left: impl IntoIterator<Item = S>, problem: &str) -> bool {
    left.into_iter().any(|n| {
        problem
            .strip_prefix(n.as_ref())
            .is_some_and(|r| r.starts_with(": "))
    })
}

/// The hidden test variable `warn,reserve,full` (for example `3,5,6`): the comment counts of a
/// registry issue from which crewboard warns, refuses a post, and takes the issue as full. Not
/// documented for users; the component tests use it. Only a build with debug assertions (the
/// builds of `cargo test`) reads it; a release build ignores it.
const TEST_REGISTRY_LIMITS_ENV: &str = "CREWBOARD_TEST_REGISTRY_LIMITS";

/// The limits of a registry issue: the ones of GitHub, or in a test build the ones of
/// [`TEST_REGISTRY_LIMITS_ENV`].
fn registry_limits() -> crate::config::RegistryLimits {
    if !cfg!(debug_assertions) {
        return crate::config::RegistryLimits::GITHUB;
    }
    crate::agent_env::var(TEST_REGISTRY_LIMITS_ENV)
        .and_then(|v| crate::config::RegistryLimits::parse(&v))
        .unwrap_or(crate::config::RegistryLimits::GITHUB)
}

/// The registry log of one read.
pub struct RegistryRead {
    /// The comments that count, of every issue of the chain, issue by issue (the readers sort
    /// them by id).
    pub comments: Vec<Comment>,
    /// What the chain ignored (`registry::chain::ChainRead::notes`).
    pub notes: Vec<String>,
}

/// Read every registry issue of the chain, the first one first, and keep the chain in `cfg`.
/// Each issue is read with its own cache entry and ETag (`poll.registry` for the first issue,
/// `poll.registry_more` for the later ones), and with the editors of the edited comments of
/// every person that the log so far names as a maintainer. An issue that a next-command names
/// and that is not there (HTTP 404) makes that command not count. Any other failed read is the
/// error of this read. A list that holds a comment of another issue is an error too.
///
/// `poll.registry_chain_seen` is the memory of the chain: each issue with its lower bound and
/// its freeze. A chain that differs from the memory in more than a move is refused with
/// `registry-chain-cut` (fail closed: the part that is not seen any more may hold a reject).
/// A move updates the memory, and a read without a memory stores it. A command of the owner
/// reads with an empty state, so it has no memory and can repair the chain.
pub fn read_registry(
    client: &Client,
    cfg: &BoardConfig,
    poll: &mut crate::state::PollState,
    state_file: Option<&std::path::Path>,
) -> CbResult<RegistryRead> {
    let mut root = crate::base::Named::logins_only(vec![cfg.owner_login.clone()]);
    root.ids.extend(cfg.owner_id);
    let (main, first) = (cfg.main_repo(), cfg.registry_issue);
    let read = crate::registry::chain::read_chain(
        cfg,
        registry_limits(),
        |issue, log| -> CbResult<Option<Vec<Comment>>> {
            let cached = if issue == first {
                poll.registry.as_ref()
            } else {
                poll.registry_more.get(&issue)
            };
            let (mut comments, etag) =
                match feed::issue_comments(client, main, issue, cached, &root) {
                    // an issue that a next-command names and that is not there: that command
                    // does not count. Every other error (network, a 5xx) is the error of the
                    // read
                    Err(CbError::Network(e)) if issue != first && e.is_not_found() => {
                        return Ok(None);
                    }
                    other => other?,
                };
            if let Some(why) = crate::registry::chain::foreign_comment(cfg, issue, &comments) {
                return Err(BackendError::Shape(why).into());
            }
            // the editors of an edited comment of a person that the root owner ever added
            // (spec/security-details#maintainers): one more read only when such a comment exists
            let mut named = crate::registry::maintainer_logins(cfg, log);
            let here = crate::registry::maintainer_logins(cfg, &comments);
            for l in here.logins {
                if !crate::base::Login::of(&l).is_one_of(&named.logins) {
                    named.logins.push(l);
                }
            }
            for id in here.ids {
                if !named.ids.contains(&id) {
                    named.ids.push(id);
                }
            }
            if named.logins.len() > 1 {
                feed::resolve_owner_edits(client, &mut comments, &named)?;
            }
            if let Some(e) = etag {
                let entry = crate::state::CachedComments {
                    etag: e,
                    comments: comments.clone(),
                    with_ids: true,
                };
                if issue == first {
                    poll.registry = Some(entry);
                } else {
                    poll.registry_more.insert(issue, entry);
                }
            }
            Ok(Some(comments))
        },
    )?;
    // the memory of the chain (state, not cache): a read that does not reach an issue that
    // this host read before is refused, and the memory and the chain of the config stay
    use crate::registry::chain::{chain_cut, cut_text, memory_of};
    if let Some(cut) = chain_cut(&poll.registry_chain_seen, &read.chain) {
        return Err(CbError::refused(
            crate::base::ids::REGISTRY_CHAIN_CUT,
            cut_text(main, cut, state_file),
        ));
    }
    poll.registry_chain_seen = memory_of(&read.chain, &read.comments);
    poll.registry_more
        .retain(|issue, _| read.chain.link(*issue).is_some());
    cfg.registry_chain.set(read.chain);
    Ok(RegistryRead {
        comments: read.comments,
        notes: read.notes,
    })
}

/// Read the registry (every issue of the chain, spec/board#registry-chain) and every agent item
/// by id (spec/board#item-ids-are-the-source-of-truth), and build the trust table. `extra_ids` are
/// read as well (for example the agent's own item). After it the board config knows the chain:
/// [`BoardConfig::registry_post`] gives the current registry issue.
pub fn load_world(
    ctx: &Ctx,
    extra_ids: &[crate::base::ItemId],
    cache: &mut StateCache,
) -> CbResult<World> {
    let RegistryRead { comments, notes } = read_registry(
        ctx.client(),
        &ctx.cfg,
        &mut cache.poll,
        ctx.state_file.as_deref(),
    )?;
    let mut reg = resolve(&ctx.cfg, &comments);
    reg.notes.extend(notes);
    // every reader of the registry gets the group of its own read, also a long-lived loop
    ctx.cfg.maintainer_list.set(reg.maintainers.clone());
    if ctx.agent {
        // agents may not act as any login that the root owner ever added
        require_agent(ctx.client(), &ctx.cfg)?;
    }
    let mut ids: Vec<crate::base::ItemId> = reg
        .agents
        .values()
        .filter_map(|a| a.join.as_ref().map(|j| j.item_id.clone()))
        .chain(extra_ids.iter().cloned())
        .collect();
    ids.sort();
    ids.dedup();
    let read = ctx.board.read_items_tolerant(ctx.client(), &ids)?;
    let mut items = HashMap::new();
    let mut unreadable = Vec::new();
    for (id, it) in ids.iter().zip(read) {
        match it {
            Some(i) => {
                items.insert(id.clone(), i);
            }
            None => unreadable.push(id.clone()),
        }
    }
    for e in reg.agents.values() {
        let Some(join) = &e.join else { continue };
        if !unreadable.contains(&join.item_id) {
            continue;
        }
        if e.approved() && !e.departure.is_some_and(|d| d.ended()) {
            return Err(CbError::refused(
                crate::base::ids::AGENT_ITEM_MISSING,
                format!(
                    "{}: agent item {} is missing or inaccessible. Check Project access. If the item was deleted, the owner must post `/crew reject {}` in the registry issue {}#{} to retire this identity, then join and approve a new agent name. Retrying cannot restore a deleted item",
                    e.name,
                    join.item_id,
                    e.name,
                    ctx.main_repo(),
                    ctx.cfg.registry_shown()
                ),
            ));
        }
        reg.notes.push(format!(
            "{}: agent item {} is missing or inaccessible; {}",
            e.name,
            join.item_id,
            e.departure.map_or("not approved", |d| d.reason())
        ));
    }
    let trust = build_trust(&reg, &items, ctx.cfg.project_number);
    Ok(World {
        reg,
        trust,
        items,
        unreadable,
        registry_comments: comments,
    })
}

#[cfg(test)]
mod trust_text_tests {
    use super::*;

    #[test]
    fn a_trust_file_without_text_is_an_error_that_names_it() {
        assert_eq!(
            trust_text("o/r", "AUTHORITY.md", Ok("x".into())).unwrap(),
            "x"
        );
        assert_eq!(
            trust_text("o/r", "AUTHORITY.md", Ok(String::new())).unwrap(),
            ""
        );
        for why in ["has no content", "is not base64: x", "is not UTF-8: x"] {
            let e = trust_text("o/r", "AUTHORITY.md", Err(why.into())).unwrap_err();
            assert!(
                matches!(&e, CbError::Config(m) if *m == format!("o/r/AUTHORITY.md {why}")),
                "{e:?}"
            );
        }
    }
}
