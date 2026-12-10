//! The checks record of an agent dir: the checks list of AUTHORITY.md that the operator of this
//! host confirmed (spec/agents#confirmed-checks-list).
//!
//! `<config-dir>/<initiative>.checks.json`, beside the agent config and the toolchain record.
//! `confirmed` is the list that a run of a check may use. `pending` is the list of the last
//! refused run (rule `checks-changed`): `crewboard agent trust-checks` makes it the confirmed
//! one. A file that is not there or that does not parse is no record.

use super::dir::ConfigDir;
use super::io;
use crate::error::{CbError, CbResult};
use crate::fsutil;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The record. Each entry is one line of the checks list (`ops::checks_gate::lines_of`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksRecord {
    /// The list that the operator confirmed, or that the first use recorded. `None`: no record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<Vec<String>>,
    /// The list of the last refused run, which waits for the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Vec<String>>,
    /// The list that `pending` was compared with: the confirmed list of that time. The confirm
    /// command shows it as the old list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_against: Option<Vec<String>>,
}

impl ConfigDir {
    pub fn checks_record_path(&self, initiative: &str) -> PathBuf {
        self.0.join(format!("{initiative}.checks.json"))
    }

    /// The record of `initiative`. No file, or a file that does not parse: the empty record.
    pub fn load_checks_record(&self, initiative: &str) -> ChecksRecord {
        std::fs::read_to_string(self.checks_record_path(initiative))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Write the record (atomic, the mode of the old file, else 600).
    pub fn save_checks_record(&self, initiative: &str, r: &ChecksRecord) -> CbResult<()> {
        let text = serde_json::to_string_pretty(r).map_err(|e| CbError::config(e.to_string()))?;
        fsutil::write_atomic_private(
            &self.checks_record_path(initiative),
            format!("{text}\n").as_bytes(),
        )
        .map_err(io("write the checks record"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_round_trips_and_a_lost_or_damaged_file_is_no_record() {
        let tmp = tempfile::tempdir().unwrap();
        let cd = ConfigDir(tmp.path().to_path_buf());
        assert_eq!(cd.load_checks_record("demo"), ChecksRecord::default());
        let r = ChecksRecord {
            confirmed: Some(vec!["checks app: make test".into()]),
            pending: Some(vec![]),
            pending_against: Some(vec!["checks app: make test".into()]),
        };
        cd.save_checks_record("demo", &r).unwrap();
        assert_eq!(cd.load_checks_record("demo"), r);
        // the file is private, and it is not the file of the toolchain record
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(cd.checks_record_path("demo"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_ne!(
            cd.checks_record_path("demo"),
            cd.toolchain_record_path("demo")
        );
        // an empty confirmed list is a record: it is not the same as no record
        let empty = ChecksRecord {
            confirmed: Some(vec![]),
            ..ChecksRecord::default()
        };
        cd.save_checks_record("demo", &empty).unwrap();
        assert_eq!(cd.load_checks_record("demo"), empty);
        // another initiative of the same dir has its own file
        assert_eq!(cd.load_checks_record("other"), ChecksRecord::default());
        std::fs::write(cd.checks_record_path("demo"), "{ not json").unwrap();
        assert_eq!(cd.load_checks_record("demo"), ChecksRecord::default());
    }
}
