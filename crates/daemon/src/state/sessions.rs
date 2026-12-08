//! `sessions.state`: every session and its terminals as a
//! restart, a crash or a reboot finds them, bounded in size, older formats
//! included.

mod v10_sessions;
mod v11_sessions;
mod v14_sessions;
mod v6;
mod v7;
mod v8;

use super::{read_state, write_atomic};
use crate::version::STATE_FORMAT;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The Yori sessions: what a restart, a crash or a reboot
/// needs to bring each one back as it was. Members aren't kept: they are
/// connections.
pub fn sessions_file(home: &Path) -> PathBuf {
    home.join("state").join("sessions.state")
}

/// Every session, in the order they were started.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionsFile {
    pub sessions: Vec<SessionRecord>,
}

/// One session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    /// Its id: opaque, the same across restarts.
    pub id: u64,
    /// Its name, set once from its folder.
    pub name: String,
    /// Its terminals (format 7), in start order: those
    /// listed (running, unreachable or exited) and the kept ones not listed
    /// now (lost, or their holder isn't answering yet), which come back.
    pub terminals: Vec<TerminalEntry>,
}

/// One terminal of a session, as the sessions file keeps it. Its place
/// (id, number, name) is also in its record in `terminals.state` while its
/// program runs: none of it ever changes, so the two never disagree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalEntry {
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
    /// Its command, as listings show it.
    pub command: String,
    /// Kept: if its program is gone without ending by
    /// itself, it comes back as a fresh login shell in `folder`.
    pub keep: bool,
    /// Its last known folder: the one its program last reported (OSC 7),
    /// else the one it started in.
    pub folder: Option<String>,
    /// How it ended, if it has: it stays listed until removed.
    pub ended: Option<ExitedEntry>,
    /// Written before its program starts (format 8), and not yet written
    /// again since it did: a start that may never have happened. A daemon
    /// starting never brings a pending one back as a shell (a start that
    /// was refused, or never finished, isn't a kept terminal); one a holder
    /// has is adopted as any other.
    pub pending: bool,
    /// Who started it (format 9): a key, or this machine's own
    /// socket. `None` for terminals from builds before M4.
    pub started_by: Option<crate::grant::Starter>,
    /// The name its starter was known by here then (format 11): what its
    /// listing calls them. `None` from builds before.
    pub started_name: Option<String>,
    /// The terminal it is a helper of, by id (format 13):
    /// it ends with that one's program unless `outlive`.
    pub parent: Option<u64>,
    pub outlive: bool,
    /// The agent's conversation its program runs (format 15): written before
    /// its start, so a daemon that adopts it knows it even when the start it
    /// was written for was overtaken by a planned restart. Kept while its
    /// program runs.
    pub conversation: Option<yori_proto::Conversation>,
}

/// An exited terminal, still listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitedEntry {
    /// Its exit code, if it had one.
    pub code: Option<u32>,
    /// When it exited among the machine's exited terminals: the first to
    /// have exited is the first to go past a session's limit.
    pub order: u64,
    pub cols: u16,
    pub rows: u16,
    /// Whether its screen was approximate.
    pub approximate: bool,
}

/// The longest command or folder the sessions file keeps, in bytes: a
/// longer one is cut on a character boundary and marked ([`capped`]).
pub const MAX_STRING: usize = 4096;

/// What marks a string the sessions file cut short.
pub(super) const CUT: &str = "…";

/// `s` as the sessions file keeps it: whole if it is at most
/// [`MAX_STRING`] bytes, otherwise cut on a character boundary to fit with
/// [`CUT`] after it.
pub fn capped(s: &str) -> String {
    if s.len() <= MAX_STRING {
        return s.to_string();
    }
    let mut end = MAX_STRING - CUT.len();
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT}", &s[..end])
}

/// The largest `sessions.state` a daemon reads.
pub const MAX_SESSIONS_FILE: u64 = 64 << 20;

/// The largest `sessions.state` a daemon writes: half of what it reads,
/// so a file written is always read back.
pub const MAX_SESSIONS_WRITTEN: usize = (MAX_SESSIONS_FILE / 2) as usize;

