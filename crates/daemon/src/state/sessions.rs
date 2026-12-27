//! `sessions.state`: every session and its terminals as a
//! restart, a crash or a reboot finds them, bounded in size, legacy's
//! formats included.

mod body;
mod v10_sessions;
mod v11_sessions;
mod v14_sessions;
pub(super) mod v15_sessions;
mod v6;
mod v7;
mod v8;

use super::file::{Found, LAST_LEGACY_FORMAT, Loaded, not_understood, read_file, state_kind, write_file};
use crate::file_body::file_body;
use crate::wire::yori::files::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::{Message as _, Name};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use yori_proto::keeping::{FileBody, FileKind, ItemKey, Kept, NotUnderstood};

/// The Yori sessions: what a restart, a crash or a reboot
/// needs to bring each one back as it was. Members aren't kept: they are
/// connections.
pub fn sessions_file(home: &Path) -> PathBuf {
    home.join("state").join("sessions.state")
}

/// Every session, in the order they were started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionsFile {
    pub sessions: Vec<SessionRecord>,
}

/// One session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    /// Its id: opaque, the same across restarts.
    pub id: u64,
    /// Its name, set once from its folder.
    pub name: String,
    /// Its terminals, in start order: those
    /// listed (running, unreachable or exited) and the kept ones not listed
    /// now (lost, or their holder isn't answering yet), which come back.
    pub terminals: Vec<TerminalEntry>,
}

/// One terminal of a session, as the sessions file keeps it. Its place
/// (id, number, name) is also in its record in `terminals.state` while its
/// program runs: none of it ever changes, so the two never disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalEntry {
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
    /// Its command, as listings show it.
    pub command: String,
    /// Kept: if its program is gone without ending by
    /// itself, it returns as a shell or resumed chat in `folder`.
    pub keep: bool,
    /// Its last known folder: the one its program last reported (OSC 7),
    /// else the one it started in.
    pub folder: Option<String>,
    /// How it ended, if it has: it stays listed until removed.
    pub ended: Option<ExitedEntry>,
    /// Written before its program starts, and not yet written
    /// again since it did: a start that may never have happened. A daemon
    /// starting never brings a pending one back as a shell (a start that
    /// was refused, or never finished, isn't a kept terminal); one a holder
    /// has is adopted as any other.
    pub pending: bool,
    /// Who started it: a key, or this machine's own socket; nobody named
    /// for terminals from builds before M4; or nobody this daemon can know.
    pub started_by: crate::grant::RecordedStarter,
    /// The hash of the token its program carries, if known: a daemon that
    /// lost the terminal's record takes this entry's starter for the
    /// terminal its holder lists at its address only when the token that
    /// holder says has this hash. `None` from builds before, and for a
    /// start written down before its token was made.
    pub token_hash: Option<crate::holder::sweep::TokenHash>,
    /// The name its starter was known by here then: what its
    /// listing calls them. `None` from builds before.
    pub started_name: Option<String>,
    /// The terminal it is a helper of, by id:
    /// it ends with that one's program unless `outlive`.
    pub parent: Option<u64>,
    pub outlive: bool,
    /// The agent's conversation its program runs: written before
    /// its start, so a daemon that adopts it knows it even when the start it
    /// was written for was overtaken by a planned restart. Kept while its
    /// program runs.
    pub conversation: Option<yori_proto::Conversation>,
    /// Spawned with Yori's virtual microphone environment.
    pub mic_ready: bool,
}

/// An exited terminal, still listed.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Who ended it, when a person's end did.
    pub ended_by: Option<crate::grant::Ender>,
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
        let mut size = self.encoded_len();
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
            size = size.saturating_sub(entry.map_or(0, |e| body::entry_to_wire(e).encoded_len()));
            dropped.insert(id);
        }
        for s in &mut self.sessions {
            s.terminals.retain(|t| !dropped.contains(&t.id));
        }
        let size = self.encoded_len();
        if size > max {
            bail!(
                "the sessions take {size} bytes, more than the {max} a sessions file may, even with only their kept terminals"
            );
        }
        Ok(dropped.len())
    }

    /// The bytes it takes in its file, before what a rewrite carries of
    /// the file read.
    pub(super) fn encoded_len(&self) -> usize {
        body::to_wire(self).encoded_len()
    }
}

/// What a sessions file read had that this release doesn't understand,
/// for its next write: nothing for a file this release starts.
#[derive(Debug, Clone, Default)]
pub struct SessionsKept {
    kept: Option<Kept<wire::SessionsFile>>,
    /// The ids of the terminals among them, and of the sessions they are
    /// in.
    terminals: BTreeSet<u64>,
    sessions: BTreeSet<u64>,
}

impl SessionsKept {
    fn of(kept: Kept<wire::SessionsFile>) -> SessionsKept {
        // Only a terminal's entry can't be understood: no session holds an
        // enum or a `oneof` of its own.
        let list = format!("{}.terminals", <wire::sessions_file::SessionRecord as Name>::full_name());
        let id = |key: &ItemKey| match key {
            ItemKey::Unsigned(id) => Some(*id),
            _ => None,
        };
        let entries: Vec<_> = kept.not_understood().into_iter().filter(|item| item.list == list).collect();
        let terminals = entries.iter().filter_map(|item| id(&item.key)).collect();
        let sessions = entries.iter().filter_map(|item| item.inside.first().and_then(id)).collect();
        SessionsKept { kept: Some(kept), terminals, sessions }
    }

