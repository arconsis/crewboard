//! The clap types of the command tree: `Cli`, `Command` and the argument structs and enums of the
//! commands. They hold the `--help` texts and no logic beyond `Command::name` and
//! `family`.

// The doc comments of the args below are the `--help` texts that clap prints as they are, so
// placeholders like `<runtime>` and plain URLs stay plain. Rustdoc would read them as HTML.
#![allow(rustdoc::invalid_html_tags, rustdoc::bare_urls)]

use crate::exit::Family;
use crate::ops;
use crate::protocol::names::{Kind, To};
use crate::rules::Role;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

fn parse_to(s: &str) -> Result<To, String> {
    To::parse(s).map_err(|e| e.to_string())
}

/// The kinds that `say` writes. The other kinds of the wire belong to a command that also
/// moves the board (`done`, `block`, `take`) or are retired (`ping`, `pong`).
pub(crate) const SAY_KINDS: [Kind; 5] = [
    Kind::Request,
    Kind::Report,
    Kind::Question,
    Kind::Answer,
    Kind::Info,
];

fn say_kind_list() -> String {
    SAY_KINDS.map(Kind::as_str).join(", ")
}

fn parse_kind(s: &str) -> Result<Kind, String> {
    let Ok(kind) = Kind::parse(s) else {
        return Err(format!(
            "unknown kind '{s}'; valid kinds: {}",
            say_kind_list()
        ));
    };
    if SAY_KINDS.contains(&kind) {
        return Ok(kind);
    }
    Err(format!(
        "`say` writes {}; `{kind}` is the message of another command (`done`, `block`, `take`) or a retired kind",
        say_kind_list()
    ))
}

/// Help text of `say --kind`.
fn kind_help() -> &'static str {
    static HELP: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| format!("Kind of the message: one of {}.", say_kind_list()));
    HELP.as_str()
}

#[derive(Debug, Parser)]
#[command(
    name = "crewboard",
    version,
    about = "AI agents work as a crew through a GitHub Project board"
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        help = "Directory for the local config, keys and cache",
        long_help = "Directory for the local config, keys and cache (default ~/.config/crewboard, or \
                     $CREWBOARD_CONFIG_DIR)."
    )]
    pub config_dir: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Env file with the agent token (mode 600)",
        long_help = "Load this env file (`KEY=VALUE` lines; it must define GH_TOKEN or GITHUB_TOKEN and \
                     have mode 600). Its token wins over the token variables of the caller. Without \
                     it, the `agent.env` of the config dir is loaded when there is one. For `agent \
                     token` and `agent add --token-stdin` it is the file that the command writes. An owner \
                     command (init, approve, audit, move, and pause, resume, stop or agent profile \
                     set with --agent) outside an agent dir reads only this file: without it, it runs \
                     with your own gh login and ignores GH_TOKEN and GITHUB_TOKEN."
    )]
    pub env_file: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

/// Which initiative a command works on.
#[derive(Debug, Args, Clone, Default)]
pub struct Sel {
    /// Initiative name (default: the only one in the config dir).
    #[arg(long)]
    pub initiative: Option<String>,
    /// Read the board config (.crewboard.toml shape) from this file.
    #[arg(long, hide = true)]
    pub initiative_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    // Setting up a crew and its agents: init, join, approve, start, lifecycle, profiles, audit.
    #[command(flatten)]
    Crew(CrewCmd),
    // A dev agent working on its tickets.
    #[command(flatten)]
    Dev(DevCmd),
    // Planning the queue.
    #[command(flatten)]
    Plan(PlanCmd),
    // Verifying and ending tickets, and reporting.
    #[command(flatten)]
    Review(ReviewCmd),
    // Reading events and the board.
    #[command(flatten)]
    Watch(WatchCmd),
    // The host: doctor, lock, gate, skill, update, wake, hook and agent setup.
    #[command(flatten)]
    Host(HostCmd),
}