impl SessionsFile {
    /// Within `max` bytes once encoded (normally [`MAX_SESSIONS_WRITTEN`]):
    /// commands and folders capped ([`capped`]); then, if it is still too
    /// big, the exited terminals that exited first are left out, then
    /// running terminals that aren't kept (their holders' records place
    /// them). Kept terminals are never left out: if they alone don't fit,
    /// it is an error and nothing should be written. Returns how many
    /// terminals were left out.
    pub fn bound(&mut self, max: usize) -> Result<usize> {
        for t in self.sessions.iter_mut().flat_map(|s| &mut s.terminals) {
            t.command = capped(&t.command);
            t.folder = t.folder.as_deref().map(capped);
        }
        let mut size = postcard::to_stdvec(self).context("encoding the sessions")?.len();
        if size <= max {
            return Ok(0);
        }
        // Who goes first: exited by exit order, then running ones not kept.
        let mut out: Vec<(u8, u64, u64)> = self
            .sessions
            .iter()
            .flat_map(|s| &s.terminals)
            .filter_map(|t| match (&t.ended, t.keep) {
                (Some(e), _) => Some((0, e.order, t.id)),
                (None, false) => Some((1, 0, t.id)),
                (None, true) => None,
            })
            .collect();
        out.sort();
        let mut dropped = std::collections::BTreeSet::new();
        for (_, _, id) in out {
            if size <= max {
                break;
            }
            let entry = self.sessions.iter().flat_map(|s| &s.terminals).find(|t| t.id == id);
            size = size.saturating_sub(entry.map_or(0, |e| postcard::to_stdvec(e).map_or(0, |b| b.len())));
            dropped.insert(id);
        }
        for s in &mut self.sessions {
            s.terminals.retain(|t| !dropped.contains(&t.id));
        }
        let size = postcard::to_stdvec(self).context("encoding the sessions")?.len();
        if size > max {
            bail!(
                "the sessions take {size} bytes, more than the {max} a sessions file may, even with only their kept terminals"
            );
        }
        Ok(dropped.len())
    }
}

/// Save the sessions. Never makes the `state` folder (the daemon makes it
/// when it starts): a late write after its home is gone writes nothing.
pub fn save_sessions(home: &Path, sessions: &SessionsFile) -> Result<()> {
    let mut bytes = STATE_FORMAT.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(sessions).context("encoding the sessions")?);
    write_atomic(&sessions_file(home), &bytes)
}

/// Read the sessions: `Ok(None)` if a newer build wrote them in a format
/// this one can't read (they are left as they are, and not written), and
/// none when there is no file. Formats 5 and 6 (no terminals), 7 (no
/// `pending`), 8 (no `started_by`), 9 and 10 (no `started_name`), 11 and
/// 12 (no `parent`) and 13 and 14 (no `conversation`) are migrated forward;
/// no build wrote this file before format 5.
pub fn load_sessions(home: &Path) -> Result<Option<SessionsFile>> {
    let path = sessions_file(home);
    let Some((format, rest)) = read_state(&path, MAX_SESSIONS_FILE)? else { return Ok(Some(SessionsFile::default())) };
    if format > STATE_FORMAT {
        return Ok(None);
    }
    let sessions = match format {
        ..=4 => bail!("{} is in state format {format}, which no build wrote it in", path.display()),
        5 | 6 => postcard::from_bytes::<v6::SessionsFile>(&rest).map(SessionsFile::from),
        7 => postcard::from_bytes::<v7::SessionsFile>(&rest).map(SessionsFile::from),
        8 => postcard::from_bytes::<v8::SessionsFile>(&rest).map(SessionsFile::from),
        9 | 10 => postcard::from_bytes::<v10_sessions::SessionsFile>(&rest).map(SessionsFile::from),
        11 | 12 => postcard::from_bytes::<v11_sessions::SessionsFile>(&rest).map(SessionsFile::from),
        13 | 14 => postcard::from_bytes::<v14_sessions::SessionsFile>(&rest).map(SessionsFile::from),
        _ => postcard::from_bytes(&rest),
    };
    Ok(Some(sessions.with_context(|| format!("decoding {}", path.display()))?))
}
