//! `terminals.state`: every running terminal's record, kept up to date as
//! terminals start and end, legacy's formats read.

mod body;
mod v11_terminals;
mod v13_terminals;
pub(super) mod v15_terminals;
mod v2;
mod v3;
mod v4;

use super::file::{
    FIRST_LEGACY_FORMAT, Found, LAST_LEGACY_FORMAT, Loaded, not_understood, read_file, state_kind, write_file,
};
use super::sessions::SessionRecord;
use crate::file_body::file_body;
use crate::wire::yori::files::m1 as wire;
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use yori_proto::keeping::{FileBody, FileKind, Kept, NotUnderstood};

/// The running terminals' records: what a daemon needs to know about a
/// terminal even after a restart, once its holder may be gone.
pub fn terminals_file(home: &Path) -> PathBuf {
    home.join("state").join("terminals.state")
}

/// Every running terminal's record, kept up to date as terminals start
/// and end, so it survives a daemon crash as well as a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Terminals {
    pub records: Vec<TerminalRecord>,
    /// The tokens of terminals whose programs ended, oldest first.
    pub ended: Vec<EndedToken>,
    /// The fingerprint of the key the daemon that wrote these signed its
    /// terminals' tokens with (`None`: one that signed none).
    pub token_key_fingerprint: Option<[u8; 32]>,
}

/// The token of a terminal whose program ended (or whose start was given
/// up once its program may have run): a process it left that carries it
/// acts as its terminal's starter still.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedToken {
    pub token: String,
    /// The terminal's id.
    pub terminal: u64,
    pub starter: crate::grant::RecordedStarter,
}

/// One running terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRecord {
    /// The file name of its holder's socket in `YORI_HOME/holders/`
    /// (`None` for a holder with no socket).
    pub socket: Option<PathBuf>,
    /// Its holder's instance id and its id there.
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    /// The token in its environment, which no two terminals share: if
    /// its holder dies, the daemon ends every process still carrying it.
    pub token: String,
    /// Its program's Unix session (the one it leads): if its holder
    /// dies, the daemon ends every process still in it too. Not a Yori session.
    pub program_session: Option<crate::holder::sweep::Session>,
    /// Its own cgroup's directory, if it had one: if its
    /// holder dies, the daemon kills everything in it (`cgroup.kill`).
    pub cgroup: Option<PathBuf>,
    /// The Yori session it belongs to (its id, the session itself in
    /// `sessions.state`), and its number and name there: a restart puts it
    /// back in that session. `None` for a terminal of a build from before
    /// sessions.
    pub session: Option<InSession>,
    /// The highest of its agent's turns each person has **seen**, written
    /// as one of them says so: a restart or a crash keeps them. Never
    /// anyone no longer trusted here.
    pub seen: Vec<(Seer, u64)>,
    /// The turns its agent had counted when `seen` was last written: after
    /// a crash, which keeps no status records, its turns count on from
    /// here, so a turn seen before isn't counted again.
    pub turns: u64,
    /// The agent's conversation its program runs: a restart keeps it with
    /// the terminal, and the record goes when its program ends.
    pub conversation: Option<yori_proto::Conversation>,
    /// The protocol major its holder speaks, by which a daemon knows how to
    /// reach it before saying anything: [`LEGACY_MAJOR`] for a holder of
    /// legacy, as every record legacy kept is.
    pub holder_major: u32,
    /// Who a call from inside it acts as: who started it, kept with its
    /// token from before its program starts, so a call is never taken for
    /// one from outside every terminal while it isn't listed (starting,
    /// given up, being ended).
    pub starter: crate::grant::RecordedStarter,
    /// Who ended its program, while it hasn't exited yet: written before
    /// the end is sent to its holder, so the next daemon names them.
    pub ending_by: Option<crate::grant::Ender>,
}

/// The protocol major of legacy, the one before major 1 (0.1.1's), where a
/// number is needed.
pub const LEGACY_MAJOR: u32 = 0;

/// Who has seen a terminal's agent's turns: a person as D26
/// counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Seer {
    /// This machine's owners: its own socket and every device it trusts.
    Owners,
    /// A member, by their key.
    Key([u8; 32]),
}

