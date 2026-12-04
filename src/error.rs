//! One error type for the commands, mapped to the exit codes of spec/cli#exit-codes.
//!
//! Every layer returns it. `main.rs` prints it and turns it into the exit code (see `exit.rs`).

use crate::base::ids::{self, RuleId};
use crate::base::{BackendError, Refusal};
use crate::exit::Exit;
use crate::protocol::ProtocolError;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CbError {
    /// A rule said no (exit 2).
    Refused(Refusal),
    /// GitHub or network (exit 3).
    Network(BackendError),
    /// Configuration, key or credential problem (exit 4).
    Config(String),
    /// A bad command line that the argument parser does not catch: a bad issue argument, a bad
    /// value or combination of options (exit 64). The fix is a corrected command.
    Usage(String),
}

impl CbError {
    pub fn config(m: impl Into<String>) -> Self {
        CbError::Config(m.into())
    }

    pub fn usage(m: impl Into<String>) -> Self {
        CbError::Usage(m.into())
    }

    pub fn refused(rule: RuleId, m: impl Into<String>) -> Self {
        CbError::Refused(Refusal::new(rule, m))
    }

    pub fn exit(&self) -> Exit {
        match self {
            CbError::Refused(_) | CbError::Network(BackendError::Refused(_)) => Exit::Refused,
            CbError::Network(BackendError::Auth(_) | BackendError::InsufficientScopes { .. }) => {
                Exit::Config
            }
            CbError::Network(_) => Exit::Network,
            CbError::Config(_) => Exit::Config,
            CbError::Usage(_) => Exit::Usage,
        }
    }
}

impl fmt::Display for CbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CbError::Refused(r) => write!(f, "{r}"),
            CbError::Network(e) => write!(f, "{e}"),
            CbError::Config(m) => write!(f, "configuration error: {m}"),
            CbError::Usage(m) => write!(f, "usage error: {m}"),
        }
    }
}

impl std::error::Error for CbError {}

impl From<Refusal> for CbError {
    fn from(r: Refusal) -> Self {
        CbError::Refused(r)
    }
}

impl From<BackendError> for CbError {
    fn from(e: BackendError) -> Self {
        match e {
            // a write that the client refused before it sent it is a refusal, not a network error
            BackendError::Refused(r) => CbError::Refused(r),
            e => CbError::Network(e),
        }
    }
}

/// The rule id of a protocol failure.
fn protocol_rule(e: &ProtocolError) -> RuleId {
    match e {
        ProtocolError::Malformed(_) => ids::MALFORMED_MESSAGE,
        ProtocolError::VisibleLineMismatch => ids::VISIBLE_LINE_MISMATCH,
        ProtocolError::BadSignature(_) => ids::BAD_SIGNATURE,
        ProtocolError::BadKey(_) => ids::BAD_KEY,
        ProtocolError::BodyTooLong(_) => ids::BODY_TOO_LONG,
    }
}

impl From<ProtocolError> for CbError {
    fn from(e: ProtocolError) -> Self {
        match e {
            ProtocolError::BadKey(m) => CbError::Config(format!("bad key: {m}")),
            other => CbError::Refused(Refusal::new(protocol_rule(&other), other.to_string())),
        }
    }
}

pub type CbResult<T> = Result<T, CbError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_distinct_exit_codes() {
        assert_eq!(
            CbError::refused(crate::base::ids::FIELD_WRONG_WRITER, "m").exit(),
            Exit::Refused
        );
        assert_eq!(
            CbError::Network(BackendError::Network("x".into())).exit(),
            Exit::Network
        );
        assert_eq!(
            CbError::Network(BackendError::GraphQl("x".into())).exit(),
            Exit::Network
        );
        assert_eq!(
            CbError::Network(BackendError::Auth("x".into())).exit(),
            Exit::Config
        );
        assert_eq!(
            CbError::Network(BackendError::InsufficientScopes {
                needed: vec!["read:project".into()],
                granted: vec![],
                other: vec![],
            })
            .exit(),
            Exit::Config
        );
        assert_eq!(CbError::config("x").exit(), Exit::Config);
        assert_eq!(CbError::usage("x").exit(), Exit::Usage);
        assert_eq!(CbError::usage("x").to_string(), "usage error: x");
        // None of the error paths may yield the "no events" code.
        for e in [
            CbError::refused(crate::base::ids::FIELD_WRONG_WRITER, "m"),
            CbError::Network(BackendError::Network("x".into())),
            CbError::config("x"),
        ] {
            assert_ne!(e.exit(), Exit::NoEvents);
        }
    }

    #[test]
    fn protocol_errors_map_by_kind() {
        let e: CbError = ProtocolError::BadKey("x".into()).into();
        assert_eq!(e.exit(), Exit::Config);
        let e: CbError = ProtocolError::BodyTooLong(70_000).into();
        assert_eq!(e.exit(), Exit::Refused);
    }

    #[test]
    fn each_protocol_error_names_its_rule_id() {
        for (e, rule) in [
            (ProtocolError::Malformed("x".into()), "malformed-message"),
            (ProtocolError::VisibleLineMismatch, "visible-line-mismatch"),
            (ProtocolError::BadSignature("x".into()), "bad-signature"),
            (ProtocolError::BadKey("x".into()), "bad-key"),
            (ProtocolError::BodyTooLong(70_000), "body-too-long"),
        ] {
            assert_eq!(protocol_rule(&e), rule, "{e:?}");
        }
        let CbError::Refused(r) = CbError::from(ProtocolError::BodyTooLong(70_000)) else {
            panic!("a body that is too long is refused");
        };
        assert_eq!(r.rule, "body-too-long");
    }
}
