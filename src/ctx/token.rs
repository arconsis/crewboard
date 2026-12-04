//! The token checks of the commands: who the token is, and whether this agent or owner command
//! may run with it (spec/identity#identity-modes).

use crate::agent_env::OwnerSource;
use crate::backend::identity::Identity;
use crate::base::ids;
use crate::config::BoardConfig;
use crate::error::{CbError, CbResult};
use crate::github::Client;

/// The decision of the pinned user id of the root owner (`owner_id`) for a token with the login
/// `viewer` and the user id `viewer_id`. `None`: the board pins no id, or the token is neither
/// the pinned id nor the login of the root owner; the caller decides by its own rule. Else the
/// id decides: `Ok` for the pinned id (also under a new login); `owner-id-unreadable` when GitHub
/// names no id; `owner-id-mismatch` for another account that has the login of the root owner
/// (a renamed or deleted root account whose login somebody took). Pure.
pub fn judge_root_id(
    viewer: &str,
    viewer_id: Option<u64>,
    group: &crate::config::Group,
) -> Option<CbResult<()>> {
    let root = group.root_id()?;
    match viewer_id {
        Some(id) if id == root => Some(Ok(())),
        None => Some(Err(CbError::refused(
            ids::OWNER_ID_UNREADABLE,
            format!(
                "the board pins the user id {root} of the root owner (owner_id), and GitHub gave no user id for the token of {viewer}; crewboard cannot tell it is the root owner. Use a personal token of the root owner (`gh auth login`)"
            ),
        ))),
        Some(id) if group.is_root(viewer) => Some(Err(CbError::refused(
            ids::OWNER_ID_MISMATCH,
            format!(
                "the token is {viewer} with the user id {id}, but the board pins the user id {root} for the root owner {}. Another account has this login now (the root account was renamed or deleted): it gets no power of the root owner. If the root account was renamed, log in with it; owner_login is only the name for display",
                group.root()
            ),
        ))),
        Some(_) => None,
    }
}

/// Owner commands (init, approve, audit, move, `pause|resume|stop --agent`, `stop --force` of the
/// owner, `agent profile set --agent`) need the token of the board owner `owner`. `source` says
/// where the token came from, so the fix names the right place. `action` completes "only the
/// board owner X ACTION". Pure.
pub fn judge_owner(viewer: &str, owner: &str, source: OwnerSource, action: &str) -> CbResult<()> {
    if crate::base::Login::of(viewer).is(owner) {
        return Ok(());
    }
    let why = match source {
        OwnerSource::EnvFile => format!(
            "the token of --env-file is {viewer}, the board owner is {owner}. Pass the env file of {owner}, or leave out --env-file to use your own gh login"
        ),
        OwnerSource::GhLogin => format!(
            "it runs with your own gh login; `gh auth status` shows {viewer}, the board owner is {owner}. Log in as {owner} (`gh auth login`), or pass --env-file with a token of {owner}"
        ),
        OwnerSource::AgentDir => {
            let dir = crate::agent_env::config_dir()
                .map(|d| format!(" {}", d.display()))
                .unwrap_or_default();
            format!(
                "the config dir{dir} is the dir of an agent, so it runs with the token of the agent, {viewer}; the board owner is {owner}. Run it in your own terminal with your own config dir (without the CREWBOARD_CONFIG_DIR of an agent): there it uses your own gh login"
            )
        }
    };
    Err(CbError::refused(
        ids::OWNER_COMMAND_NOT_OWNER,
        format!("only the board owner {owner} {action}. This is an owner command: {why}"),
    ))
}

/// The identity mode of a board (spec/identity#identity-modes): who the agents act as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityMode {
    /// `insecure_one_account = true`: the one-person trial. The agents use the owner's token.
    Trial,
    /// `crew_login`: a crew with a shared agent account; a contributor may use an own account.
    SharedAccount,
    /// Neither key: a crew where each agent acts as its own account.
    OwnAccounts,
}

