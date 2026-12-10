//! Configuration (spec/overview#where-things-live, spec/overview#build-and-distribution).
//!
//! - `.crewboard.toml` in the initiative's main repo: [`BoardConfig`]. No secrets.
//! - `<config-dir>/<initiative>.toml`: [`AgentConfig`], one agent per initiative per
//!   config dir (a copy of the board config plus the agent's name and item id).
//! - `<config-dir>/keys/<agent>`: the Ed25519 private key, OpenSSH format, mode 600.
//! - `<config-dir>/state/<initiative>.<agent>.json`: see `crate::state`.
//! - `<config-dir>/<initiative>.toolchain.json`: [`ToolchainRecord`], the command list of the
//!   board file that the operator of the host confirmed.
//! - `<config-dir>/<initiative>.checks.json`: [`ChecksRecord`], the checks list of AUTHORITY.md
//!   that the operator of the host confirmed.

//!
//! Split by concern: `board` (the board TOML), `agent` (the agent TOML and its atomic
//! write), `dir` (the directory layout), `init_merge` (an `init` rerun on an existing file) and
//! `keys` (the key store and file modes). Every public item is re-exported here, so callers use
//! `crate::config::<Item>`.

mod agent;
mod board;
mod checks_record;
mod dir;
mod init_merge;
mod keys;
mod maintainers;
mod registry_chain;
mod toolchain_record;
pub mod version;

pub use agent::{AgentConfig, HEADLESS_KEY, LOOP_KEYS, LoopConfig, WakeConfig};
pub use board::{
    BoardConfig, IDENTITY_KEYS, INITIATIVE_FILE, LATE_OFF, LateConfig, RequiredTool, StaleConfig,
    split_repo, valid_initiative_name,
};
pub use checks_record::ChecksRecord;
pub use dir::{ConfigDir, JOIN_FIRST};
pub use init_merge::{INIT_KEYS, merge_init_keys};
pub use keys::{load_key, load_or_create_key, public_line};
pub use maintainers::{Group, MaintainerCell, MaintainerList, Member, Standing, epoch_of};
pub use registry_chain::{Chain, ChainCell, Link, RegistryLimits};
pub use toolchain_record::ToolchainRecord;

use crate::error::CbError;

/// `skip_serializing_if` of a boolean key that is written only when it is set.
fn is_false(b: &bool) -> bool {
    !*b
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> CbError {
    move |e| CbError::config(format!("{what}: {e}"))
}