    /// How many items of the file read this release can't understand: kept
    /// whole, written back, and never acted on.
    pub fn not_understood(&self) -> usize {
        not_understood(self.kept.as_ref())
    }

    /// The terminals whose entries this release keeps whole without
    /// understanding them, by id: a later release's, which this one never
    /// adopts, brings back or lists, and whose last screens it keeps.
    pub fn terminals_kept_whole(&self) -> &BTreeSet<u64> {
        &self.terminals
    }

    /// The sessions holding [`SessionsKept::terminals_kept_whole`], by id:
    /// each is written for as long as this release runs, even with none of
    /// its own terminals, or those entries would go with it.
    pub fn sessions_holding_kept_whole(&self) -> &BTreeSet<u64> {
        &self.sessions
    }
}

/// What a daemon found in `sessions.state` when it started.
pub type LoadedSessions = Loaded<SessionsFile, SessionsKept>;

/// Save the sessions, with what `kept` holds of the file read carried in;
/// `kept` then holds what this file does. Never makes the `state` folder
/// (the daemon makes it when it starts): a late write after its home is
/// gone writes nothing. Returns each item kept whole that one of this
/// release's at its key replaced.
pub fn save_sessions(home: &Path, sessions: &SessionsFile, kept: &mut SessionsKept) -> Result<Vec<NotUnderstood>> {
    let body = body::to_wire(sessions);
    let mut now = kept.kept.take();
    let written = write_file(&sessions_file(home), MAX_SESSIONS_FILE, sessions_body(), &mut now, &body);
    *kept = now.map_or_else(SessionsKept::default, SessionsKept::of);
    written
}

/// Read the sessions. One of a newer file major, or needing a feature this
/// release lacks, is left as it is, and not written.
pub fn load_sessions(home: &Path) -> Result<LoadedSessions> {
    let path = sessions_file(home);
    let read = |found| -> Result<LoadedSessions> {
        Ok(match found {
            Found::Legacy(format, rest) => {
                Loaded::Read { value: legacy(format, &rest)?, kept: SessionsKept::default() }
            }
            Found::Read(body, kept) => Loaded::Read { value: body::from_wire(body)?, kept: SessionsKept::of(kept) },
            Found::LeftAlone(why) => Loaded::LeftAlone(why),
        })
    };
    let found = read_file(&path, MAX_SESSIONS_FILE, sessions_body())?;
    found.map_or(Ok(Loaded::None), read).with_context(|| format!("decoding {}", path.display()))
}

/// A file in legacy's `format`, read and turned into Yori's own: formats 5
/// and 6 (no terminals), 7 (no `pending`), 8 (no `started_by`), 9 and 10
/// (no `started_name`), 11 and 12 (no `parent`) and 13 and 14 (no
/// `conversation`) are read as format 15. No build wrote this file before
/// format 5.
fn legacy(format: u32, rest: &[u8]) -> Result<SessionsFile> {
    let read = match format {
        ..OLDEST_FORMAT => bail!("it is in state format {format}, which no build wrote it in"),
        5 | 6 => postcard::from_bytes::<v6::SessionsFile>(rest).map(v15_sessions::SessionsFile::from),
        7 => postcard::from_bytes::<v7::SessionsFile>(rest).map(v15_sessions::SessionsFile::from),
        8 => postcard::from_bytes::<v8::SessionsFile>(rest).map(v15_sessions::SessionsFile::from),
        9 | 10 => postcard::from_bytes::<v10_sessions::SessionsFile>(rest).map(v15_sessions::SessionsFile::from),
        11 | 12 => postcard::from_bytes::<v11_sessions::SessionsFile>(rest).map(v15_sessions::SessionsFile::from),
        13 | 14 => postcard::from_bytes::<v14_sessions::SessionsFile>(rest).map(v15_sessions::SessionsFile::from),
        LAST_LEGACY_FORMAT => postcard::from_bytes::<v15_sessions::SessionsFile>(rest),
        _ => unreachable!("a number past legacy's is read as the file major"),
    };
    Ok(read?.into())
}

/// The first state format the sessions file was written in.
const OLDEST_FORMAT: u32 = 5;

/// The sessions file as it lies on disk.
pub(crate) fn sessions_file_kind() -> FileKind {
    state_kind(sessions_body(), OLDEST_FORMAT, |home| Ok(vec![sessions_file(home)]))
}

/// The sessions file's kind, as its schema names it: what a daemon says of
/// it in its status.
pub fn sessions_kind() -> &'static str {
    sessions_body().kind()
}

/// The sessions file's body, as its schema describes it.
fn sessions_body() -> &'static FileBody<wire::SessionsFile> {
    static BODY: OnceLock<FileBody<wire::SessionsFile>> = OnceLock::new();
    BODY.get_or_init(file_body)
}
