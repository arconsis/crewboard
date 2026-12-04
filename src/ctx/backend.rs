//! The client of a command and the order its token came from (spec/identity#author-and-signature).
//!
//! An agent command takes the token of its env file, else `GH_TOKEN` / `GITHUB_TOKEN`, else
//! `gh auth token` ([`Backend::agent`]). An owner command takes the token of `--env-file`, else
//! the owner's own `gh auth token`, and never `GH_TOKEN` / `GITHUB_TOKEN` ([`Backend::owner`]).
//! These two functions are the only way to make a [`Backend`], and a [`Ctx`](super::Ctx) loads
//! only from a [`Backend`]: so every context has a client that one of the two orders made.

use crate::agent_env::{AgentEnv, OwnerSource};
use crate::error::{CbError, CbResult};
use crate::github::{Client, Token, resolve_owner_token, resolve_token};
use std::fmt;

/// The order that gave the token of a [`Backend`]. It records the source only; no check reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRole {
    /// The order of an agent command ([`Backend::agent`]).
    Agent,
    /// The order of an owner command ([`Backend::owner`]), with its source. In an agent dir
    /// without `--env-file` ([`OwnerSource::AgentDir`]) that is the order of an agent command.
    Owner(OwnerSource),
}

/// The client of a command and its `TokenRole`. The fields are private: only
/// [`Backend::agent`] and [`Backend::owner`] make one.
pub struct Backend {
    client: Client,
    role: TokenRole,
}

impl fmt::Debug for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Backend").field("role", &self.role).finish()
    }
}

impl Backend {
    /// The client of an agent command: the token of the env file of the agent, else
    /// `GH_TOKEN` / `GITHUB_TOKEN`, else `gh auth token`. An env file that did not load and an
    /// agent dir without `agent.env` stop it first.
    pub fn agent() -> CbResult<Backend> {
        Ok(Backend {
            client: Client::new(agent_token()?)?,
            role: TokenRole::Agent,
        })
    }

    /// The client of an owner command: the token of `--env-file`, else the owner's own
    /// `gh auth token`; `GH_TOKEN` and `GITHUB_TOKEN` are ignored, and one note on stderr names a
    /// token variable that was set. In an agent dir without `--env-file` the order of an agent
    /// command stays ([`Backend::agent`]): there the login of `gh` is the owner's, and an agent
    /// must not reach it through crewboard. The caller checks the login against the maintainer
    /// group (`require_maintainer`).
    pub fn owner() -> CbResult<Backend> {
        if let Some(e) = crate::agent_env::failure() {
            return Err(e.clone());
        }
        let file_token = crate::agent_env::current().and_then(AgentEnv::explicit_token);
        let source = crate::agent_env::owner_source();
        let token = owner_token(source, file_token, agent_token, |t| {
            Ok(resolve_owner_token(t)?)
        })?;
        Ok(Backend {
            client: Client::new(token)?,
            role: TokenRole::Owner(source),
        })
    }

    /// The client.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The order that gave the token.
    pub fn role(&self) -> TokenRole {
        self.role
    }

    /// The client alone, for a caller that keeps no context.
    pub fn into_client(self) -> Client {
        self.client
    }

    /// The client and the role, for the context that keeps both.
    pub(super) fn into_parts(self) -> (Client, TokenRole) {
        (self.client, self.role)
    }
}

/// The token of an agent command. The only call of [`resolve_token`], the only reader of
/// `GH_TOKEN` / `GITHUB_TOKEN` for a client.
fn agent_token() -> CbResult<Token> {
    // a env file that did not load stops every command that talks to GitHub
    if let Some(e) = crate::agent_env::failure() {
        return Err(e.clone());
    }
    // an agent dir without agent.env must not fall back to the login of gh (the owner)
    if let Some(r) = crate::agent_env::check_token_source() {
        return Err(CbError::Refused(r));
    }
    let file_token = crate::agent_env::current().and_then(AgentEnv::token);
    Ok(resolve_token(file_token)?)
}

/// The token of an owner command from `source`. Only [`OwnerSource::AgentDir`] takes the order
/// of an agent command (`agent`); the two other sources take `own` (the token of `--env-file`,
/// else the own `gh` login). Apart from the reads, so a test shows which path each source takes.
fn owner_token(
    source: OwnerSource,
    file_token: Option<&str>,
    agent: impl FnOnce() -> CbResult<Token>,
    own: impl FnOnce(Option<&str>) -> CbResult<Token>,
) -> CbResult<Token> {
    match source {
        OwnerSource::AgentDir => agent(),
        OwnerSource::GhLogin => {
            note_ignored_token_vars();
            own(file_token)
        }
        OwnerSource::EnvFile => own(file_token),
    }
}

/// The note of [`Backend::owner`], once per process (`approve a b` builds two clients).
fn note_ignored_token_vars() {
    static NOTED: std::sync::Once = std::sync::Once::new();
    NOTED.call_once(|| {
        if let Some(n) = crate::agent_env::owner_note(&crate::agent_env::caller_token_vars()) {
            eprintln!("{n}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The source of an owner command and whether the order of an agent command ran (the only
    /// path that reads `GH_TOKEN` / `GITHUB_TOKEN`) or the own path, with the file token it got.
    fn path_of(source: OwnerSource, file_token: Option<&str>) -> (bool, Option<Option<String>>) {
        let agent_ran = Cell::new(false);
        let own_got = Cell::new(None);
        owner_token(
            source,
            file_token,
            || {
                agent_ran.set(true);
                Ok(Token::new("agent-order"))
            },
            |t| {
                own_got.set(Some(t.map(str::to_string)));
                Ok(Token::new("own"))
            },
        )
        .unwrap();
        (agent_ran.get(), own_got.take())
    }

    #[test]
    fn an_owner_command_in_a_plain_dir_never_takes_the_token_variables() {
        // a plain dir: the own gh login, never the order that reads GH_TOKEN / GITHUB_TOKEN
        assert_eq!(path_of(OwnerSource::GhLogin, None), (false, Some(None)));
        // --env-file: its token, never the variables either
        assert_eq!(
            path_of(OwnerSource::EnvFile, Some("file")),
            (false, Some(Some("file".into())))
        );
        // an agent dir without --env-file keeps the order of an agent command
        assert_eq!(path_of(OwnerSource::AgentDir, None), (true, None));
    }

    #[test]
    fn an_error_of_the_own_path_is_not_replaced_by_the_agent_order() {
        let agent_ran = Cell::new(false);
        let got = owner_token(
            OwnerSource::GhLogin,
            None,
            || {
                agent_ran.set(true);
                Ok(Token::new("agent-order"))
            },
            |_| Err(CbError::config("no gh login")),
        );
        assert!(got.is_err());
        assert!(!agent_ran.get());
    }

    #[test]
    fn the_debug_text_of_a_backend_shows_the_role_only() {
        let b = Backend {
            client: Client::new(Token::new("secret-token-text")).unwrap(),
            role: TokenRole::Owner(OwnerSource::GhLogin),
        };
        let text = format!("{b:?}");
        assert_eq!(text, "Backend { role: Owner(GhLogin) }");
    }
}