impl IdentityMode {
    pub fn of(cfg: &BoardConfig) -> Self {
        if cfg.insecure_one_account {
            IdentityMode::Trial
        } else if cfg.crew_login.is_some() {
            IdentityMode::SharedAccount
        } else {
            IdentityMode::OwnAccounts
        }
    }

    /// The one-person trial: nothing separates owner from agent.
    pub fn is_trial(self) -> bool {
        self == IdentityMode::Trial
    }
}

/// Agent commands. In the one-person trial (`insecure_one_account`) any token passes. On a crew
/// board (with or without `crew_login`) the token of a maintainer is refused
/// (`agent-uses-owner-token`): the root owner's, and the token of every login that the root owner
/// ever added in the registry issue, as far as `cfg` knows the group
/// (spec/security-details#maintainers). Any other account passes here. Which account an agent
/// must use, the registry decides: the approval binds the account that wrote the join, and
/// `start` checks the token against it ([`judge_agent_account`]).
pub fn judge_agent(viewer: &str, cfg: &BoardConfig) -> CbResult<()> {
    let group = cfg.maintainers();
    if cfg.insecure_one_account || !group.named(viewer) {
        return Ok(());
    }
    let who = match &cfg.crew_login {
        Some(crew) => format!("the shared agent account {crew} or their own account"),
        None => "their own account (the board names no crew_login)".to_string(),
    };
    let message = if group.is_root(viewer) {
        format!(
            "this token is the owner {viewer}; agents of initiative {} act as {who}. Load the agent's token (`crewboard agent with-env --env-file ...`), never the owner's. Only the owner can make a one-person trial (`insecure_one_account = true`, `crewboard init --insecure-one-account`)",
            cfg.initiative
        )
    } else {
        format!(
            "this token is {viewer}, a maintainer of the board (added in the registry issue); agents of initiative {} act as {who}. Load the agent's token (`crewboard agent with-env --env-file ...`), never the token of a maintainer",
            cfg.initiative
        )
    };
    Err(CbError::refused(ids::AGENT_USES_OWNER_TOKEN, message))
}

/// The token of an agent against the account that the registry bound to it: the login of its
/// join (the owner's approval binds it). `bound` is that login. A token of another account
/// would post messages that the crew drops, so `start` refuses it (`agent-token-not-crew`).
pub fn judge_agent_account(viewer: &str, name: &str, bound: &str) -> CbResult<()> {
    if crate::base::Login::of(viewer).is(bound) {
        return Ok(());
    }
    Err(CbError::refused(
        ids::AGENT_TOKEN_NOT_CREW,
        format!(
            "this token is {viewer}; the registry binds {name} to the account {bound} (the account that wrote its join). Load the token of {bound}, or join again with this account under another agent name"
        ),
    ))
}

/// A maintainer command (spec/security-details#maintainers): the token must be the root owner's,
/// or the token of a person of `group` with the pinned user id whose stretch covers `now`. A
/// board where the root owner never added anybody gets the refusal of [`judge_owner`], word for
/// word; else the refusal also names the group. Pure.
pub fn judge_maintainer(
    viewer: &str,
    viewer_id: Option<u64>,
    group: &crate::config::Group,
    now: i64,
    source: OwnerSource,
    action: &str,
) -> CbResult<()> {
    if group.counts_at(viewer, viewer_id, now) {
        return Ok(());
    }
    if let Some(Err(e)) = judge_root_id(viewer, viewer_id, group) {
        return Err(e);
    }
    let refused = judge_owner(viewer, group.root(), source, action);
    if !group.has_others() {
        return refused;
    }
    match refused {
        Err(CbError::Refused(mut r)) => {
            r.message.push_str(&format!(
                ". A maintainer that the root owner added in the registry issue may run it too; {viewer} is not one now (`crewboard maintainer list`)"
            ));
            Err(CbError::Refused(r))
        }
        other => other,
    }
}