/// The commands of the group `crew`: setting up a crew and its agents: init, join, approve, start, lifecycle, profiles, audit.
#[derive(Debug, Subcommand)]
pub enum CrewCmd {
    /// Create the board, labels and authority file.
    ///
    /// Root owner: create the board, fields, labels, registry issue, AUTHORITY.md and .crewboard.toml.
    /// It also deletes the four built-in project workflows that write Status (one way). A rerun
    /// keeps every key and comment of an existing board config that init does not set (for
    /// example heartbeat_interval and required_tools), and its identity mode when no identity
    /// flag is given; a flag of another mode is refused.
    #[command(display_order = 0)]
    Init {
        /// Name of the initiative, for example `my-crew`. It names the config file and the env file.
        #[arg(long)]
        initiative: String,
        /// Repository `owner/repo`. The first one is the main repo. Repeatable.
        #[arg(long = "repo", required = true)]
        repos: Vec<String>,
        /// Adopt this existing project number (create what is missing) instead of creating one.
        #[arg(long)]
        project: Option<u64>,
        /// Project title when creating one (default: the initiative name).
        #[arg(long)]
        title: Option<String>,
        /// GitHub login of the owner (default: the login of your own gh, or of --env-file; it
        /// must match).
        #[arg(long)]
        owner_login: Option<String>,
        /// GitHub login of the shared agent account that your agents act as (for example
        /// `crew-bot`). Written to .crewboard.toml as `crew_login`; added to the board
        /// with the Write role. Agent commands then refuse the owner's token. A contributor's
        /// agent may act as its own account instead; `approve` binds each agent to the account
        /// that wrote its join.
        #[arg(long)]
        crew_login: Option<String>,
        /// A one-person trial without an agent account: the agents use the owner's token and
        /// nothing separates owner from agent. Written to .crewboard.toml as
        /// `insecure_one_account`. Without `--crew-login` and without this flag, each agent acts
        /// as its own GitHub account.
        #[arg(long, conflicts_with = "crew_login")]
        insecure_one_account: bool,
        /// Do not open the pull request with AUTHORITY.md and .crewboard.toml.
        #[arg(long)]
        no_pr: bool,
        /// Do not create the branch rule. By default init adds a ruleset to the default branch of
        /// the main repo: a pull request is required, no force push, no deletion, 0 approvals,
        /// and repo admins can bypass it through a pull request. An existing rule is left alone.
        /// A repo where the token is not admin gets one line with the reason; init does not fail.
        #[arg(long)]
        no_branch_rule: bool,
        /// When the main repo has no workflow, add a minimal CI workflow
        /// (`.github/workflows/ci.yml`) to the same pull request, so that one merge brings CI. The
        /// test command comes from the root files (package.json, go.mod, pyproject.toml,
        /// requirements.txt, pom.xml, gradlew, Cargo.toml); a repo that none fits gets a step that fails until you edit it. Needs the
        /// `workflow` scope on the owner token (`gh auth refresh -h github.com -s workflow`).
        #[arg(long, conflicts_with = "no_pr")]
        with_ci: bool,
    },
    /// Ask to join the crew.
    ///
    /// Agent: create a key if none exists, the agent item and the join request.
    #[command(display_order = 1)]
    Join {
        /// The agent name, <runtime>@<host>, for example claude@host-a.
        #[arg(long)]
        agent: String,
        /// claude, codex, copilot or hermes, as `agent add --runtime` takes it. With `--model`, join writes
        /// the runtime label `claude-code/<model>` for claude, else `codex/<model>`,
        /// `copilot/<model>` or `hermes/<model>`; without it, the label is the first word alone (`claude-code`). The
        /// old form `<runtime>/<model>` is refused.
        #[arg(long, value_parser = ops::agent::parse_runtime)]
        runtime: crate::base::runtime::Runtime,
        /// The model, for example sonnet: the second part of the runtime label.
        #[arg(long, value_parser = ops::agent::parse_model)]
        model: Option<String>,
        /// Host name for the agent item (default: the host part of the agent name).
        #[arg(long)]
        host: Option<String>,
        /// Read .crewboard.toml from the default branch of this repo (`owner/repo`).
        #[arg(long)]
        repo: Option<String>,
        /// A tool whose version is detected (repeatable). Replaces the list of the agent
        /// config; without it the config's list, or the default list, is used.
        #[arg(long = "tool")]
        tools: Vec<String>,
        /// The agent's consent to a one-person trial board (`insecure_one_account` in
        /// .crewboard.toml). It is kept in the new agent config. It never makes a crew board a
        /// trial.
        #[arg(long)]
        insecure_one_account: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Approve an agent that joined.
    ///
    /// Owner or a maintainer: approve a joined agent (posts `/crew approve`, sets State and Role, adds
    /// the Agent option). Only the root owner (`owner_login`) approves the role coordinator.
    #[command(display_order = 2)]
    Approve {
        /// Names of joined agents, for example hermes@host-b codex@host-c. Each one is judged
        /// on its own; a refusal of one does not stop the others. The exit code is that of the
        /// first failure, or 0 when all passed.
        #[arg(required = true, num_args = 1..)]
        names: Vec<String>,
        /// Role of every named agent: dev (default) or coordinator.
        #[arg(long, default_value = "dev", value_parser = Role::parse_named)]
        role: Role,
        #[command(flatten)]
        sel: Sel,
    },
    /// Check approval and setup, set the agent active.
    ///
    /// Agent: check approval and AUTHORITY.md, run selftest, set active, print the role brief.
    #[command(display_order = 3)]
    Start {
        /// The agent's consent to a one-person trial board (`insecure_one_account` in
        /// .crewboard.toml). It is kept in the agent config. It never makes a crew board a
        /// trial.
        #[arg(long)]
        insecure_one_account: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Remove Agent options of agents that left.
    ///
    /// Coordinator: remove Agent options of agents in state `left` that no ticket uses.
    #[command(display_order = 22)]
    Prune {
        #[command(flatten)]
        sel: Sel,
    },
    /// Finish the current step and take nothing new.
    ///
    /// Agent: finish the current step, take nothing new. Owner or a maintainer: `--agent
    /// <name>` posts `/crew pause <name>`.
    #[command(display_order = 23)]
    Pause {
        /// Owner or a maintainer only: the agent to pause (posts the owner command in the registry
        /// issue).
        #[arg(long)]
        agent: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Continue after a restart or a pause.
    ///
    /// Agent: after any restart. Lifts a pause (not an owner pause), runs the checks of `start`,
    /// then prints the to-do block of the role and the command that re-arms the watch loop.
    /// Owner or a maintainer: `--agent <name>` posts `/crew resume <name>`.
    #[command(display_order = 24)]
    Resume {
        /// Owner or a maintainer only: the agent to resume (posts the owner command in the
        /// registry issue).
        #[arg(long)]
        agent: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Drain open tickets, then leave the crew.
    ///
    /// Agent: drain (open tickets go back to Backlog through the coordinator), then leave.
    /// Owner or a maintainer: `--agent <name>` posts `/crew stop <name>`. With `--force` the owner, a
    /// maintainer or the coordinator ends an agent that cannot drain: its open tickets go back to Backlog and its
    /// State becomes left. The owner's forced stop also posts `/crew stop <name>`, because the
    /// registry log, not the State, stops an agent (the key stays valid; `/crew reject` revokes
    /// it).
    #[command(display_order = 25)]
    Stop {
        /// Owner, a maintainer or the coordinator: the agent to stop (the owner or the maintainer
        /// posts the owner command in the registry issue).
        #[arg(long)]
        agent: Option<String>,
        /// With --agent: stop an agent that cannot drain, at once.
        #[arg(long, requires = "agent")]
        force: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Send one heartbeat.
    ///
    /// Agent: one heartbeat.
    #[command(hide = true, display_order = 30)]
    Heartbeat {
        #[command(flatten)]
        sel: Sel,
    },
    /// Find unsigned, forged or edited messages.
    ///
    /// Owner or a maintainer: list headerless owner comments, bad signatures, edited messages, wrong
    /// writers. It reads every comment of each repo from GitHub at each call, never the local
    /// copy of the feed that `status` keeps. With `--since <time> --recent-only` it reads only
    /// the newer part of the feed: a limited read that names what it did not judge.
    #[command(display_order = 34)]
    Audit {
        /// Print the findings as JSON.
        #[arg(long)]
        json: bool,
        /// Only findings of comments created since this time (`2026-10-16T08:00:00Z`) or
        /// this long ago (`90m`, `2h`, `7d`).
        #[arg(long)]
        since: Option<String>,
        /// With `--since`: read only the comments that changed since 20 minutes before that
        /// time, and the whole comment list of each issue with a crew message or a board ticket
        /// comment in that part. Not a full audit: a board ticket without a comment in that
        /// part is not compared with the log, and a headerless owner comment outside the
        /// sessions that this part shows is not judged. The output names and counts both.
        #[arg(long, requires = "since")]
        recent_only: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Move a ticket by hand, in the signed log.
    ///
    /// Owner or a maintainer: post `/crew move <status>` on the ticket, then write the board Status, so `status`
    /// and `audit` see the move as the owner's and not as a board edit. Backlog keeps the Agent.
    /// Ready, In Progress, Review and Blocked need a signed assignment; a board Agent that differs
    /// is set to that assignee. A closed issue is reopened. Done is refused
    /// (`move-done-needs-close`): merge the PR, and the coordinator closes the ticket. Dropped is
    /// refused (`move-dropped-needs-close`): the coordinator drops it with `close --why`. Runs
    /// with the token of the owner or of a maintainer (like approve and audit).
    #[command(display_order = 35)]
    Move {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// The new status: Backlog, Ready, "In Progress" (or in-progress), Review or Blocked.
        status: String,
        /// Why you move it. It goes on the lines after the command in the comment.
        #[arg(long)]
        why: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Add, remove or list the maintainers of the board.
    ///
    /// Root owner: share the owner powers with more people. `add` posts `/crew maintainer add
    /// <login> id=<user id>` in the registry issue and pins the GitHub user id; `remove` posts
    /// `/crew maintainer remove`: the comments of the person from then on do not count, the past
    /// acts stay. Only the token of the root owner (`owner_login`) runs `add` and `remove`
    /// (`maintainer-needs-root-owner`). A maintainer may do every owner act but `init`, this
    /// command, the coordinator role, `registry-move` and a merge of a trust-root path. `list`
    /// only reads.
    #[command(display_order = 36)]
    Maintainer {
        #[command(subcommand)]
        action: MaintainerAction,
    },
    /// Move the registry to a new issue before the old one is full.
    ///
    /// Root owner only: GitHub refuses a comment on an issue with 2500 comments. This
    /// command makes the next registry issue in the main repo (label, title and lock as `init`
    /// does), posts `/crew registry-from #<old>` as its first comment, and posts
    /// `/crew registry-next #<n>` in the current registry issue. That comment freezes the
    /// current issue: every crewboard reads the new issue from then on, and later comments of
    /// the old issue are not read. Then it notes the move in the body of the old issue and
    /// moves the pin. `registry_issue` in `.crewboard.toml` does
    /// not change. Update crewboard on every host first: an older version does not follow the
    /// move. Below 2000 comments the command does nothing. `doctor`, `status` and `start` warn
    /// from 2000 comments on; from 2480 on every other registry post is refused
    /// (`registry-full`). The command closes and deletes nothing, and it is safe to run again
    /// after a failure.
    #[command(name = "registry-move", display_order = 37)]
    RegistryMove {
        #[command(flatten)]
        sel: Sel,
    },
}

/// The actions of `crewboard maintainer`.
#[derive(Debug, Subcommand)]
pub enum MaintainerAction {
    /// Add a maintainer (root owner).
    ///
    /// Root owner: read the user id of the login and post `/crew maintainer add <login> id=<id>`
    /// in the registry issue. Refused for the root owner, the shared agent account, the account of
    /// an agent, a login that is no user and a maintainer that is listed already.
    Add {
        /// The GitHub login of the person.
        login: String,
        #[command(flatten)]
        sel: Sel,
    },
    /// Remove a maintainer (root owner).
    ///
    /// Root owner: post `/crew maintainer remove <login> id=<id>` with the pinned id, and write
    /// `until=<time of the remove>` into the add comment. The comments of the person that GitHub
    /// creates from then on do not count, also a reject or a stop; the past acts stay. Also
    /// remove the repo and board access of the person.
    Remove {
        /// The GitHub login of the maintainer.
        login: String,
        #[command(flatten)]
        sel: Sel,
    },
    /// List the root owner and the maintainers.
    ///
    /// Any reader: the root owner, the maintainers now (with the pinned user id and the start)
    /// and the removed ones, from the registry issue.
    List {
        #[command(flatten)]
        sel: Sel,
    },
}

impl CrewCmd {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            CrewCmd::Init { .. } => "init",
            CrewCmd::Join { .. } => "join",
            CrewCmd::Approve { .. } => "approve",
            CrewCmd::Start { .. } => "start",
            CrewCmd::Prune { .. } => "prune",
            CrewCmd::Pause { .. } => "pause",
            CrewCmd::Resume { .. } => "resume",
            CrewCmd::Stop { .. } => "stop",
            CrewCmd::Heartbeat { .. } => "heartbeat",
            CrewCmd::Audit { .. } => "audit",
            CrewCmd::Move { .. } => "move",
            CrewCmd::Maintainer { .. } => "maintainer",
            CrewCmd::RegistryMove { .. } => "registry-move",
        }
    }
}

/// The commands of the group `dev`: a dev agent working on its tickets.
#[derive(Debug, Subcommand)]
pub enum DevCmd {
    /// Post a signed message.
    ///
    /// Agent: post a signed message.
    #[command(display_order = 7)]
    Say {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Who should read it: an agent name, `coordinator`, `owner` or `all`.
        #[arg(long, value_parser = parse_to)]
        to: To,
        #[arg(long, value_parser = parse_kind, help = kind_help())]
        kind: Kind,
        /// The message that this one answers: `#<issue>/c-<comment id>` or `none`.
        #[arg(long)]
        re: Option<String>,
        /// File with the body (`-` reads standard input).
        #[arg(long)]
        body_file: Option<String>,
        /// The body as text.
        #[arg(long)]
        body: Option<String>,
        /// Post although a message for you is unread on this ticket
        /// (spec/events#unread-messages-on-a-ticket). Use it only after you have read and
        /// handled the message; never to skip it.
        #[arg(long = "override-unread")]
        override_unread: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Take a Ready ticket and start work.
    ///
    /// Dev: ack and move Ready -> In Progress (also resumes a Blocked ticket after an answer).
    #[command(display_order = 8)]
    Take {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Park your In Progress ticket (it becomes Blocked: "parked for #N") and take this
        /// one, which must be strictly ahead of it in your queue (a lower `Order`). The ticket is Ready, or
        /// your own Blocked ticket with its answer. Needs `--why`.
        #[arg(long, requires = "why")]
        interrupt: bool,
        /// Why the current ticket is parked (with `--interrupt`).
        #[arg(long, requires = "interrupt")]
        why: Option<String>,
        /// Which In Progress ticket to park, when you have more than one (`<n>` or
        /// `<owner>/<repo>#<n>`). Needed only then.
        #[arg(long, requires = "interrupt")]
        park: Option<String>,
        /// Continue on the open PR that an earlier agent of this ticket left (the URL that the
        /// reassign notice and `assign` name). It must be open, in the repo of the ticket, on a
        /// crew branch of this ticket, and name the ticket. See
        /// spec/tickets#work-that-an-earlier-agent-left.
        #[arg(
            long = "continue-pr",
            conflicts_with = "interrupt",
            value_name = "PR_URL"
        )]
        continue_pr: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Report a finished ticket and move it to Review.
    ///
    /// Dev: collect SHA and CI run, check them, post done, move to Review. Merge the base
    /// branch into yours before `done`. When the PR head is behind its base, `done` prints one
    /// warning line and goes on.
    #[command(display_order = 9)]
    Done {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// URL of the pull request, for example https://github.com/<owner>/<repo>/pull/<n>.
        #[arg(long)]
        pr: String,
        /// The commit you worked on; refused if the PR head is another commit now.
        #[arg(long)]
        sha: Option<String>,
        /// Deliver although events or messages for you are unread (messages, owner comments,
        /// and messages on this ticket). Without it, `done` refuses with `unread-events` or
        /// `unread-message-on-ticket`: run `watch --timeout 1m` first. Use it only after you
        /// have read and handled them; never to skip them.
        #[arg(long = "override-unread")]
        override_unread: bool,
        /// A CI run that is part of the evidence (spec/ci#which-ci-runs-count), for a Gate that
        /// needs a by-hand run: a run id, or a run URL. Repeat for more runs. It must be a run of
        /// the head SHA. It never hides a red push or pull_request run.
        #[arg(long = "run")]
        runs: Vec<String>,
        /// Only while AUTHORITY.md has `ci_mode: local` (the owner switched CI off): what the
        /// local run did, as one line of at most 400 bytes: "<host>: <command> rc=0, log <path>". Required then; the
        /// CI of the head is not judged. Refused with `local-gate-not-enabled` in `ci_mode: ci`.
        #[arg(long = "local-run")]
        local_run: Option<String>,
        /// Only with `ci_mode: local`, in place of --local-run: run this check of AUTHORITY.md
        /// (`checks`) on a clean checkout of the head of the PR, and write the local-run line
        /// from the result. Repeat for more checks. A check that does not exit 0 is refused
        /// with `check-failed`, and nothing is written.
        #[arg(long = "run-check", value_name = "NAME", conflicts_with = "local_run")]
        run_check: Vec<String>,
        /// With --run-check, for a fix: each check runs on this commit first (a rev of the
        /// checkout, an ancestor of the head of the PR) and must fail there, then on the head.
        /// A check that exits 0 on this commit is refused with `check-not-red`. The line of
        /// the tool then says `red at <sha>`.
        #[arg(long = "must-fail-at", value_name = "REV", requires = "run_check")]
        must_fail_at: Option<String>,
        /// A git checkout of the repo of the PR, for --run-check (default: this directory).
        #[arg(long = "work-dir", requires = "run_check")]
        work_dir: Option<PathBuf>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Move your ticket to Blocked.
    ///
    /// Dev: move to Blocked.
    #[command(display_order = 10)]
    Block {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Why the ticket is blocked.
        #[arg(long)]
        why: String,
        /// Post although a message for you is unread on this ticket
        /// (spec/events#unread-messages-on-a-ticket). Use it only after you have read and
        /// handled the message; never to skip it.
        #[arg(long = "override-unread")]
        override_unread: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Ask the owner a question.
    ///
    /// Any: post a question to the owner and set the label needs-owner (an In Progress ticket of the assignee becomes Blocked).
    #[command(display_order = 12)]
    Ask {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// File with the question (`-` reads standard input).
        #[arg(long)]
        body_file: Option<String>,
        /// The question as text.
        #[arg(long)]
        body: Option<String>,
        /// Post although a message for you is unread on this ticket
        /// (spec/events#unread-messages-on-a-ticket). Use it only after you have read and
        /// handled the message; never to skip it.
        #[arg(long = "override-unread")]
        override_unread: bool,
        #[command(flatten)]
        sel: Sel,
    },
}

impl DevCmd {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            DevCmd::Say { .. } => "say",
            DevCmd::Take { .. } => "take",
            DevCmd::Done { .. } => "done",
            DevCmd::Block { .. } => "block",
            DevCmd::Ask { .. } => "ask",
        }
    }
}

/// The commands of the group `plan`: planning the queue.
#[derive(Debug, Subcommand)]
pub enum PlanCmd {
    /// Answer a block so the agent can resume.
    ///
    /// Coordinator: post the answer that lets the assignee resume a Blocked ticket with `take`. A ticket that waits for a question to the owner gets an answer that withdraws the question.
    #[command(display_order = 11)]
    Unblock {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// File with the answer (`-` reads standard input). Default: "resume allowed: run take <n>".
        #[arg(long)]
        body_file: Option<String>,
        /// The answer as text.
        #[arg(long)]
        body: Option<String>,
        /// Post although a message for you is unread on this ticket
        /// (spec/events#unread-messages-on-a-ticket). Use it only after you have read and
        /// handled the message; never to skip it.
        #[arg(long = "override-unread")]
        override_unread: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Give a ticket to an agent, or move a queued ticket.
    ///
    /// Coordinator: check the gate and the agent state, move to Ready. On a ticket that is
    /// queued already, `--order <n>` (with or without `--to` its agent) sets its position in the
    /// queue, and `--to <other agent>` moves it to the queue of that agent.
    #[command(display_order = 13)]
    Assign {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Name of the dev agent that gets the ticket, for example claude@host-a. Only
        /// `assign <n> --order <number>` may leave it out (the queued ticket keeps its agent).
        #[arg(long)]
        to: Option<String>,
        /// Assign although the agent lacks a capability that the ticket needs (`Needs:` line or
        /// `needs:` label). Needs --why; both are recorded in the signed assignment message.
        #[arg(long, requires = "to")]
        override_capabilities: bool,
        /// Why the override is right (only with --override-capabilities).
        #[arg(long, requires = "override_capabilities")]
        why: Option<String>,
        /// Position in the queue of the agent: a whole number, lowest first (board field
        /// `Order`, created on first use). The next ticket of an agent is its lowest `Order`
        /// among Ready. Default: the end of the queue. On a queued ticket this
        /// moves it within the queue (or, with another `--to`, sets the position in the new
        /// queue; the default there is the end of it).
        #[arg(long, allow_hyphen_values = true)]
        order: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Create, adopt or split a ticket.
    ///
    /// Coordinator: create a ticket (`new`), put an existing issue on the board (`adopt`), or move the
    /// open part of a ticket to a new one (`split`).
    #[command(display_order = 16)]
    Ticket {
        #[command(subcommand)]
        action: TicketAction,
    },
    /// Take a ticket from its agent.
    ///
    /// Coordinator: with --to the ticket goes to Ready for that agent, without it to Backlog (a
    /// ticket in Ready always has an agent). A reason is needed: --reason dead, stopping, late or
    /// blocked-too-long (with --why for the text), or --derived.
    #[command(display_order = 20)]
    Reassign {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Why: dead, stopping, late or blocked-too-long. Needed unless --derived.
        #[arg(
            long,
            required_unless_present = "derived",
            conflicts_with = "derived",
            value_parser = clap::builder::PossibleValuesParser::new(crate::rules::reassign::Reason::WORDS)
        )]
        reason: Option<String>,
        /// The free text that goes with the reason (what you saw).
        #[arg(long, requires = "reason")]
        why: Option<String>,
        /// Derive the reason from the board: the agent of the ticket is dead (no heartbeat
        /// for 5 intervals) or draining or left. Refused if it is none of these.
        #[arg(long)]
        derived: bool,
        /// The new agent: the ticket goes to Ready for it. Without --to the Agent field is
        /// cleared and the ticket goes to Backlog (`assign` sets an agent later).
        #[arg(long)]
        to: Option<String>,
        /// With --to: the new agent lacks a capability that the ticket needs; the --reason
        /// of the reassign is the reason of the override and is recorded.
        #[arg(long, requires = "to")]
        override_capabilities: bool,
        #[command(flatten)]
        sel: Sel,
    },
}

impl PlanCmd {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            PlanCmd::Unblock { .. } => "unblock",
            PlanCmd::Assign { .. } => "assign",
            PlanCmd::Ticket { .. } => "ticket",
            PlanCmd::Reassign { .. } => "reassign",
        }
    }
}

/// The commands of the group `review`: verifying and ending tickets, and reporting.
#[derive(Debug, Subcommand)]
pub enum ReviewCmd {
    /// Check evidence and CI of a ticket in Review.
    ///
    /// Coordinator: check evidence and CI of a ticket in Review.
    #[command(display_order = 17)]
    Verify {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// What you found when you checked the Gate yourself (recorded in the result).
        #[arg(long)]
        body: Option<String>,
        /// Your own Gate check failed although the evidence holds: record a failed verify with
        /// the body as the failure (needs --body).
        #[arg(long)]
        fail: bool,
        /// A CI run that is part of the evidence (spec/ci#which-ci-runs-count); see `done --run`.
        #[arg(long = "run")]
        runs: Vec<String>,
        /// What you checked for a local-run done (`ci_mode: local`): host, command, rc, log.
        /// Required then (not with --fail). Refused with `local-gate-not-enabled` in
        /// `ci_mode: ci`; not for a headless coordinator.
        #[arg(long = "local-run")]
        local_run: Option<String>,
        /// Run this check of AUTHORITY.md (`checks`) yourself on a clean checkout of the head of
        /// the done, and record the result as the local run (repeatable; `ci_mode: local`). The
        /// tool writes the line; you type no result. A check that does not exit 0 is refused
        /// with `check-failed` and nothing is written. Not with --local-run or --fail; not for
        /// a headless coordinator.
        #[arg(long = "run-check", value_name = "NAME", conflicts_with_all = ["local_run", "fail"])]
        run_check: Vec<String>,
        /// With --run-check: each check runs on this commit first (a rev of the checkout, an
        /// ancestor of the head of the done) and must fail there, then on the head. A check
        /// that exits 0 on this commit is refused with `check-not-red`. The line of the tool
        /// then says `red at <sha>`.
        #[arg(long = "must-fail-at", value_name = "REV", requires = "run_check")]
        must_fail_at: Option<String>,
        /// With --run-check: a git checkout of the repo of the PR (default: the current
        /// directory). The checks run in a new work tree, not in this directory.
        #[arg(long, requires = "run_check")]
        work_dir: Option<PathBuf>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Merge the PR of a verified ticket.
    ///
    /// Coordinator: merge the PR of a verified ticket at the verified head SHA, delete its
    /// branch, close the ticket. Only if AUTHORITY.md lets the coordinator merge.
    #[command(display_order = 18)]
    Merge {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// How GitHub merges: squash (default), merge or rebase.
        #[arg(long, default_value = "squash")]
        method: String,
        /// A CI run that is part of the evidence (spec/ci#which-ci-runs-count); see `done --run`.
        #[arg(long = "run")]
        runs: Vec<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Close or drop a ticket (Done and Dropped are final).
    ///
    /// Coordinator: close a ticket. Without a flag crewboard looks for the owner's merge of the PR
    /// (Done); with `--why` it looks too, and when it finds no owner merge it drops the ticket by
    /// your judgment (Dropped; with an owner merge the ticket is Done and the text goes into the
    /// note); `--verified` closes a PR that is merged at the head of a passed verify (Done). Done
    /// and Dropped are final. A drop closes an open issue as "not planned". Its note names a PR
    /// of the ticket that another account than the owner merged.
    #[command(display_order = 19)]
    Close {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Review -> Done after a passed `verify`, for a PR that is merged at the verified head
        /// (an open PR: use `merge`).
        #[arg(long, conflicts_with = "why")]
        verified: bool,
        /// Drop the ticket by your judgment when no owner merge exists (no PR, or the ticket will
        /// not be done): Status Dropped. When `close` finds an owner merge, the ticket is Done and
        /// the text is a line of the close note. The text goes into the note on the ticket; name
        /// a replacing ticket in it. A drop also closes the issue as "not planned" when it is
        /// open.
        #[arg(long, value_name = "TEXT")]
        why: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Post a project status update.
    ///
    /// Coordinator: post a project status update (first line `from=<agent>`).
    #[command(display_order = 21)]
    ReportStatus {
        /// on-track, at-risk, off-track, inactive or complete.
        #[arg(long)]
        health: String,
        /// The status text.
        #[arg(long)]
        body: Option<String>,
        /// File with the text (`-` reads standard input).
        #[arg(long)]
        body_file: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Print a retrospective report from the signed log.
    ///
    /// Any reader of the board (the owner, the coordinator): count the verified signed messages
    /// of the tickets and print why work went back (verify fails by class), where it stopped
    /// (questions, blocks), which refusals the dev agents named and how long the steps took. A
    /// dropped ticket whose drop note names a merged PR has its own count. The section Outcome
    /// says how many merged tickets came back or were reverted on the default branch, and how
    /// much the owner had to answer. It counts classes and ranks no agent. The last section,
    /// Suggestions, applies fixed thresholds to these counts: a rule candidate, a rule to look
    /// at again, a check that never failed or is flaky, a slow step, a long owner wait, a group
    /// whose work comes back, review fails without a tag, a review mode that holds up badly. It
    /// writes nothing and calls no model. Exit 1: no ticket with a signed assignment.
    #[command(display_order = 33)]
    Retro {
        /// Print the report as JSON, with the comment URL, the sender and the addressee of
        /// every listed event.
        #[arg(long, conflicts_with = "draft_rules")]
        json: bool,
        /// Print only the YAML of a draft `rules:` entry for each rule candidate, to paste into
        /// AUTHORITY.md in a PR. The owner writes the rule. Exit 0, also with no draft (no
        /// output).
        #[arg(long)]
        draft_rules: bool,
        /// Only the tickets with a signed message since this time (`2026-10-16T08:00:00Z`) or
        /// this long ago (`2h`, `7d`). The whole log of each of these tickets counts.
        #[arg(long)]
        since: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Verify and merge CI-only tickets in Review.
    ///
    /// Headless coordinator: verify, and merge when allowed, every Review ticket whose Gate
    /// is CI only. Needs no event. Refused in a config dir that is not headless.
    #[command(hide = true, display_order = 29)]
    Tick {
        /// A git checkout of the repo. With it the tick also verifies a local-run ticket whose
        /// signed Gate is `checks: <name>, ...`: it runs those checks of AUTHORITY.md on a clean
        /// checkout of the PR head, like `verify --run-check`. Without it such a ticket is left.
        #[arg(long)]
        work_dir: Option<PathBuf>,
        #[command(flatten)]
        sel: Sel,
    },
}

impl ReviewCmd {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            ReviewCmd::Verify { .. } => "verify",
            ReviewCmd::Merge { .. } => "merge",
            ReviewCmd::Close { .. } => "close",
            ReviewCmd::ReportStatus { .. } => "report-status",
            ReviewCmd::Retro { .. } => "retro",
            ReviewCmd::Tick { .. } => "tick",
        }
    }
}

/// The commands of the group `watch`: reading events and the board.
#[derive(Debug, Subcommand)]
pub enum WatchCmd {
    /// Wait for events and print them.
    ///
    /// Agent: block until there are new events for this agent, print them, exit. The silent loop
    /// for a Monitor tool is `crewboard monitor` (`crewboard resume` prints its command line).
    #[command(display_order = 4)]
    Watch {
        /// How long to wait (default: `timeout` of the `[loop]` table of the agent config, else 30m).
        #[arg(long)]
        timeout: Option<String>,
        /// Time between polls (default: `interval` of `[loop]`, else 60s).
        #[arg(long)]
        interval: Option<String>,
        /// Print the events as JSON.
        #[arg(long)]
        json: bool,
        /// Replace a damaged cursor with "now".
        #[arg(long)]
        reset_cursor: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// One poll for a scheduler.
    ///
    /// Scheduler: one poll. Start the model only on exit 0.
    #[command(hide = true, display_order = 5)]
    Poll {
        /// Only report whether events are pending (exit 0 / 1 / >=2). Prints no events and
        /// does not move the cursor. Prints one line. With events pending, the line is the text
        /// `events pending: ...`, and `--json` does not change it. With no events, the line is
        /// the text `no events: ...`, or one JSON object with `--json`.
        #[arg(long)]
        quiet: bool,
        /// Print the events as JSON. With `--quiet` it changes only the line for no events.
        #[arg(long)]
        json: bool,
        /// Replace a damaged cursor with "now".
        #[arg(long)]
        reset_cursor: bool,
        /// Write no heartbeat in this cycle. `crewboard wake` passes it while its wake command
        /// fails, so that an agent that cannot work turns late and then dead on the board.
        #[arg(long)]
        hold_heartbeat: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Silent watch loop for a Monitor tool.
    ///
    /// Agent: a silent loop around `watch` for a Monitor tool. It prints nothing while there are
    /// no events, prints the events once and exits 0 when there are some, and on an error prints
    /// ONE line `crewboard-watch: exit <code>: <reason> (<status>)` and exits with that code (2,
    /// 3, 4, or 64 for a bad option). An exit 3 of `watch` that can end by itself (a network
    /// error, HTTP 500, 502, 503 or 504, a rate limit) is tried again for at least 30 minutes
    /// first; every other exit 3 is reported at once. Arguments after `--` go to `watch`. The
    /// name `monitor` stays for ever, because Monitor tool configs call it.
    #[command(hide = true, display_order = 6)]
    Monitor {
        #[command(flatten)]
        m: MonitorArgs,
    },
    /// Show the board, the agents and tickets that need care.
    ///
    /// Any: board summary, agents with derived liveness, stale tickets, foreign comments. A
    /// ticket in Review shows how long it has waited since the latest `done`; over the
    /// `verify` time of the late-work table (30 minutes by default) it reads `waiting for
    /// verify since <t>`; a ticket that passed `verify` on the current PR head reads `verified,
    /// waiting for merge since <t>`. `--json` has `review_wait_s`, `review_done_at`,
    /// `waiting_for_verify` and `verified_waiting_since`.
    /// `--agents` lists the active agents instead (fewest open tickets first); `--can` keeps the
    /// ones that meet a requirement.
    ///
    /// The text lists the agents of the crew now. It counts the agents that are gone in one line
    /// (`gone: <n> agents (left <n>, rejected <n>)`): an agent that left as the registry log
    /// says, or that the owner rejected. An agent that is gone stays in the list while a ticket
    /// that has not ended names it, while its heartbeat is younger than the dead limit, while a
    /// late wait names it, or while it is rejected and a trust problem names it. A left agent
    /// whose State was set back is not gone. `--all` lists every agent.
    ///
    /// The text also counts what is old in one line each. A security event older than 14 days
    /// is counted by kind (`older than 14 days: unknown-sender <n>, ... (<first day> to <last
    /// day>)`); the line `security events: <n>` has the full count. Of the events of the last
    /// 14 days the 20 newest are listed, and the others are counted (`and <n> more of the last
    /// 14 days: ...`). An owner comment that somebody else edited is listed at any age. A
    /// ticket that ended (Done or Dropped) and whose board item did not change for more than
    /// 14 days is counted (`ended more than 14 days ago: Done <n>, Dropped <n>`). Of the
    /// tickets that ended in the last 14 days the 20 newest are listed. A ticket that has not
    /// ended and a ticket whose board Status the signed log does not support are always
    /// listed. `--all` lists each event and each ticket.
    #[command(display_order = 26)]
    Status {
        /// Print the status (with `--agents`: the agent list) as JSON.
        #[arg(long)]
        json: bool,
        /// List each foreign comment (issue, id, URL, author, time, reason) in the text output.
        /// `--json` always lists them.
        #[arg(long)]
        verbose: bool,
        /// Only the queues: per dev agent In Progress, then Ready in order, with counts and a
        /// note when one agent has 3 or more Ready tickets than another that can take the
        /// same work. With `--json` the full status gets a `queue` key.
        #[arg(long, conflicts_with = "agents")]
        queue: bool,
        /// List also the agents that are gone, and each line about them (their `unknown-sender`
        /// events from before they went, their registry notes, their item ids), each security
        /// event and each ended ticket that the text counts (older than 14 days, or over the
        /// 20 newest of the last 14 days) in the text output. `--json` always has every agent, event and ticket; `gone_agents` names
        /// the agents and `old_security_events` counts the events that the text counts.
        #[arg(long, conflicts_with_all = ["queue", "agents", "check"])]
        all: bool,
        /// List the active agents that meet the `--can` requirements, fewest open tickets first,
        /// instead of the board.
        #[arg(long, conflicts_with = "verbose")]
        agents: bool,
        /// Health check for a cron job or a CI job: the same read, then only the problems, one
        /// line each with the fix or the command that shows more (an agent that is late, dead,
        /// UNTRUSTED, below `min_version` or without its toolchain, a trust problem, an Agent
        /// field near the option limit, foreign comments in the registry, an owner answer
        /// that is overdue, a registry near the comment limit, this binary below
        /// `min_version`). Exit 2 (`status-check-failed`) with a problem, else one `ok` line
        /// and exit 0; exit 3 when GitHub does not answer. With `--json`: the full status,
        /// which has `problems`.
        #[arg(long, conflicts_with_all = ["verbose", "queue", "agents"])]
        check: bool,
        /// Read every comment of each repo from GitHub again, not the local copy of the feed.
        /// Without it, `status` keeps a copy of the comments of each repo in the config dir
        /// and reads only the changes; a comment that was deleted leaves the copy at the next
        /// full read (one each 24 hours). The line `feed:` of the text says which read it was.
        /// `--check` always reads in full.
        #[arg(long, conflicts_with = "agents")]
        full: bool,
        /// With `--agents`: a requirement (repeatable, or comma separated): a declared tag, a bare
        /// architecture (`x86_64`, `arm64`), or `arch:`, `os:`, `tool:`, `cpu:`, `ram:`, `tier:`
        /// plus a value.
        #[arg(long = "can", requires = "agents")]
        can: Vec<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// List your tickets and what each one needs.
    ///
    /// Dev: your In Progress and Ready tickets, best first, and what each owned ticket needs
    /// now. Exit 0: a ticket needs you now (In Progress without running CI, red or green CI,
    /// no PR yet, a failed verify, an answer after a block or a question, or a Ready or parked
    /// ticket while nothing is In Progress). Exit 1: nothing to do now, every owned ticket
    /// waits (CI of the PR head still runs, no answer yet, or Review), or you own none. An In
    /// Progress ticket whose PR head is behind its base shows a `hint:` line (`behind main by
    /// N commits; merge main before done`). The hint is advice and never changes the exit code.
    ///
    /// With a ticket (`mine <n>`): the signed thread of your ticket since your current
    /// assignment, newest first. It shows the messages of the coordinator (answers, infos, verify
    /// reports, unblock answers, reassign notices), the owner comments that count, and your own
    /// messages (not the `take`). A comment that does not count (not signed by the crew, a copy,
    /// or edited) is not shown; one line counts them. A long message is cut with a note. Only the
    /// newest 15 messages are shown; a note counts the older ones. Read it at the start of each wake and before you
    /// ask the coordinator. Exit 0. A ticket that the signed log does not assign to you is refused
    /// (`mine-not-your-ticket`). It writes nothing. The text of a message stands after `| `.
    ///
    /// For an agent with the coordinator role, `mine <ticket>` prints the signed log of any
    /// ticket of the initiative: lines `signed: ...` (the assignee, the Gate, the guard, the
    /// latest `done` with its PR and SHA and its verify result, an open question) and the
    /// messages that count since the latest assignment.
    #[command(display_order = 27)]
    Mine {
        /// Your ticket: an issue number, or `<owner>/<repo>#<n>`. Without it: the list of your
        /// tickets.
        issue: Option<String>,
        /// Print nothing; only the exit code tells (0 work to do now, 1 nothing to do now),
        /// for `crewboard wake`. Not with a ticket.
        #[arg(long, conflicts_with_all = ["json", "issue"])]
        quiet: bool,
        /// Print one JSON object instead of the text: `agent`, `rows`, `now`, `needs_agent` and
        /// `first_ticket`. The exit code is the same. With a ticket: `ticket`, `agent`, `since`,
        /// `messages` (newest first), `left_out` and `not_counted`.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        sel: Sel,
    },
    /// Internal, for `crewboard wake`: read an events file and print the events that
    /// need an action and that the agent has not acted on since `--since`, one line each
    /// (`<repo>#<n> <kind> again|twice`). `--list` prints each event of the file and reads nothing.
    #[command(hide = true)]
    #[command(display_order = 28)]
    Acted {
        /// The events file of the wake.
        #[arg(long)]
        events_file: PathBuf,
        /// Start of the wake, `YYYY-MM-DDTHH:MM:SSZ`: a message before it is no act.
        #[arg(long)]
        since: Option<String>,
        /// Print `<repo>#<n> <kind>` for every event of the file (the receipts); no board read.
        #[arg(long)]
        list: bool,
        /// Append the events that go to the next wake (with a marker line) to this file.
        #[arg(long)]
        redeliver_to: Option<PathBuf>,
        #[command(flatten)]
        sel: Sel,
    },
}

impl WatchCmd {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            WatchCmd::Watch { .. } => "watch",
            WatchCmd::Poll { .. } => "poll",
            WatchCmd::Monitor { .. } => "monitor",
            WatchCmd::Status { .. } => "status",
            WatchCmd::Mine { .. } => "mine",
            WatchCmd::Acted { .. } => "acted",
        }
    }
}

/// The commands of the group `host`: the host: doctor, lock, gate, skill, update, wake, hook and agent setup.
#[derive(Debug, Subcommand)]
pub enum HostCmd {
    /// Check this host, an agent, the board or a repo move.
    ///
    /// Any: a local check of this host. Prints the versions of `gh` and `git`, whether the
    /// agent skill is installed, the isolation of checks, and whether the `headless` key of
    /// the config dir (a guardrail) is on. Reads no board. `--setup` checks a new agent.
    /// `--repo-move` is the read-only dry run before and after a repo transfer or rename.
    /// `--readiness` says what a repo still needs before agents work unattended.
    #[command(display_order = 36)]
    Doctor {
        /// Also read the board and warn about built-in project workflows that write Status behind
        /// crewboard (fix for the four that `init` deletes: `crewboard init`). A warning
        /// only: the exit stays the one of the local check.
        #[arg(long, conflicts_with_all = ["setup", "repo_move", "readiness"])]
        board: bool,
        /// Dry run for a repo transfer or rename (read only): count the signed messages that
        /// verify under the current repo name and under each `former_repos` name of
        /// AUTHORITY.md and how many the crew accepts, and list the ones that verify under no name
        /// and the ones that verify but that the crew does not accept (with the reason). Exit 0
        /// whatever it finds.
        #[arg(long = "repo-move", conflicts_with_all = ["setup", "readiness"])]
        repo_move: bool,
        /// How ready the main repo is to run as a software factory (read only): one line per
        /// criterion, ok or missing with the fix (AUTHORITY.md, checks, protected paths, branch
        /// rule, required CI, round limit, daily digest), the share of open tickets with a typed
        /// Gate, and `n of m criteria met`. Exit 0 for any finding; a config or token error still
        /// fails.
        #[arg(long, conflicts_with = "setup")]
        readiness: bool,
        /// Agent: check the setup of this agent instead (token, push access, plain gh, git
        /// identity, runtime, board, AUTHORITY.md, approval, scheduled wakes). Read only. One line
        /// per check:
        /// ok, FAIL with the fix, or skip. Exit 2 if a check fails. Run it with the agent's
        /// environment: `crewboard agent exec --agent-dir <agent-dir> -- crewboard doctor --setup`.
        #[arg(long)]
        setup: bool,
        /// The checkout of the agent, for the git identity check (default: this directory).
        #[arg(long, requires = "setup")]
        work_dir: Option<PathBuf>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Host lock for heavy jobs on a shared host.
    ///
    /// Any: the host lock of a shared host, so that heavy jobs (a full build, a stress gate) run one
    /// at a time and a dead agent cannot hold the lock forever. Subcommands: take, release, status,
    /// break, run, ci-wait, ci-done, ci-status. Exit codes: 0, 1, 2, 3, 64 (usage), 75 (held),
    /// 76 (CI runs or waits), 77 (held by your own parent process), or that of CMD for `run`.
    /// `crewboard lock --help` prints the full text. Unix only.
    #[command(disable_help_flag = true)]
    #[command(display_order = 37)]
    Lock {
        /// The subcommand, the lock directory and the options, for example
        /// `run <dir> --holder AGENT --wait 1h -- CMD...`. Read by `crewboard lock --help`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Install the crewboard skill.
    ///
    /// Any: install the crewboard skill (its files are inside this binary) and link it for the
    /// agent runtimes, or print where it is installed. Reads no board. Unix only.
    #[command(display_order = 38)]
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// Update or downgrade this binary.
    ///
    /// Any: update (or downgrade) this binary from a GitHub release or from a local directory,
    /// then run `skill install` with the new binary. Nothing changes on the host until the
    /// checksum, the build attestation of a release (when this host can check it, see
    /// `--no-attestation`), the tarball paths and `--version` of the new binary have passed. Keeps no
    /// backup: the way back is `--release <old tag>`. Exit codes: 0 (also "already installed" and
    /// "latest is older, not downgrading"), 2 (refused: a binary in a Homebrew Cellar, or one that
    /// a deb or rpm package installed; no release for this platform, release missing or not
    /// readable, checksum, attestation, tarball or version check failed), 3 (a failed step:
    /// a write or the download), 4 (a token that GitHub refuses), 64 (usage). When the binary is
    /// updated but `skill install` fails, the exit code is that of `skill install` (1: a SKIP,
    /// 3: a failed step).
    /// Needs a release for aarch64-apple-darwin, x86_64-apple-darwin, x86_64-unknown-linux-gnu or
    /// aarch64-unknown-linux-gnu. Token: `GH_TOKEN`, else `GITHUB_TOKEN`, else none; a private
    /// repo needs one with read access (`GH_TOKEN=$(gh auth token) crewboard update`).
    #[command(display_order = 39)]
    Update {
        /// Install this release (a tag `vX.Y.Z`) instead of the latest one. It may be older
        /// than the installed version: this is the rollback.
        #[arg(long, value_name = "vX.Y.Z", conflicts_with = "from", value_parser = ops::update_cmd::parse_tag)]
        release: Option<String>,
        /// Install from a local directory that holds `SHA256SUMS` and the tarball
        /// `crewboard-<version>-<target>.tar.gz` of this host (a downloaded release or build
        /// artifact). Uses no network.
        #[arg(long, value_name = "DIR")]
        from: Option<PathBuf>,
        /// The GitHub repository that holds the releases (for a fork). Not used with `--from`.
        #[arg(long, value_name = "OWNER/NAME", default_value = ops::update_cmd::DEFAULT_REPO, value_parser = ops::update_cmd::parse_repo)]
        repo: String,
        /// Print installed version, target, source and the version that would be installed
        /// (`plan:` lines), and change nothing. A release is looked up on GitHub; nothing is
        /// downloaded.
        #[arg(long)]
        check: bool,
        /// Do not check the build attestation of a release. Without this option, `update` runs
        /// `gh attestation verify` on the download: the release workflow of the repository
        /// must have built it at the tag of the release. The check needs `gh` 2.49 or newer on
        /// the PATH with a login (`gh auth login`, or `GH_TOKEN`); a host without that skips
        /// the check with a warning. Use the option for a fork without attestations (a private
        /// repository has none). On a host that cannot reach the attestation service, check
        /// the download on another host and install it with `--from`.
        #[arg(long, conflicts_with = "from")]
        no_attestation: bool,
    },
    /// Wake an unattended agent from a scheduler (`wake install`).
    ///
    /// One run polls the board and starts the wake command only when there is something to do;
    /// a quiet board starts no model. `wake install --agent-dir DIR` writes and enables the unit
    /// that runs it every few minutes; `wake uninstall` and `wake status` undo and show it.
    /// `agent add --install-wake` is the normal way to install it.
    ///
    /// Tuning options that work but are not listed below: --work-backoff, --retry-delays,
    /// --stale-after, --empty-grace, --state-dir, --lock-dir, --log, --events-file, --max-wake,
    /// --heartbeat-every, --print-state-dir, --shim-dir, --allow, --runtime-flags, --runtime-bin,
    /// --prompt-extra, --host-lock, --no-events-hook, --events-every and --print-cmd.
    #[command(args_conflicts_with_subcommands = true)]
    #[command(hide = true, display_order = 40)]
    Wake {
        #[command(flatten)]
        w: Box<crate::wake::cmd::WakeArgs>,
        #[command(subcommand)]
        action: Option<crate::wake::install::WakeAction>,
    },
    /// Internal: hooks that a runtime calls during a wake.
    #[command(hide = true)]
    #[command(display_order = 41)]
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },
    /// Run a command N times on one commit and keep evidence.
    ///
    /// Any: run a command N times in a row (a flake check: the same command, the same commit) and
    /// keep honest evidence. Every run writes its own log, is judged by its own exit code and
    /// result lines, and must run on one commit. `crewboard repeat --help` prints the full text.
    #[command(display_order = 42, after_help = REPEAT_MORE)]
    Repeat(RepeatArgs),
    /// Run checks of AUTHORITY.md on a clean checkout of a commit.
    ///
    /// Any: run the named `checks` of AUTHORITY.md (all of them without a name) as `verify
    /// --run-check` runs them: without a shell, in a new work tree of exactly one commit, with
    /// the cut-down environment and the time limit of the file. A dev runs it before `done`. The
    /// owner tries the checks of a draft with --authority-file. It writes nothing to the board,
    /// and a pass is no evidence of a `done` or a `verify`. On the host it writes the logs and,
    /// for the checks of the default branch, the checks record of the agent dir: the checks list
    /// must be the one that the operator of the host confirmed, else the run is refused with
    /// `checks-changed` (`crewboard agent trust-checks`). Changes that no commit holds are not
    /// tested.
    #[command(display_order = 43)]
    Check {
        /// The names of the checks, in the order to run them (default: every check of the
        /// file, in its order). The run stops at the first check that fails.
        names: Vec<String>,
        /// The commit to test, as git names it (default `HEAD`).
        #[arg(long, default_value = "HEAD")]
        rev: String,
        /// Prove that the named checks can fail: each one runs on this commit first (an
        /// ancestor of the tested commit) and must fail there, then on the tested commit. A
        /// check that exits 0 on this commit is refused with `check-not-red`. Needs a name.
        #[arg(long = "must-fail-at", value_name = "REV")]
        must_fail_at: Option<String>,
        /// A git checkout of the repo (default: this directory).
        #[arg(long = "work-dir")]
        work_dir: Option<PathBuf>,
        /// Read `checks`, `check_env`, `check_timeout`, `check_passes` and `protected_paths` from this file
        /// and not from AUTHORITY.md on the default branch. No board is read then.
        #[arg(long = "authority-file")]
        authority_file: Option<PathBuf>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Set up and run one agent on this host.
    ///
    /// Any: run a command as one agent. `exec` runs CMD with the environment of an agent dir (the
    /// `gh` shim first on the PATH, an empty `gh` config dir, the config dir; no token, and the
    /// token variables of the caller are removed). `env` prints the same as `export` lines for
    /// `eval`. `with-env` runs CMD with the token of the env file `--env-file`. Unix only. `add` and
    /// `shim` set an agent up. `profile` shows or changes what the agent declares, `token` stores
    /// the token of the agent account on this host, and `selftest` proves that the agent sees events.
    #[command(display_order = 44)]
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },
}

impl HostCmd {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            HostCmd::Doctor { .. } => "doctor",
            HostCmd::Lock { .. } => "lock",
            HostCmd::Skill { .. } => "skill",
            HostCmd::Update { .. } => "update",
            HostCmd::Wake { .. } => "wake",
            HostCmd::Hook { .. } => "hook",
            HostCmd::Repeat(_) => "repeat",
            HostCmd::Check { .. } => "check",
            HostCmd::Agent { action } => match action {
                AgentAction::Profile { .. } => "agent profile",
                AgentAction::Token { .. } => "agent token",
                AgentAction::TrustToolchain { .. } => "agent trust-toolchain",
                AgentAction::TrustChecks { .. } => "agent trust-checks",
                AgentAction::Selftest { .. } => "agent selftest",
                _ => "agent",
            },
        }
    }
}

/// The subcommands of `hook`.
#[derive(Debug, Subcommand)]
pub enum HookAction {
    /// The PostToolUse hook of a Claude wake: poll the board at most once per interval and give
    /// new events to the model. Always exits 0; reads no standard input.
    PostToolUse(crate::wake::hook_cmd::PostToolUseArgs),
}

/// The actions of `crewboard skill`.
#[derive(Debug, Subcommand)]
pub enum SkillAction {
    /// Install the skill and link it for the runtimes.
    ///
    /// Copy the skill to `~/.config/agent-skills/crewboard/` and link it into the skills
    /// directory of each runtime (claude, codex, copilot, hermes) that is present: its skills
    /// directory or its config directory (`~/.claude`, ...) exists, or its binary is on `PATH`.
    /// A host without a runtime gets the shared copy only. It overwrites the
    /// skill files of that copy, removes the files that an earlier install wrote and this binary
    /// does not have, and never overwrites a real directory or a link that points elsewhere (the
    /// exit is then 1; a step that fails, such as a write, exits 3). Run it again after an upgrade: it is idempotent. Without a clone,
    /// `--link` stops with exit 4.
    Install {
        /// Link the skill into this runtime even if it is not found on the host, and create its
        /// skills directory if it is missing: claude, codex, copilot or hermes (repeatable).
        /// Without it, every runtime that is present gets a link.
        #[arg(long = "runtime", value_name = "NAME")]
        runtimes: Vec<String>,
        /// Make the shared path a symlink to the `skill/` directory of a clone (live edits, for
        /// development) instead of a copy. The clone is `--from`, else the first directory above
        /// the current one with `skill/SKILL.md` next to the `Cargo.toml` of crewboard.
        #[arg(long)]
        link: bool,
        /// With `--link`: the clone of crewboard (the directory that holds `skill/`).
        #[arg(long, requires = "link", value_name = "DIR")]
        from: Option<PathBuf>,
        /// Print what would happen and change nothing.
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        /// Do it (the default; kept so that `install --apply` of the old script still works).
        #[arg(long, hide = true)]
        apply: bool,
    },
    /// Print the directory of the shared copy (`~/.config/agent-skills/crewboard`).
    Path,
}

/// The subcommands of `agent`.
// `Add` has many options and one value is built per run: a box would only hide the options.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
pub enum AgentAction {
    /// Show or change what an agent declares.
    ///
    /// Agent or owner: the profile (declared tags, tier, background text) of an agent. `show`
    /// prints it with the detected facts and the recent changes; `set` changes it.
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Store the token of the agent account.
    ///
    /// Any: the token of the agent account goes into the env file of the initiative, without a
    /// text editor and without a command line that holds the token. It reads the token from
    /// standard input (typed without echo on a terminal, or piped), asks GitHub whose token it
    /// is and which scopes it has, and only then writes the env file (mode 600, by a rename; a
    /// dir that crewboard creates gets mode 700, an existing dir keeps its mode). The env file
    /// is the global `--env-file`, else `~/.config/crewboard/<initiative>.env`: here, as for
    /// `agent add --token-stdin`, `--env-file` names the file to write. A token without the scopes `repo` and `project`, or with `workflow`, is refused
    /// and nothing is written. The token is never printed. Exit 2 for a refused token, 3 for a network failure, 4 for a bad input.
    Token {
        /// The initiative: it names the env file `~/.config/crewboard/<initiative>.env`
        /// (default: the only initiative in the config dir). Not needed with `--env-file`.
        #[arg(long)]
        initiative: Option<String>,
        /// Refuse a token that belongs to another account than this login.
        #[arg(long)]
        crew_login: Option<String>,
        /// A one-person trial (one account for the owner and the agents): the token is the
        /// owner's, so the `workflow` scope passes with a note. A crew still refuses it.
        #[arg(long, conflicts_with = "crew_login")]
        insecure_one_account: bool,
    },
    /// Confirm a changed command list of the board file.
    ///
    /// Owner of the agent host, a person and never the agent: confirm the command list of
    /// `.crewboard.toml` that the last `start` of this agent dir refused with rule
    /// `toolchain-changed`. The list is every string of the file that crewboard runs on this
    /// host: `required_tools`, `smoke_cmd` and the names of `detect_tools`. The command prints the
    /// old list and the new one, each command on its own line, and then records the new one;
    /// the next `start` runs it. `--list` names the list, as the refusal printed it: when another
    /// list waits by now, nothing is confirmed (`toolchain-other-list`), and the command shows
    /// the list of now. No list waits: it prints the confirmed list and changes nothing. It
    /// reads no token and no board. Two guardrails, not boundaries: the model of a scheduled
    /// wake is refused (`toolchain-trust-in-wake`; the variable `CREWBOARD_WAKE` marks it, a
    /// `--wake-cmd` command does not have it, and a model with a shell can clear it), and a list
    /// is confirmed only when standard input is a terminal (`toolchain-trust-no-terminal`). The
    /// rule is the same in every config dir, also in the one of a headless coordinator. The
    /// record is on the agent host, where the agent has a shell: the branch rule stays the first
    /// defence.
    TrustToolchain {
        /// The agent dir: this option, else `--config-dir`, else a non-empty
        /// $CREWBOARD_CONFIG_DIR, else `~/.config/crewboard`.
        #[arg(long)]
        agent_dir: Option<PathBuf>,
        /// The initiative (default: the only initiative in the agent dir).
        #[arg(long)]
        initiative: Option<String>,
        /// The list to confirm: the value that the refusal `toolchain-changed` printed in its
        /// confirm command. Needed when a list waits.
        #[arg(long, value_name = "ID")]
        list: Option<String>,
    },
    /// Confirm a changed checks list of AUTHORITY.md.
    ///
    /// Owner of the agent host, a person and never the agent: confirm the checks list of
    /// `AUTHORITY.md` that the last run of a check in this agent dir refused with rule
    /// `checks-changed`. The list is everything of the file that decides what a check runs on
    /// this host and how isolated it runs: the items of `checks`, `check_isolation`,
    /// `check_network`, `check_read` and `check_env`. The command prints the old list and the new
    /// one, each on its own line, and then records the new one; the next run of a check uses it.
    /// `--list` names the list, as the refusal printed it: when another list waits by now, nothing
    /// is confirmed (`checks-other-list`), and the command shows the list of now. Without
    /// `--list` it confirms nothing and shows the list that waits with its confirm command. No
    /// list waits: it prints the confirmed list and changes nothing. It reads no token and no
    /// board. Two guardrails, not boundaries: the model of a scheduled wake is refused
    /// (`checks-trust-in-wake`; the variable `CREWBOARD_WAKE` marks it, a `--wake-cmd` command
    /// does not have it, and a model with a shell can clear it), and a list is confirmed only
    /// when standard input is a terminal (`checks-trust-no-terminal`). The rule is the same in
    /// every config dir, also in the one of a headless coordinator, where `tick` runs the checks.
    /// The record is on the agent host, where the agent has a shell: the branch rule stays the
    /// first defence.
    TrustChecks {
        /// The agent dir: this option, else `--config-dir`, else a non-empty
        /// $CREWBOARD_CONFIG_DIR, else `~/.config/crewboard`.
        #[arg(long)]
        agent_dir: Option<PathBuf>,
        /// The initiative (default: the only initiative in the agent dir).
        #[arg(long)]
        initiative: Option<String>,
        /// The list to confirm: the value that the refusal `checks-changed` printed in its
        /// confirm command. Needed when a list waits.
        #[arg(long, value_name = "ID")]
        list: Option<String>,
    },
    /// Check that this agent can see events.
    ///
    /// Any: prove on the live board that this agent can see events. `start` runs it once; run it
    /// by hand to debug liveness.
    Selftest {
        #[command(flatten)]
        sel: Sel,
    },
    /// Run CMD with the environment of the agent dir.
    ///
    /// Replace this process by CMD, run with the environment of the agent dir.
    Exec {
        /// The config dir of the agent (default: `--config-dir`, else $CREWBOARD_CONFIG_DIR).
        #[arg(long)]
        agent_dir: Option<PathBuf>,
        /// The command and its arguments, after `--`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true, num_args = 1..)]
        cmd: Vec<String>,
    },
    /// Print export lines for the agent shell.
    ///
    /// Print `export` lines for the agent shell, never a token: `eval "$(crewboard agent env)"`.
    Env {
        /// The config dir of the agent (default: `--config-dir`, else $CREWBOARD_CONFIG_DIR).
        #[arg(long)]
        agent_dir: Option<PathBuf>,
    },
    /// Run CMD with the token of --env-file.
    ///
    /// Replace this process by CMD, run with the token and the settings of `--env-file`. The gh
    /// shim of an agent calls it; by hand, `agent exec` does the same for an agent dir.
    #[command(hide = true)]
    WithEnv {
        /// The command and its arguments, after `--`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true, num_args = 1..)]
        cmd: Vec<String>,
    },
    /// Set up one agent in one command.
    ///
    /// Owner of the agent host: set one agent up in one command (the agent dir, `join`, the `gh`
    /// shim, the crew id, the work dir, its git identity and `start`). A rerun is safe: a step
    /// that is done says so. `--env-file` is the env file of the agent account. With `--role
    /// headless-coordinator --from <dir>` it makes the config dir of the headless tick from the
    /// dir of the interactive coordinator.
    Add {
        /// The repository `<owner>/<repo>` (its `.crewboard.toml` is the board config), or the
        /// path of a board file (`.toml`).
        #[arg(value_name = "REPO|BOARD-FILE")]
        target: Option<String>,
        /// The board file, when the argument is a repository.
        #[arg(long)]
        board_file: Option<PathBuf>,
        /// The repository to clone, when the argument is a board file (default: the main repo of
        /// the board file).
        #[arg(long)]
        repo: Option<String>,
        /// The agent dir (default: `--config-dir`, else ~/.config/crewboard/agents/<initiative>-<runtime>).
        #[arg(long)]
        agent_dir: Option<PathBuf>,
        /// The agent name (default: <runtime>@<short host name>).
        #[arg(long)]
        agent: Option<String>,
        /// claude, codex, copilot or hermes (default: the first of them on the PATH).
        #[arg(long, value_enum)]
        runtime: Option<crate::base::runtime::Runtime>,
        /// The checkout of the repo (default: ~/crew/<initiative>-<agent dir name>).
        #[arg(long)]
        work_dir: Option<PathBuf>,
        /// The login of the account that this agent acts as: the shared one or your own (default: the
        /// login of the token).
        #[arg(long)]
        crew_login: Option<String>,
        /// The model, passed to `join --model`: the runtime label of the join request is
        /// `claude-code/<model>` for the runtime claude, else `codex/<model>`, `copilot/<model>` or
        /// `hermes/<model>`.
        #[arg(long)]
        model: Option<String>,
        /// The initiative, for the default names (default: that of the board config).
        #[arg(long)]
        initiative: Option<String>,
        /// dev (default), coordinator or headless-coordinator.
        #[arg(long, value_enum)]
        role: Option<ops::agent::AddRole>,
        /// With `--role headless-coordinator`: the agent dir of the interactive coordinator.
        #[arg(long)]
        from: Option<PathBuf>,
        /// After the join, print the exact `crewboard approve` line for the owner and wait for
        /// the approval (a check every 15 seconds, for up to 30 minutes; Ctrl-C is safe), then
        /// run `start`. Without it the command stops after the join and you run it again.
        #[arg(long)]
        wait_approval: bool,
        /// Test seam: seconds between two checks of `--wait-approval`. A release build ignores it.
        #[arg(long, hide = true, requires = "wait_approval")]
        wait_interval: Option<u64>,
        /// Test seam: the longest wait of `--wait-approval`, in seconds. A release build ignores it.
        #[arg(long, hide = true, requires = "wait_approval")]
        wait_max: Option<u64>,
        /// Read the token of the agent account from standard input (typed without echo, or piped
        /// from the first host), check it and write the env file first. The env file is
        /// `--env-file`, else `~/.config/crewboard/<initiative>.env` (then `--initiative` is
        /// needed). It replaces `agent token` and a copy of the file for a second host.
        #[arg(long)]
        token_stdin: bool,
        /// With `--token-stdin`: a one-person trial (one account for the owner and the agents).
        /// The token is the owner's, so the `workflow` scope passes with a note. A crew still
        /// refuses it.
        #[arg(long, requires = "token_stdin", conflicts_with = "crew_login")]
        insecure_one_account: bool,
        /// A dev agent: after a good `start` (and after `--wait-approval`), install and enable the
        /// scheduler unit with the code of `crewboard wake install`, with its defaults. Prints
        /// the status line and, if you must act, the `next:` line (on Linux the `loginctl
        /// enable-linger` command). Refuses, as `wake install` does, when a job of another name
        /// already wakes this agent: its fix line names `--replace` of `wake install`.
        #[arg(long)]
        install_wake: bool,
        /// With `--install-wake`: auto (default), launchd, systemd or cron.
        #[arg(long, value_enum, requires = "install_wake")]
        scheduler: Option<ops::agent::AddScheduler>,
        /// With `--install-wake`: the interval between two runs, for example 5m (default), 90s, 1h.
        #[arg(long, requires = "install_wake")]
        every: Option<String>,
        /// With `--install-wake`: one more allowed tool of the wake, as `wake install --allow`
        /// takes it (claude only). Repeat it for more.
        #[arg(long, requires = "install_wake")]
        allow: Vec<String>,
        /// Test seam: run `join` and `start`, and ask for the crew id, through this binary. Only
        /// a build with debug assertions reads it.
        #[arg(long, hide = true)]
        crewboard: Option<String>,
    },
    /// Write the gh stub of an agent dir again.
    ///
    /// Owner of the agent host: write the `gh` stub of an agent dir again (and, with `--work-dir`,
    /// the git identity of that checkout). The stub runs the real `gh` as the agent account.
    Shim {
        /// The agent dir: this option, else `--config-dir`, else a non-empty $CREWBOARD_CONFIG_DIR.
        /// There is no home default: with none of these the command exits 4.
        #[arg(long)]
        agent_dir: Option<PathBuf>,
        /// Also set the git identity of this checkout.
        #[arg(long)]
        work_dir: Option<PathBuf>,
        /// The real `gh` (default: the first `gh` on the PATH that is not the stub).
        #[arg(long)]
        real_gh: Option<PathBuf>,
        /// The login of the agent account (default: the `crew-id` file of the agent dir).
        #[arg(long)]
        crew_login: Option<String>,
        /// The dir of the stub (default: `<agent dir>/bin`).
        #[arg(long, hide = true)]
        bin_dir: Option<PathBuf>,
        /// The e-mail of the git identity.
        #[arg(long, hide = true)]
        email: Option<String>,
        /// Set only the git identity, no stub.
        #[arg(long, hide = true)]
        only_git: bool,
    },
}

/// The options of `monitor`. A flag that comes twice counts once, the last one: a caller adds
/// its flags after those of the re-arm command, and they win.
#[derive(Debug, Args, Clone)]
#[command(args_override_self = true)]
pub struct MonitorArgs {
    /// How long one `watch` waits (default: `timeout` of the `[loop]` table, else 30m).
    #[arg(long)]
    pub timeout: Option<String>,
    /// Time between polls inside one `watch` (default: `interval` of `[loop]`, else 60s).
    #[arg(long)]
    pub interval: Option<String>,
    /// Wait after a cycle without events, in seconds (default 2).
    #[arg(long)]
    pub pause: Option<String>,
    /// Stop silently with exit 0 after this many cycles without events (default 0 = never).
    #[arg(long, default_value_t = 0)]
    pub max_cycles: u64,
    /// Append one line per cycle to this file (never to standard output).
    #[arg(long)]
    pub log: Option<PathBuf>,
    /// Print the final error line as JSON: `{"monitor":"exit","code":..,"reason":"..","status":".."}`.
    #[arg(long)]
    pub json: bool,
    /// Replace a damaged cursor with "now".
    #[arg(long)]
    pub reset_cursor: bool,
    /// Test seam: run `watch` of this binary instead of in this process. Only a build with debug
    /// assertions reads it.
    #[arg(long, hide = true)]
    pub crewboard: Option<String>,
    #[command(flatten)]
    pub sel: Sel,
    /// Arguments for `watch`, after `--`.
    #[arg(last = true)]
    pub watch_args: Vec<String>,
}

/// The text of `repeat --help` after the options (the examples are tested).
const REPEAT_MORE: &str = "A run is green only if the command exits 0. With --result-re it must also have a result line in its \
own log, and no result line may match --fail-re. A missing result line is red. The head commit \
(git rev-parse HEAD) is read before and after every run; a change ends the loop with exit 2. The \
loop stops at the first red run. The command runs without a shell, in --work-dir.

Result lines of common runners (--result-re). The command is the one your repo uses; the exit code \
alone is enough for any runner, and --result-re only adds proof that tests ran:
  pytest:   --result-re '^=+ .*(passed|failed)'  (===== 5 passed in 0.12s =====)
  Jest:     --result-re '^Tests: '               (Tests: 1 failed, 4 passed, 5 total)
  Vitest:   --result-re '^\\s*Tests\\s'            (     Tests  5 passed (5))
  go test:  --result-re '^(ok|FAIL)\\s'           (ok  example.org/app  0.12s)
  Maven:    --result-re '^Tests run:'            (Tests run: 12, Failures: 0, Errors: 0)
  Gradle:   --result-re '^BUILD (SUCCESSFUL|FAILED)'
  xcodebuild: --result-re '^\\*\\* TEST (SUCCEEDED|FAILED) \\*\\*'
  cargo:    --result-re '^test result: '

Before each run `repeat` waits while a CI job runs or waits on this host (the host lock check).

Under a wake or a headless config dir, `repeat` needs --lock <dir> for a lock dir that the wake \
names with --host-lock: it starts a command, as `lock run` does.

Exit codes: 0 all N runs green on one commit; 1 a red run; 2 the commit changed (or --lock on a \
host without Unix process control, or a wake or headless scope without the grant of `lock run`); 3 CI did not finish within --ci-max-wait; 4 setup error (not a \
git checkout, cannot write the logs); 64 usage; 143 a TERM, INT or HUP stopped `repeat` (the \
command got it too, the lock is released).";

/// The options of `repeat`.
#[derive(Debug, Args)]
pub struct RepeatArgs {
    /// Number of runs in a row (a whole number, at least 1).
    #[arg(long = "times")]
    pub times: Option<String>,
    /// Take the host lock in this directory around EACH run.
    #[arg(long)]
    pub lock: Option<String>,
    /// The lock holder (default `$CREWBOARD_AGENT`, else `gate-loop`).
    #[arg(long = "holder")]
    pub holder: Option<String>,
    /// How long to wait for a live lock per run (default 3600 seconds; 90, 90s, 30m, 2h).
    #[arg(long, default_value = "3600")]
    pub lock_wait: String,
    /// Where `run-<n>.log` go (default: a new temp directory). Old files of that name are
    /// removed before the run, so they can never count.
    #[arg(long)]
    pub log_dir: Option<PathBuf>,
    /// The git checkout whose HEAD is recorded; CMD runs there (default: this directory).
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,
    /// Regular expression (the `regex` crate, per line) of a result line of the runner.
    #[arg(long)]
    pub result_re: Option<String>,
    /// Regular expression that makes a result line red (default: `FAILED` or a non-zero
    /// failed count). Used only with --result-re.
    #[arg(long)]
    pub fail_re: Option<String>,
    /// Do not look for CI before each run.
    #[arg(long)]
    pub no_ci_check: bool,
    /// Seconds between two CI checks while paused (default 10).
    #[arg(long, default_value = "10")]
    pub ci_poll: String,
    /// The longest pause for CI per run (default 3600 seconds). After that: exit 3.
    #[arg(long, default_value = "3600")]
    pub ci_max_wait: String,
    /// The command of one run, after `--`.
    #[arg(last = true)]
    pub cmd: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum TicketAction {
    /// Create a work ticket and put it on the board.
    ///
    /// Create the `crew:work` issue as the agent account, check its `Gate:` line, put it on the
    /// board (Kind Work, Status Backlog, Gate) and write the signed info comment, so that
    /// `status` lists it. Default: park it in Backlog.
    New {
        /// Title of the new issue.
        #[arg(long, required_unless_present = "template", default_value = "")]
        title: String,
        /// File with the ticket text (`-` reads standard input). It needs a `Gate:` line.
        #[arg(long, required_unless_present = "template", default_value = "")]
        body_file: String,
        /// Print the body template (the lines of a ticket body) and stop. It reads no config and
        /// calls no board.
        #[arg(long, conflicts_with_all = ["assign", "continue_pr", "backlog"])]
        template: bool,
        /// Repo of the issue (default: the main repo of the initiative).
        #[arg(long)]
        repo: Option<String>,
        /// Park the ticket in Backlog (the default).
        #[arg(long, conflicts_with = "assign")]
        backlog: bool,
        /// Assign it to this agent at once (the checks of `assign` run before anything is created).
        #[arg(long)]
        assign: Option<String>,
        /// Continue the OPEN PR of a Done or Dropped ticket (a PR URL), or the open PR that the
        /// reassign notice of a ticket in Backlog or Ready names: `done` then accepts its branch
        /// for this ticket. The status of that ticket is the one of its signed log, not the board.
        /// See spec/tickets#a-follow-up-ticket-continues-an-open-pr.
        #[arg(long = "continue-pr")]
        continue_pr: Option<String>,
        /// A ticket whose Gate is CI only: write the Gate line `Gate: ci`. The headless `tick`
        /// merges a ticket only when its signed Gate is CI only (`ci`); this flag writes it.
        /// Leave the `Gate:` line out of the body (a body with another Gate is refused).
        #[arg(long, conflicts_with = "template")]
        gate_ci: bool,
        /// A path that the change of this ticket must not touch: a path glob as in
        /// `protected_paths` (`tests/**`, `scripts/ci-*.sh`, `golden/`). Repeat the flag for more
        /// paths. Each one becomes a `Guard:` line of the body, and the assignment signs them.
        /// `done`, a verify pass and `merge` then refuse a PR that changes such a file
        /// (`guarded-path-changed`); no flag overrides that. Use it for the test, the fixture or
        /// the check script of a ticket that says "make this pass".
        #[arg(long, value_name = "GLOB", conflicts_with = "template")]
        guard: Vec<String>,
        /// The ticket during whose work this work was found: `12`, `#12` or `<owner>/<repo>#12`
        /// (default repo: the repo of the new ticket). It becomes the body line
        /// `Found during: #12`, and the first assignment signs it. `retro` counts it.
        #[arg(
            long,
            value_name = "TICKET",
            conflicts_with_all = ["template", "repairs"]
        )]
        found_during: Option<String>,
        /// The ticket whose change this ticket repairs (for example a merged ticket that turned
        /// out wrong): `12`, `#12` or `<owner>/<repo>#12`. It becomes the body line
        /// `Repairs: #12`, and the first assignment signs it. `retro` counts it.
        #[arg(long, value_name = "TICKET", conflicts_with = "template")]
        repairs: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Put an existing issue on the board.
    ///
    /// Put an existing issue (label `crew:work`, a `Gate:` line) on the board in the same way.
    /// A ticket that is on the board already keeps its Status.
    Adopt {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Assign it to this agent after it is on the board.
        #[arg(long)]
        assign: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Move the open part to a new ticket.
    ///
    /// Move the open part of an In Progress ticket to a new ticket for the same agent, so that
    /// the finished part can merge. Links both ways; one signed info note on the old ticket.
    /// A second identical split changes nothing. Refused if AUTHORITY.md has
    /// `coordinator_may_split_tickets: false`.
    Split {
        /// The ticket: an issue number, or `<owner>/<repo>#<n>`.
        issue: String,
        /// Title of the new ticket.
        #[arg(long)]
        title: String,
        /// File with the text of the new ticket (`-` reads standard input). The `Gate:` line of
        /// the old ticket is copied unless the file has its own.
        #[arg(long)]
        body_file: String,
        #[command(flatten)]
        sel: Sel,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProfileAction {
    /// Change the declared profile.
    ///
    /// Change the declared profile. The agent changes its own; the owner or a maintainer uses
    /// `--agent <name>` with their own token. Every change is recorded in the registry issue.
    Set {
        /// Add a capability tag (`[a-z0-9-]`, for example x86-builds). Repeatable.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Remove a capability tag. Repeatable.
        #[arg(long = "untag")]
        untags: Vec<String>,
        /// The model or cost tier, written like a tag (low, mid, high sort cheapest first).
        #[arg(long, conflicts_with = "clear_tier")]
        tier: Option<String>,
        /// Remove the tier.
        #[arg(long)]
        clear_tier: bool,
        /// File with the background text (`-` reads standard input). An empty file clears it.
        #[arg(long)]
        about_file: Option<String>,
        /// Owner only: the agent whose profile is changed.
        #[arg(long)]
        agent: Option<String>,
        #[command(flatten)]
        sel: Sel,
    },
    /// Show the profile, the detected facts and the recent changes.
    Show {
        /// The agent to show (default: this agent).
        #[arg(long)]
        agent: Option<String>,
        /// Print the profile as JSON.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        sel: Sel,
    },
}

impl Command {
    /// The command name as typed.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Crew(c) => c.name(),
            Command::Dev(c) => c.name(),
            Command::Plan(c) => c.name(),
            Command::Review(c) => c.name(),
            Command::Watch(c) => c.name(),
            Command::Host(c) => c.name(),
        }
    }

    /// `watch` and `poll` use the exit codes in their own way (spec/cli#exit-codes).
    pub fn family(&self) -> Family {
        match self {
            // `mine` uses exit 1 for "nothing", like `poll` (spec/cli#exit-codes)
            Command::Watch(
                WatchCmd::Watch { .. }
                | WatchCmd::Monitor { .. }
                | WatchCmd::Poll { .. }
                | WatchCmd::Mine { .. },
            ) => Family::Watch,
            // `retro` uses exit 1 for "no ticket in the period"
            Command::Review(ReviewCmd::Retro { .. }) => Family::Watch,
            Command::Host(HostCmd::Lock { .. }) => Family::Lock,
            Command::Host(HostCmd::Wake { .. }) => Family::Wake,
            Command::Host(HostCmd::Repeat(_)) => Family::Repeat,
            _ => Family::Other,
        }
    }
}