/// Where a terminal belongs, and what it is called: none of it ever changes.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// What a terminals' records file read had that this release doesn't
/// understand, for its next write: nothing for a file this release starts.
#[derive(Debug, Clone, Default)]
pub struct TerminalsKept {
    kept: Option<Kept<wire::TerminalsFile>>,
    /// Why each record read that decodes but holds what this release
    /// can't (a starter's key of the wrong length, say) was kept whole.
    skipped: Vec<String>,
}

impl TerminalsKept {
    /// How many items of the file read this release can't understand: kept
    /// whole, written back, and never acted on.
    pub fn not_understood(&self) -> usize {
        not_understood(self.kept.as_ref())
    }

    /// Why each record read that this release can't hold was kept whole
    /// rather than read: the rest of the file is read all the same.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }
}

/// What a daemon found in `terminals.state` when it started: the records,
/// and the sessions a legacy format 4 file held in them, which
/// `sessions.state` keeps since (none from any other file).
pub type LoadedTerminals = Loaded<(Terminals, Vec<SessionRecord>), TerminalsKept>;

/// Save the terminals' records, with what `kept` holds of the file read
/// carried in; `kept` then holds what this file does. Returns each item
/// kept whole that one of this release's at its key replaced.
pub fn save_terminals(home: &Path, terminals: &Terminals, kept: &mut TerminalsKept) -> Result<Vec<NotUnderstood>> {
    let body = body::to_wire(terminals);
    write_file(&terminals_file(home), MAX_TERMINALS_FILE, terminals_body(), &mut kept.kept, &body)
}

/// Read the terminals' records. One of a newer file major, or needing a
/// feature this release lacks, is left as it is, and not written.
pub fn load_terminals(home: &Path) -> Result<LoadedTerminals> {
    let path = terminals_file(home);
    let read = |found| -> Result<LoadedTerminals> {
        Ok(match found {
            Found::Legacy(format, rest) => {
                Loaded::Read { value: legacy(format, &rest)?, kept: TerminalsKept::default() }
            }
            Found::Read(body, mut kept) => {
                let (terminals, skipped) = body::from_wire(body, &mut kept);
                Loaded::Read { value: (terminals, Vec::new()), kept: TerminalsKept { kept: Some(kept), skipped } }
            }
            Found::LeftAlone(why) => Loaded::LeftAlone(why),
        })
    };
    let found = read_file(&path, MAX_TERMINALS_FILE, terminals_body())?;
    found.map_or(Ok(Loaded::None), read).with_context(|| format!("decoding {}", path.display()))
}

/// A file in legacy's `format`, read and turned into Yori's own, with the
/// sessions a format 4 file held.
fn legacy(format: u32, rest: &[u8]) -> Result<(Terminals, Vec<SessionRecord>)> {
    let alone = |t: v15_terminals::Terminals| (t, Vec::new());
    let (read, sessions) = match format {
        FIRST_LEGACY_FORMAT..=2 => postcard::from_bytes::<v2::Terminals>(rest).map(|t| alone(t.into())),
        3 => postcard::from_bytes::<v3::Terminals>(rest).map(|t| alone(t.into())),
        4 => postcard::from_bytes::<v4::Terminals>(rest).map(v4::migrate),
        // Formats 5 to 11 are the same file, without what was seen.
        5..=11 => postcard::from_bytes::<v11_terminals::Terminals>(rest).map(|t| alone(t.into())),
        // Formats 12 and 13: without each record's conversation.
        12 | 13 => postcard::from_bytes::<v13_terminals::Terminals>(rest).map(|t| alone(t.into())),
        14..=LAST_LEGACY_FORMAT => postcard::from_bytes::<v15_terminals::Terminals>(rest).map(alone),
        _ => unreachable!("a number past legacy's is read as the file major"),
    }?;
    Ok((read.into(), sessions))
}

/// The terminals' records as they lie on disk: every one of legacy's
/// formats, as its reader takes them.
pub(crate) fn terminals_kind() -> FileKind {
    state_kind(terminals_body(), FIRST_LEGACY_FORMAT, |home| Ok(vec![terminals_file(home)]))
}

/// The terminals' records' body, as its schema describes it.
fn terminals_body() -> &'static FileBody<wire::TerminalsFile> {
    static BODY: OnceLock<FileBody<wire::TerminalsFile>> = OnceLock::new();
    BODY.get_or_init(file_body)
}