/// `judge_maintainer` for an owner command, after its context read the registry
/// ([`super::load_world`] keeps the group in the board config): one read, one decision. The login
/// and the user id come from the token (cached per client).
pub fn require_maintainer(ctx: &super::Ctx, action: &str) -> CbResult<()> {
    judge_maintainer(
        &ctx.client().me()?,
        ctx.client().my_id()?,
        &ctx.cfg.maintainers(),
        crate::clock::now_epoch(),
        crate::agent_env::owner_source(),
        action,
    )
}

/// The commands that change the group (`crewboard maintainer add|remove`) need the token of the
/// root owner: refused with `maintainer-needs-root-owner` for any other token. The pinned user
/// id decides when the board has one (`judge_root_id`), else the login of the token.
pub fn require_root_owner(client: &Client, cfg: &BoardConfig, action: &str) -> CbResult<()> {
    let viewer = client.me()?;
    if let Some(decided) = judge_root_id(&viewer, client.my_id()?, &cfg.maintainers()) {
        return decided;
    }
    if cfg.owner_id.is_none() && crate::base::Login::of(&viewer).is(&cfg.owner_login) {
        return Ok(());
    }
    Err(CbError::refused(
        ids::MAINTAINER_NEEDS_ROOT_OWNER,
        format!(
            "only the root owner {} {action}; this token is {viewer}. Run it with the gh login of {} or --env-file with a token of {}",
            cfg.owner_login, cfg.owner_login, cfg.owner_login
        ),
    ))
}

/// [`judge_agent`] with the login read from the token (cached per client), and the user id of the
/// token: a maintainer that renamed the account keeps the pinned id and is refused too. It reads
/// `GET /user` on every crew board; the trial reads nothing.
pub fn require_agent(client: &Client, cfg: &BoardConfig) -> CbResult<()> {
    if cfg.insecure_one_account {
        return Ok(());
    }
    let viewer = client.me()?;
    judge_agent_token(&viewer, client.my_id()?, cfg)
}

/// The token of an agent by its login ([`judge_agent`]) and then by its user id
/// (`judge_agent_id`): the one check of [`require_agent`] and of `doctor --setup`. Pure.
pub fn judge_agent_token(viewer: &str, id: Option<u64>, cfg: &BoardConfig) -> CbResult<()> {
    judge_agent(viewer, cfg)?;
    judge_agent_id(viewer, id, cfg)
}

