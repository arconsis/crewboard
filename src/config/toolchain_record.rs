//! The toolchain record of an agent dir: the command list of the board file that the operator
//! of this host confirmed (spec/agents#confirmed-command-list).
//!
//! `<config-dir>/<initiative>.toolchain.json`, beside the agent config. `confirmed` is the list
//! that `start` may run. `pending` is the list of the last refused `start` (rule
//! `toolchain-changed`): `crewboard agent trust-toolchain` makes it the confirmed one. A file
//! that is not there or that does not parse is no record: the caller then compares with the
//! local copy of the board config.

use super::dir::ConfigDir;
use super::io;
use crate::error::{CbError, CbResult};
use crate::fsutil;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The record. Each entry is one line of the command list (`toolchain::command_lines`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainRecord {
    /// The list that the operator confirmed, or that the first use recorded. `None`: no record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<Vec<String>>,
    /// The list of the last refused `start`, which waits for the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Vec<String>>,
    /// The list that `pending` was compared with when there was no confirmed list: the list of
    /// the local copy of the board config. The confirm command shows it as the old list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_against: Option<Vec<String>>,
}

impl ConfigDir {
    pub fn toolchain_record_path(&self, initiative: &str) -> PathBuf {
        self.0.join(format!("{initiative}.toolchain.json"))
    }

    /// The record of `initiative`. No file, or a file that does not parse: the empty record.
    pub fn load_toolchain_record(&self, initiative: &str) -> ToolchainRecord {
        std::fs::read_to_string(self.toolchain_record_path(initiative))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Write the record (atomic, the mode of the old file, else 600).
    pub fn save_toolchain_record(&self, initiative: &str, r: &ToolchainRecord) -> CbResult<()> {
        let text = serde_json::to_string_pretty(r).map_err(|e| CbError::config(e.to_string()))?;
        fsutil::write_atomic_private(
            &self.toolchain_record_path(initiative),
            format!("{text}\n").as_bytes(),
        )
        .map_err(io("write the toolchain record"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_round_trips_and_a_lost_or_damaged_file_is_no_record() {
        let tmp = tempfile::tempdir().unwrap();
        let cd = ConfigDir(tmp.path().to_path_buf());
        assert_eq!(cd.load_toolchain_record("demo"), ToolchainRecord::default());
        let r = ToolchainRecord {
            confirmed: Some(vec!["smoke_cmd: make test".into()]),
            pending: Some(vec![]),
            pending_against: Some(vec!["smoke_cmd: old".into()]),
        };
        cd.save_toolchain_record("demo", &r).unwrap();
        assert_eq!(cd.load_toolchain_record("demo"), r);
        // an empty confirmed list is a record: it is not the same as no record
        let empty = ToolchainRecord {
            confirmed: Some(vec![]),
            ..ToolchainRecord::default()
        };
        cd.save_toolchain_record("demo", &empty).unwrap();
        assert_eq!(cd.load_toolchain_record("demo"), empty);
        // another initiative of the same dir has its own file
        assert_eq!(
            cd.load_toolchain_record("other"),
            ToolchainRecord::default()
        );
        std::fs::write(cd.toolchain_record_path("demo"), "{ not json").unwrap();
        assert_eq!(cd.load_toolchain_record("demo"), ToolchainRecord::default());
    }
}
