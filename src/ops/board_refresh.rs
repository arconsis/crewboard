//! Refresh the agent's copy of the board config from the default branch.
//!
//! `start` (and so `resume`) reads `.crewboard.toml` from the default branch of the main repo
//! once. A change is written to the agent config and named in one line. A change of an
//! identity key (see [`crate::config::BoardConfig::identity_changes`]) is refused with rule
//! `board-identity-changed`: a moved board is a deliberate re-join. A failed read keeps the
//! copy, prints one note and never stops `start`. `status` reads the file once and says when
//! the copy differs.
//!
//! The command list of the file is judged here too, before the copy changes and before any of
//! its commands runs (spec/agents#confirmed-command-list): a list that the operator of the host
//! did not confirm is refused with rule `toolchain-changed`, and the copy stays as it is.

use super::AgentCtx;
use super::join::{FetchedBoard, fetch_board_file};
use crate::base::ids;
use crate::config::{BoardConfig, INITIATIVE_FILE};
use crate::error::{CbError, CbResult};

/// What `start` learned from the default branch.
pub struct Refresh {
    /// Lines for the output of `start` (empty when nothing changed).
    pub text: String,
    /// The file as read, for the toolchain check; `None` when it could not be read.
    pub fresh: Option<BoardConfig>,
}

/// The note for a read that failed. The copy stays in force.
pub fn read_note(repo: &str, e: &CbError) -> String {
    format!(
        "note: cannot read {INITIATIVE_FILE} from {repo} ({e}); the local copy of the board config stays in force\n"
    )
}

/// The user id of a first pin of the root owner: the fresh file adds `owner_id` to a copy
/// without one, and changes no other identity key (`ident`: the identity changes).
fn first_pin(copy: &BoardConfig, fresh: &BoardConfig, ident: &[String]) -> Option<u64> {
    (copy.owner_id.is_none() && ident == ["owner_id"])
        .then_some(fresh.owner_id)
        .flatten()
}

/// Judge a first pin (`pin`) against the user id that the login `owner_login` has now
/// (`now`). The agent follows the pin only when the id is the one of the account that the board
/// knows as its root owner today: the same trust by login that `init` uses for the first pin.
/// Any other id is refused with `board-identity-changed`.
fn judge_first_pin(owner_login: &str, pin: u64, now: Option<u64>) -> CbResult<()> {
    if now == Some(pin) {
        return Ok(());
    }
    let has = now.map_or_else(
        || "GitHub names no account with a user id for it".to_string(),
        |id| format!("that account has the user id {id}"),
    );
    Err(CbError::refused(
        ids::BOARD_IDENTITY_CHANGED,
        format!(
            "{INITIATIVE_FILE} pins the root owner to the user id {pin}, but the root owner of this agent is the login {owner_login}, and {has}; an agent never follows a pin to another account. The local copy stays as it is. If the change is right, join again"
        ),
    ))
}

/// Compare a fetched file with the copy and write the change. Pure apart from the file write
/// and, for a first pin of the root owner, one read of the user id of `owner_login`
/// (`user_id_of`).
///
/// The order is fixed: the identity check, then the minimum version
/// (spec/board#minimum-version), then `gate`, which judges the command list of the file
/// ([`toolchain_gate`]; its text comes first), then the write.
///
/// - A binary below the `min_version` of the file judges and records no command list. It writes
///   only the new minimum into the copy, so every later command is judged by it
///   (`ctx::agent_min_version`), and refuses with `version-too-old`. The rest of the copy stays:
///   it is the witness of the command list for the first `start` of the updated binary.
/// - A refused command list writes nothing. This binary meets the minimum of the file, so the
///   minimum of the copy refuses no command that the new one would pass, and the next `start`
///   reads the file and checks the version again.
pub fn apply(
    ac: &AgentCtx,
    repo: &str,
    f: &FetchedBoard,
    user_id_of: &dyn Fn(&str) -> CbResult<Option<u64>>,
    gate: &dyn Fn() -> CbResult<String>,
) -> CbResult<String> {
    let copy = &ac.agent.board;
    if &f.cfg == copy {
        f.cfg.require_version()?;
        return gate();
    }
    let mut ident = copy.identity_changes(&f.cfg);
    let mut pinned = String::new();
    if let Some(pin) = first_pin(copy, &f.cfg, &ident) {
        judge_first_pin(&copy.owner_login, pin, user_id_of(&copy.owner_login)?)?;
        ident.clear();
        pinned = format!(
            "the root owner {} is pinned by the user id {pin} from now on\n",
            copy.owner_login
        );
    }
    if !ident.is_empty() {
        return Err(CbError::refused(
            ids::BOARD_IDENTITY_CHANGED,
            format!(
                "{INITIATIVE_FILE} in {repo}@{} changes {}; an agent never follows a moved board. The local copy stays as it is. If the change is right, join again: crewboard join --repo {repo}",
                f.short_sha(),
                ident.join(", ")
            ),
        ));
    }
    if let Err(too_old) = f.cfg.require_version() {
        if f.cfg.min_version != copy.min_version {
            ac.ctx
                .cd
                .set_board_min_version(&ac.ctx.cfg.initiative, f.cfg.min_version.as_deref())?;
        }
        return Err(too_old);
    }
    let first_use = gate()?;
    let keys = copy.changed_keys(&f.cfg);
    ac.ctx
        .cd
        .update_board(&ac.ctx.cfg.initiative, &f.cfg, &f.sha)?;
    Ok(format!(
        "{first_use}board config updated from {repo}@{}: {}\n{pinned}",
        f.short_sha(),
        keys.join(", ")
    ))
}

