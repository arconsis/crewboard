//! Command implementations. Each file is one command (or a small family).
//!
//! `cli.rs` dispatches here. An operation reads facts (board, comments), asks the pure rules,
//! and only then writes. The shared contexts and the token checks live in `crate::ctx`.

pub mod acted;
pub mod agent;
pub(crate) mod agent_row;
pub(crate) mod agents;
pub(crate) mod approve;
pub(crate) mod audit;
pub(crate) mod behind;
pub(crate) mod board_refresh;
pub(crate) mod checks_gate;
pub(crate) mod crew_token;
pub(crate) mod digest;
pub(crate) mod doctor;
pub(crate) mod duties;
pub(crate) mod force_stop;
pub mod init;
pub(crate) mod init_ci;
pub(crate) mod init_identity;
pub(crate) mod init_rule;
pub(crate) mod join;
pub(crate) mod late;
pub(crate) mod lifecycle;
pub mod lock_cmd;
pub(crate) mod log_check;
pub(crate) mod maintainer;
pub(crate) mod mine;
pub(crate) mod mine_digest;
pub(crate) mod monitor;
pub(crate) mod needs_owner_sync;
pub(crate) mod own_notes;
pub(crate) mod owner_move;
pub(crate) mod pr_state;
pub(crate) mod profile;
pub(crate) mod prune;
pub(crate) mod queue;
pub(crate) mod readiness;
pub(crate) mod registry_move;
mod registry_post;
pub mod repeat_cmd;
pub(crate) mod repo_migration;
pub(crate) mod report_status;
pub(crate) mod restart;
pub(crate) mod retro;
pub(crate) mod review_wait;
pub(crate) mod say;
pub mod selftest;
pub(crate) mod skill_cmd;
pub(crate) mod start;
pub mod status;
pub(crate) mod tickets;
pub(crate) mod toolchain_gate;
pub(crate) mod unattended;
pub mod update_cmd;
pub(crate) mod version_fact;
pub(crate) mod watch;

use crate::base::TicketRef;
use crate::config::{BoardConfig, INITIATIVE_FILE, split_repo};
use crate::error::{CbError, CbResult};

// The contexts live in `crate::ctx` (below the commands); the commands keep the short paths.
pub use crate::ctx::{
    AgentCtx, Backend, Ctx, Global, IdentityMode, World, judge_agent, judge_agent_account,
    judge_agent_token, judge_owner, load_world, new_client, new_owner_client, require_agent,
    require_maintainer, require_root_owner,
};

/// The context of a reader of the board, as `status` opens it: a joined agent reads with its own
/// config and token, anyone else (the owner) with the board config of the config dir and the
/// token of the caller. No role is asked for.
pub(crate) fn open_reader(g: &Global) -> CbResult<Ctx> {
    match AgentCtx::load(g) {
        Ok(ac) => Ok(ac.ctx),
        Err(_) => Ctx::load(Backend::agent()?, resolve_board_config(g)?, g.dir()?),
    }
}

/// Find the board config for a command that is not an agent command (owner approve):
/// `--initiative-file`, else the agent config or board config in the config dir, else
/// `./.crewboard.toml`. A binary below `min_version` of that config gets one warning line and
/// goes on (spec/board#minimum-version): the owner can still see and repair the crew.
pub fn resolve_board_config(g: &Global) -> CbResult<BoardConfig> {
    let cfg = find_board_config(g)?;
    if let Some(what) = cfg.too_old() {
        eprintln!(
            "warning: {what}. Fix: {}",
            crate::config::version::TOO_OLD_FIX
        );
    }
    Ok(cfg)
}

fn find_board_config(g: &Global) -> CbResult<BoardConfig> {
    if let Some(p) = &g.initiative_file {
        let t = std::fs::read_to_string(p)
            .map_err(|e| CbError::config(format!("{}: {e}", p.display())))?;
        return BoardConfig::parse(&t);
    }
    let cd = g.dir()?;
    if let Some(i) = &g.initiative {
        if let Ok(a) = cd.load_agent(i) {
            return Ok(a.board);
        }
        if let Ok(t) = std::fs::read_to_string(cd.board_config_path(i)) {
            return BoardConfig::parse(&t);
        }
    } else if let Ok(a) = cd.load_agent_auto(None) {
        return Ok(a.board);
    } else if let [one] = cd.board_initiatives().as_slice()
        && let Ok(t) = std::fs::read_to_string(cd.board_config_path(one))
    {
        return BoardConfig::parse(&t);
    }
    let local = std::path::Path::new(INITIATIVE_FILE);
    if let Ok(t) = std::fs::read_to_string(local) {
        return BoardConfig::parse(&t);
    }
    Err(CbError::config(format!(
        "no board config: run in a checkout that has {INITIATIVE_FILE}, or pass --initiative <name> with a config in {}; on a fresh host the owner runs `crewboard init` first (--initiative-file <path> also works)",
        cd.0.display()
    )))
}

/// `12` (main repo) or `owner/repo#12`. `repos` are the repos of the config, the main repo
/// first. A repo of the config in another case of the name gets the spelling of the config
/// (spec/messages#repo-names), so a command signs and looks up under one spelling. Another repo
/// stays as written; the repo check of the command refuses it.
pub fn parse_issue_arg(s: &str, repos: &[String]) -> CbResult<TicketRef> {
    let main_repo = repos.first().map_or("", String::as_str);
    if let Some((repo, n)) = s.split_once('#') {
        split_repo(repo).map_err(|_| CbError::usage(format!("'{repo}' is not owner/repo")))?;
        let n: u64 = n
            .parse()
            .map_err(|_| CbError::usage(format!("bad issue number in '{s}'")))?;
        let spelled = repos
            .iter()
            .find(|r| crate::base::same_repo(r, repo))
            .map_or(repo, String::as_str);
        return Ok(TicketRef::new(spelled, n));
    }
    let n: u64 = s
        .parse()
        .map_err(|_| CbError::usage(format!("'{s}' is not an issue number or owner/repo#n")))?;
    Ok(TicketRef::new(main_repo, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_args() {
        let repos = ["a/b".to_string(), "Acme/Widgets".to_string()];
        let repo_of = |s: &str| parse_issue_arg(s, &repos).unwrap().repo;
        assert_eq!(parse_issue_arg("12", &repos).unwrap().key(), "a/b#12");
        assert_eq!(repo_of("12"), "a/b");
        assert_eq!(parse_issue_arg("c/d#7", &repos).unwrap().key(), "c/d#7");
        // a repo of the config in another case gets the spelling of the config
        assert_eq!(repo_of("acme/widgets#7"), "Acme/Widgets");
        assert_eq!(repo_of("A/B#7"), "a/b");
        // another repo stays as written
        assert_eq!(repo_of("Acme/Gadgets#7"), "Acme/Gadgets");
        for bad in ["", "x", "c#7", "c/d#x", "c/d#"] {
            assert!(parse_issue_arg(bad, &repos).is_err(), "{bad}");
        }
    }
}
