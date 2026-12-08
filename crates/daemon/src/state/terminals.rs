//! `terminals.state`: every running terminal's record, kept up to date as
//! terminals start and end, older formats migrated.

mod v11_terminals;
mod v13_terminals;
mod v2;
mod v3;
mod v4;

use super::sessions::SessionRecord;
use super::{read_state, write_atomic};
use crate::version::STATE_FORMAT;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The running terminals' records: what a daemon needs to know about a
/// terminal even after a restart, once its holder may be gone.
pub fn terminals_file(home: &Path) -> PathBuf {
    home.join("state").join("terminals.state")
}

/// Every running terminal's record, kept up to date as terminals start
/// and end, so it survives a daemon crash as well as a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminals {
    pub records: Vec<TerminalRecord>,
}

/// One running terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    /// The file name of its holder's socket in `YORI_HOME/holders/`
    /// (`None` for a holder with no socket).
    pub socket: Option<String>,
    /// Its holder's instance id and its id there.
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    /// The token in its environment: if
    /// its holder dies, the daemon ends every process still carrying it.
    pub token: String,
    /// Its program's Unix session (the one it leads; format 3): if its holder
    /// dies, the daemon ends every process still in it too. Not a Yori session.
    pub program_session: Option<crate::holder::sweep::Session>,
    /// Its own cgroup's directory, if it had one (format 3): if its
    /// holder dies, the daemon kills everything in it (`cgroup.kill`).
    pub cgroup: Option<String>,
    /// The Yori session it belongs to (its id, the session itself in
    /// `sessions.state`), and its number and name there (format 5): a restart
    /// puts it back in that session. `None` for a terminal of a build from
    /// before sessions.
    pub session: Option<InSession>,
    /// The highest of its agent's turns each person has **seen** (format
    /// 12), written as one of them says so: a restart or a
    /// crash keeps them. Never anyone no longer trusted here.
    pub seen: Vec<(Seer, u64)>,
    /// The turns its agent had counted when `seen` was last written (format
    /// 12): after a crash, which keeps no status records, its turns count
    /// on from here, so a turn seen before isn't counted again.
    pub turns: u64,
    /// The agent's conversation its program runs (format 14): a restart keeps
    /// it with the terminal, and the record goes when its program ends.
    pub conversation: Option<yori_proto::Conversation>,
}

/// Who has seen a terminal's agent's turns: a person as D26
/// counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Seer {
    /// This machine's owners: its own socket and every device it trusts.
    Owners,
    /// A member, by their key.
    Key([u8; 32]),
}

/// Where a terminal belongs, and what it is called: none of it ever changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InSession {
    /// The session's id, as `sessions.state` has it.
    pub session: u64,
    /// The terminal's own opaque id.
    pub id: u64,
    /// The terminal's number in the session.
    pub number: u32,
    /// The name the terminal was given when it started, if any.
    pub name: Option<String>,
}

/// The largest `terminals.state` a daemon reads.
pub const MAX_TERMINALS_FILE: u64 = 64 << 20;

/// Save the terminals' records.
pub fn save_terminals(home: &Path, terminals: &Terminals) -> Result<()> {
    let mut bytes = STATE_FORMAT.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(terminals).context("encoding the terminals' records")?);
    write_atomic(&terminals_file(home), &bytes)
}

/// Read the terminals' records: `Ok(None)` if a newer build wrote them in a
/// format this one can't read (they are left as they are, and not written).
/// With them, the sessions a format 4 file held in its records, which
/// format 5 keeps in `sessions.state` (none from any other format).
pub fn load_terminals(home: &Path) -> Result<Option<(Terminals, Vec<SessionRecord>)>> {
    let path = terminals_file(home);
    let Some((format, rest)) = read_state(&path, MAX_TERMINALS_FILE)? else {
        return Ok(Some((Terminals::default(), Vec::new())));
    };
    if format > STATE_FORMAT {
        return Ok(None);
    }
    // Older formats are migrated forward here.
    let loaded = match format {
        ..=2 => postcard::from_bytes::<v2::Terminals>(&rest).map(|t| (Terminals::from(t), Vec::new())),
        3 => postcard::from_bytes::<v3::Terminals>(&rest).map(|t| (Terminals::from(t), Vec::new())),
        4 => postcard::from_bytes::<v4::Terminals>(&rest).map(v4::migrate),
        // Formats 5 to 11 are the same file, without what was seen.
        5..=11 => postcard::from_bytes::<v11_terminals::Terminals>(&rest).map(|t| (Terminals::from(t), Vec::new())),
        // Formats 12 and 13: without each record's conversation.
        12 | 13 => postcard::from_bytes::<v13_terminals::Terminals>(&rest).map(|t| (Terminals::from(t), Vec::new())),
        _ => postcard::from_bytes(&rest).map(|t| (t, Vec::new())),
    };
    Ok(Some(loaded.with_context(|| format!("decoding {}", path.display()))?))
}