/// The command list that this `start` runs (the file as read, else the copy), judged against
/// the list that the operator confirmed. Without a record the copy is the witness of the list
/// before.
fn toolchain_gate(ac: &AgentCtx, fresh: Option<&BoardConfig>) -> CbResult<String> {
    let copy = &ac.ctx.cfg;
    super::toolchain_gate::gate(
        &ac.ctx.cd,
        &copy.initiative,
        Some(&crate::toolchain::lines_of(copy)),
        &crate::toolchain::lines_in_force(fresh, copy),
    )
}

/// The refresh of `start`: one read of the file.
pub fn refresh(ac: &AgentCtx) -> CbResult<Refresh> {
    let repo = ac.ctx.main_repo();
    match fetch_board_file(ac.ctx.client(), repo) {
        Ok(f) => Ok(Refresh {
            text: apply(
                ac,
                repo,
                &f,
                &|login| super::join::user_id_of(ac.ctx.client(), login),
                &|| toolchain_gate(ac, Some(&f.cfg)),
            )?,
            fresh: Some(f.cfg),
        }),
        Err(e) => Ok(Refresh {
            text: format!("{}{}", read_note(repo, &e), toolchain_gate(ac, None)?),
            fresh: None,
        }),
    }
}

/// The line of `status` when the copy differs from the default branch; `Err` carries the note
/// of a failed read. One read. The stored blob SHA is the shortcut: the same SHA means the
/// same file.
pub fn differs(ac: &AgentCtx) -> Result<Option<String>, String> {
    let repo = ac.ctx.main_repo();
    let f = fetch_board_file(ac.ctx.client(), repo).map_err(|e| read_note(repo, &e))?;
    if ac.agent.board_sha.as_deref() == Some(f.sha.as_str()) || f.cfg == ac.agent.board {
        return Ok(None);
    }
    Ok(Some(format!(
        "board config differs from {repo} default branch; run crewboard resume ({})",
        ac.agent.board.changed_keys(&f.cfg).join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_first_pin_of_the_account_of_the_owner_login_is_followed() {
        let none = crate::registry::tests::crew_cfg(None);
        let mut pin = none.clone();
        pin.owner_id = Some(7);
        let mut other = pin.clone();
        other.owner_id = Some(8);
        let ident = |a: &BoardConfig, b: &BoardConfig| a.identity_changes(b);
        assert_eq!(first_pin(&none, &pin, &ident(&none, &pin)), Some(7));
        // a changed or a removed pin is no first pin
        assert_eq!(first_pin(&pin, &other, &ident(&pin, &other)), None);
        assert_eq!(first_pin(&pin, &none, &ident(&pin, &none)), None);
        // a first pin together with another identity change is no first pin
        let mut moved = pin.clone();
        moved.registry_issue += 1;
        assert_eq!(first_pin(&none, &moved, &ident(&none, &moved)), None);
        // the id must be the one of the account that has the owner login now
        assert!(judge_first_pin("o", 7, Some(7)).is_ok());
        for now in [Some(8), None] {
            let Err(CbError::Refused(r)) = judge_first_pin("o", 7, now) else {
                panic!("{now:?}: a pin to another account is refused");
            };
            assert_eq!(r.rule, ids::BOARD_IDENTITY_CHANGED);
        }
    }
}
