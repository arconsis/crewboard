//! The fact `crewboard:<version>` of an agent item, kept current by its heartbeats
//! (spec/board#minimum-version). Below every command file: `say`, `watch` and `lifecycle` call it
//! after they write a heartbeat.

use crate::board::FieldValue;
use crate::capabilities::Caps;
use crate::ctx::AgentCtx;
use crate::error::CbError;
use crate::items::ItemSnapshot;
use crate::rules::fields::Field;

/// After a heartbeat: when the fact `crewboard:<version>` of the agent's own item names an older
/// binary than this one (or none, or a version that does not parse), write this one. Only that
/// token changes; the other facts stay as the last `join` or `start` wrote them. So an agent of a
/// scheduled wake, which never runs `start` again, shows the version of its host after an
/// update. A newer version on the board stays: when two binaries write heartbeats for one agent
/// (the wake on one PATH, the model on another), the newest wins and the field does not flip.
/// One write per update of the binary, none while it stays the same, none on a board without the
/// field. Returns the version it wrote. A failed write is only a warning: the heartbeat counts.
pub fn refresh(ac: &AgentCtx, item: &ItemSnapshot) -> Option<&'static str> {
    let now = crate::config::version::BINARY;
    let old = Caps::parse(item.get(Field::Capabilities).unwrap_or(""));
    let stale = match old.crewboard_version() {
        None => true,
        Some(v) => v != now && crate::config::version::is_older(v, now).unwrap_or(true),
    };
    if !stale || ac.ctx.board.has_field(Field::Capabilities).is_none() {
        return None;
    }
    let written = old
        .with_version(now)
        .compose()
        .map_err(CbError::from)
        .and_then(|composed| ac.write_own(Field::Capabilities, FieldValue::Text(&composed)));
    match written {
        Ok(()) => Some(now),
        Err(e) => {
            eprintln!(
                "crewboard: warning: the crewboard version of this agent was not written: {e}"
            );
            None
        }
    }
}
