//! Process exit codes (spec/cli#exit-codes).
//!
//! The code means something different for `watch` / `poll` than for every other
//! command. "No events" and "error" never share a code: a watcher that cannot see
//! events must never look like a quiet board.

/// The meaning of a code depends on the command family that returns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// `watch` and `poll`, `mine` (exit 1: the agent owns no In Progress or Ready ticket) and
    /// `retro` (exit 1: no ticket in the period).
    Watch,
    /// `lock`: its own codes (spec/host-lock): 0, 1 (free, no CI), 2, 3, 64, 75, 76, 77, or
    /// the code of the command that `run` ran (`lock::LockExit`).
    Lock,
    /// `wake`: 0, 2, 3, 4, 64, 70 (the wake command failed), 71 (the lock cannot be taken)
    /// (`wake::WakeExit`).
    Wake,
    /// `repeat`: 0 all runs green, 1 a red run, 2 the commit changed, 3 CI did not finish, 4 setup
    /// error, 64 usage.
    Repeat,
    /// Every other command.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// `watch` / `poll`: events were printed. Other commands: success.
    Ok = 0,
    /// `watch` / `poll` only: no events (timeout, or nothing new). Not an error.
    /// Other commands never return this code.
    NoEvents = 1,
    /// Refused by a rule. The message names the rule.
    Refused = 2,
    /// GitHub or network error.
    Network = 3,
    /// Configuration or key error: a real stop until a person fixes the setup.
    Config = 4,
    /// Usage error: a bad command line (an unknown option, a missing or bad argument, a bad
    /// combination of options). Fix the command and run it again. The code of BSD `sysexits.h`.
    Usage = 64,
}

impl Exit {
    pub fn code(self) -> u8 {
        self as u8
    }

    /// Whether `family` may return this code at all.
    pub fn allowed_for(self, family: Family) -> bool {
        match self {
            Exit::NoEvents => matches!(family, Family::Watch | Family::Lock | Family::Repeat),
            _ => true,
        }
    }
}

impl From<Exit> for std::process::ExitCode {
    fn from(e: Exit) -> Self {
        std::process::ExitCode::from(e.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Exit {
        const ALL: [Exit; 6] = [
            Exit::Ok,
            Exit::NoEvents,
            Exit::Refused,
            Exit::Network,
            Exit::Config,
            Exit::Usage,
        ];
    }

    #[test]
    fn codes_match_spec_table() {
        let codes: Vec<u8> = Exit::ALL.iter().map(|e| e.code()).collect();
        assert_eq!(codes, vec![0, 1, 2, 3, 4, 64]);
    }

    #[test]
    fn no_events_is_distinct_from_every_error() {
        // Must pass: watch may return 1.
        assert!(Exit::NoEvents.allowed_for(Family::Watch));
        // Must be refused: other commands never return 1.
        assert!(!Exit::NoEvents.allowed_for(Family::Other));
        for e in [Exit::Refused, Exit::Network, Exit::Config, Exit::Usage] {
            assert_ne!(e.code(), Exit::NoEvents.code());
        }
    }
}