/// The user id of an agent token against the pinned ids of the group: a maintainer that renamed
/// the account keeps the id. On a board with maintainers a token without a user id is refused
/// too (fail closed). Pure.
pub fn judge_agent_id(viewer: &str, id: Option<u64>, cfg: &BoardConfig) -> CbResult<()> {
    let group = cfg.maintainers();
    if cfg.insecure_one_account || (!group.has_others() && group.root_id().is_none()) {
        return Ok(());
    }
    let why = match id {
        Some(id) if group.root_id() == Some(id) => {
            format!("this token is {viewer}, the pinned user id {id} of the root owner (owner_id)")
        }
        Some(id) if group.named_id(id) => format!(
            "this token is {viewer}, the user id {id} of a maintainer of the board (added in the registry issue under another login)"
        ),
        Some(_) => return Ok(()),
        None => format!(
            "GitHub gave no user id for the token of {viewer}, so crewboard cannot tell it from a maintainer of the board"
        ),
    };
    Err(CbError::refused(
        ids::AGENT_USES_OWNER_TOKEN,
        format!(
            "{why}; agents of initiative {} may not act as a maintainer. Load the agent's token (`crewboard agent with-env --env-file ...`), never the token of a maintainer",
            cfg.initiative
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinned_root_owner_is_known_by_the_user_id_of_the_token() {
        let mut cfg = board(None);
        cfg.owner_id = Some(7);
        let group = cfg.maintainers();
        let rule = |r: Option<CbResult<()>>| match r {
            Some(Err(CbError::Refused(r))) => r.rule.as_str().to_string(),
            other => format!("{other:?}"),
        };
        assert!(matches!(
            judge_root_id("owner-login", Some(7), &group),
            Some(Ok(()))
        ));
        assert!(matches!(
            judge_root_id("renamed-login", Some(7), &group),
            Some(Ok(()))
        ));
        assert_eq!(
            rule(judge_root_id("owner-login", Some(8), &group)),
            "owner-id-mismatch"
        );
        assert_eq!(
            rule(judge_root_id("owner-login", None, &group)),
            "owner-id-unreadable"
        );
        assert_eq!(
            rule(judge_root_id("mallory", None, &group)),
            "owner-id-unreadable"
        );
        // another login with another id: the caller's own rule refuses it
        assert!(judge_root_id("mallory", Some(9), &group).is_none());
        // no pin: no decision here
        assert!(judge_root_id("owner-login", Some(8), &board(None).maintainers()).is_none());
        // an owner command of a maintainer-only kind
        let gh = OwnerSource::GhLogin;
        assert!(judge_maintainer("renamed-login", Some(7), &group, 1, gh, "may approve").is_ok());
        let e = judge_maintainer("owner-login", Some(8), &group, 1, gh, "may approve").unwrap_err();
        assert!(e.to_string().contains("owner-id-mismatch"), "{e}");
        // an agent token with the pinned id of the root owner is refused, also renamed
        let e = judge_agent_id("renamed-login", Some(7), &cfg).unwrap_err();
        assert!(e.to_string().contains("agent-uses-owner-token"), "{e}");
        assert!(judge_agent_id("crew-bot", Some(9), &cfg).is_ok());
        // fail closed: a token without a user id on a board with a pin
        assert!(judge_agent_id("crew-bot", None, &cfg).is_err());
    }

    fn board(crew: Option<&str>) -> BoardConfig {
        let mut c = BoardConfig::parse(
            "initiative=\"demo\"\nproject_owner=\"owner-login\"\nproject_number=1\nrepos=[\"owner-login/app\"]\nowner_login=\"owner-login\"\nregistry_issue=2\n",
        )
        .unwrap();
        c.crew_login = crew.map(str::to_string);
        c
    }

    fn trial() -> BoardConfig {
        let mut c = board(None);
        c.insecure_one_account = true;
        c
    }

    fn rule_of(r: CbResult<()>) -> Option<&'static str> {
        match r {
            Err(CbError::Refused(r)) => Some(r.rule.as_str()),
            _ => None,
        }
    }

    #[test]
    fn the_three_identity_modes() {
        assert_eq!(IdentityMode::of(&trial()), IdentityMode::Trial);
        assert_eq!(
            IdentityMode::of(&board(Some("crew-bot"))),
            IdentityMode::SharedAccount
        );
        assert_eq!(IdentityMode::of(&board(None)), IdentityMode::OwnAccounts);
        assert!(IdentityMode::of(&trial()).is_trial());
        assert!(!IdentityMode::of(&board(None)).is_trial());
    }

    #[test]
    fn the_owner_token_is_refused_on_both_crew_modes_and_passes_in_the_trial() {
        for b in [board(Some("crew-bot")), board(None)] {
            for viewer in ["owner-login", "Owner-Login"] {
                assert_eq!(
                    rule_of(judge_agent(viewer, &b)),
                    Some("agent-uses-owner-token"),
                    "{viewer} on {:?}",
                    b.crew_login
                );
            }
        }
        let CbError::Refused(r) = judge_agent("owner-login", &board(None)).unwrap_err() else {
            panic!()
        };
        assert!(
            r.message.contains("their own account") && r.message.contains("--insecure-one-account"),
            "{}",
            r.message
        );
        // control: the trial lets every token pass, the owner's too
        for v in ["owner-login", "someone"] {
            assert!(judge_agent(v, &trial()).is_ok(), "{v}");
        }
    }

    #[test]
    fn on_a_crew_board_the_crew_token_and_a_contributor_token_pass() {
        for b in [board(Some("crew-bot")), board(None)] {
            for v in ["crew-bot", "Crew-bot", "contributor-a"] {
                assert!(judge_agent(v, &b).is_ok(), "{v}");
            }
        }
    }

    #[test]
    fn the_token_must_be_the_account_that_the_registry_bound() {
        assert!(judge_agent_account("contributor-a", "claude@a", "contributor-a").is_ok());
        assert!(judge_agent_account("Contributor-A", "claude@a", "contributor-a").is_ok());
        let e = judge_agent_account("crew-bot", "claude@a", "contributor-a");
        assert_eq!(rule_of(e), Some("agent-token-not-crew"));
        let CbError::Refused(r) =
            judge_agent_account("x", "claude@a", "contributor-a").unwrap_err()
        else {
            panic!()
        };
        assert!(
            r.message.contains("the account contributor-a"),
            "{}",
            r.message
        );
    }

    #[test]
    fn owner_commands_need_the_owner_login_in_every_mode() {
        let gh = OwnerSource::GhLogin;
        for b in [board(None), board(Some("crew-bot")), trial()] {
            let o = &b.owner_login;
            assert!(judge_owner("owner-login", o, gh, "may approve").is_ok());
            assert!(judge_owner("Owner-Login", o, gh, "may approve").is_ok());
            for v in ["crew-bot", "mallory"] {
                assert_eq!(
                    rule_of(judge_owner(v, o, gh, "may approve")),
                    Some(ids::OWNER_COMMAND_NOT_OWNER.as_str())
                );
            }
        }
    }

    const T: i64 = 1_800_000_000;

    /// `b` after a registry read in which the root owner added `maint-a` (id 501) at `T` and
    /// added and removed `maint-old` (id 502).
    fn listed(b: BoardConfig) -> BoardConfig {
        let mut l = crate::config::MaintainerList::default();
        l.add("maint-a", 501, T, None).unwrap();
        l.add("maint-old", 502, T, None).unwrap();
        l.remove("maint-old", 502, T + 100).unwrap();
        b.maintainer_list.set(l);
        b
    }

    #[test]
    fn the_token_of_any_login_ever_added_is_refused_for_agents() {
        let b = listed(board(None));
        for v in ["maint-a", "MAINT-A", "maint-old", "owner-login"] {
            assert_eq!(
                rule_of(judge_agent(v, &b)),
                Some("agent-uses-owner-token"),
                "{v}"
            );
        }
        let CbError::Refused(r) = judge_agent("maint-a", &b).unwrap_err() else {
            panic!()
        };
        assert!(
            r.message.contains("a maintainer of the board"),
            "{}",
            r.message
        );
        // control: a contributor passes, and the trial lets every token pass
        assert!(judge_agent("dev-a", &b).is_ok());
        let mut t = b.clone();
        t.insecure_one_account = true;
        assert!(judge_agent("maint-a", &t).is_ok());
        // control: before the registry read the group is the root owner alone
        assert!(judge_agent("maint-a", &board(None)).is_ok());
    }

    #[test]
    fn a_renamed_maintainer_and_a_token_without_a_user_id_are_refused_for_agents() {
        let b = listed(board(None));
        for (id, want) in [
            (Some(501), "the user id 501 of a maintainer"),
            (Some(502), "the user id 502 of a maintainer"),
            (None, "GitHub gave no user id"),
        ] {
            let CbError::Refused(r) = judge_agent_id("new-login", id, &b).unwrap_err() else {
                panic!()
            };
            assert_eq!(r.rule.as_str(), "agent-uses-owner-token");
            assert!(r.message.contains(want), "{}", r.message);
        }
        // control: another id passes; without maintainers a missing id passes as before
        assert!(judge_agent_id("dev-a", Some(9), &b).is_ok());
        assert!(judge_agent_id("dev-a", None, &board(None)).is_ok());
        let mut t = b.clone();
        t.insecure_one_account = true;
        assert!(judge_agent_id("dev-a", None, &t).is_ok());
    }

    #[test]
    fn the_agent_token_check_is_the_login_and_then_the_user_id() {
        let b = listed(board(None));
        let rule = |r: CbResult<()>| match r {
            Err(CbError::Refused(r)) => r.rule.as_str().to_string(),
            other => format!("{other:?}"),
        };
        // by login: a maintainer, whatever the id
        assert_eq!(
            rule(judge_agent_token("maint-a", Some(9), &b)),
            "agent-uses-owner-token"
        );
        // by id: a renamed maintainer, a renamed root owner, a token without a user id
        assert_eq!(
            rule(judge_agent_token("new-login", Some(501), &b)),
            "agent-uses-owner-token"
        );
        let mut pinned = board(None);
        pinned.owner_id = Some(7);
        assert_eq!(
            rule(judge_agent_token("renamed-login", Some(7), &pinned)),
            "agent-uses-owner-token"
        );
        assert_eq!(
            rule(judge_agent_token("dev-a", None, &b)),
            "agent-uses-owner-token"
        );
        // control: an agent account passes; the trial passes anything
        assert!(judge_agent_token("dev-a", Some(9), &b).is_ok());
        let mut t = b.clone();
        t.insecure_one_account = true;
        assert!(judge_agent_token("maint-a", None, &t).is_ok());
    }

    #[test]
    fn a_maintainer_command_takes_a_person_inside_its_stretch_with_the_pinned_id() {
        let gh = OwnerSource::GhLogin;
        let b = listed(board(None));
        let g = b.maintainers();
        let ok = |v: &str, id: Option<u64>, now: i64| {
            judge_maintainer(v, id, &g, now, gh, "may approve").is_ok()
        };
        assert!(ok("owner-login", None, T));
        assert!(ok("Maint-A", Some(501), T + 1));
        assert!(ok("maint-old", Some(502), T + 99));
        assert!(!ok("maint-old", Some(502), T + 100), "removed");
        assert!(
            !ok("maint-a", Some(999), T + 1),
            "another person with the login"
        );
        assert!(!ok("maint-a", Some(501), T - 1), "before the add");
        let CbError::Refused(r) =
            judge_maintainer("mallory", None, &g, T, gh, "may approve").unwrap_err()
        else {
            panic!()
        };
        assert_eq!(r.rule, ids::OWNER_COMMAND_NOT_OWNER.as_str());
        assert!(
            r.message.contains("mallory is not one now"),
            "{}",
            r.message
        );
        // without a person ever added the refusal is the one of judge_owner, word for word
        let old = judge_owner("mallory", "owner-login", gh, "may approve").unwrap_err();
        let new = judge_maintainer(
            "mallory",
            None,
            &board(None).maintainers(),
            T,
            gh,
            "may approve",
        )
        .unwrap_err();
        assert_eq!(new.to_string(), old.to_string());
    }

    #[test]
    fn the_owner_refusal_names_the_gh_login_or_the_env_file() {
        let CbError::Refused(r) = judge_owner(
            "crew-bot",
            "owner-login",
            OwnerSource::GhLogin,
            "may approve",
        )
        .unwrap_err() else {
            panic!()
        };
        assert!(
            r.message
                .contains("only the board owner owner-login may approve")
                && r.message.contains("This is an owner command")
                && r.message.contains("`gh auth status` shows crew-bot")
                && r.message.contains("--env-file"),
            "{}",
            r.message
        );
        let CbError::Refused(r) = judge_owner(
            "crew-bot",
            "owner-login",
            OwnerSource::EnvFile,
            "may approve",
        )
        .unwrap_err() else {
            panic!()
        };
        assert!(
            r.message.contains("the token of --env-file is crew-bot")
                && !r.message.contains("gh auth status"),
            "{}",
            r.message
        );
        let CbError::Refused(r) = judge_owner(
            "crew-bot",
            "owner-login",
            OwnerSource::AgentDir,
            "may approve",
        )
        .unwrap_err() else {
            panic!()
        };
        assert!(
            r.message.contains("is the dir of an agent")
                && r.message.contains("the token of the agent, crew-bot")
                && r.message.contains("own config dir"),
            "{}",
            r.message
        );
    }
}
