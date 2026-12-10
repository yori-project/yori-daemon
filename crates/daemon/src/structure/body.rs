//! The structure file's body (the kind `structure`): every shared
//! session's tabs and the machine's pins, read and written only through
//! the keeping helpers, so a rewrite carries what a later release of its
//! file major wrote and this one doesn't understand.
//!
//! What this release can't show is kept as it was read and written back
//! unchanged, never edited: a tab holding a part it doesn't understand,
//! or one past its bounds (a later release's may be wider), and a pinned
//! item likewise. The ids, terminals and paths those hold stay taken, so
//! no edit makes a second of one. The file's header and file major are
//! the state file's.

mod kept;
mod read_pins;
mod read_tabs;
mod write;

use crate::file_body::file_body;
use crate::wire::yori::files::m1::StructureFile as Body;
use crate::wire::yori::files::m1::structure_file as body;
use anyhow::anyhow;
pub use kept::{KeptPins, KeptTabs};
use prost::Message;
use std::collections::{BTreeSet, HashSet};
use std::sync::OnceLock;
use yori_proto::keeping::{FileBody, ItemKey, Kept, NotRead, NotUnderstood, Rewritten};
use yori_proto::{Pinned, Tab};

/// What the structure file keeps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StructureFile {
    /// Each session's tabs, by the session's id, in the order sessions
    /// were started.
    pub sessions: Vec<(u64, SessionTabs)>,
    pub pins: FilePins,
    /// The sessions whose entry went since the file was last written
    /// (`Dropped`): what that write carried for them isn't carried again,
    /// so one back since starts with nothing of before. None in a file
    /// read.
    pub dropped: BTreeSet<u64>,
}

/// One session's tabs: those this release shows and edits, and those it
/// keeps as they were read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionTabs {
    pub shown: Vec<Tab>,
    pub kept: KeptTabs,
}

/// The machine's pins and groups: those this release shows and edits,
/// and those it keeps as they were read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilePins {
    pub shown: Vec<Pinned>,
    pub kept: KeptPins,
}

/// A body read.
#[derive(Debug)]
pub struct Read {
    pub file: StructureFile,
    /// What it had that this release doesn't understand, for the next
    /// write to carry.
    pub kept: KeptStructure,
    /// Why each tab or pinned item kept unseen is, in words.
    pub unseen: Vec<String>,
}

/// What a body had that this release doesn't understand: the next write
/// of the file carries it.
#[derive(Debug, Clone)]
pub struct KeptStructure(Kept<Body>);

/// The structure file's body, as its schema describes it: what reads and
/// writes it, and says how it lies on disk.
pub(super) fn schema() -> &'static FileBody<Body> {
    static BODY: OnceLock<FileBody<Body>> = OnceLock::new();
    BODY.get_or_init(file_body)
}

/// The structure file's kind, as its schema names it.
pub fn kind() -> String {
    schema().kind().into()
}

/// A body as this release reads it. Refused when it requires a feature
/// this release lacks (leave the file alone) or isn't a structure file's
/// body.
pub fn read(body: &[u8]) -> Result<Read, NotRead> {
    let (_, kept) = schema().read(body)?;
    // Every item, those the keeping helpers keep whole included: what
    // those hold stays taken too, and placing what is kept needs them all.
    let whole = Body::decode(body).map_err(|error| NotRead::Malformed(error.to_string()))?;
    let not_understood = NotUnderstoodItems::of(&kept.not_understood());
    let mut unseen = Vec::new();
    let sessions =
        whole.sessions.into_iter().map(|read| read_tabs::session(read, &not_understood, &mut unseen)).collect();
    let pins = read_pins::pins(whole.pins, &not_understood, &mut unseen);
    let file = StructureFile { sessions, pins, dropped: BTreeSet::new() };
    Ok(Read { file, kept: KeptStructure(kept), unseen })
}

/// `file` as a body, carrying what `kept` holds (none: a new file's) but
/// for the entries of sessions dropped since (`file.dropped`), and what
/// that body holds that this release doesn't understand: all the next
/// write carries, so an item removed now never comes back. Refused, so
/// nothing is written, when it can't be.
pub fn write(file: &StructureFile, kept: Option<&KeptStructure>) -> anyhow::Result<Written> {
    let body = write::body(file)?;
    let back_again = |entry: &body::SessionTabs| file.dropped.contains(&entry.session);
    let forgotten;
    // An item the body without the dropped sessions replaced is replaced
    // in the body too, which holds every item that one does.
    let mut replaced = Vec::new();
    let kept = match kept {
        Some(kept) if body.sessions.iter().any(back_again) => {
            let mut without = body.clone();
            without.sessions.retain(|entry| !back_again(entry));
            let written = kept.written(&without)?;
            (forgotten, replaced) = (written.kept, written.replaced);
            Some(&forgotten)
        }
        kept => kept,
    };
    let mut written = match kept {
        Some(kept) => kept.written(&body)?,
        None => read_back(Rewritten { bytes: schema().write_new(&body)?, replaced: Vec::new() })?,
    };
    replaced.append(&mut written.replaced);
    written.replaced = replaced;
    Ok(written)
}

/// A structure body written.
pub struct Written {
    pub bytes: Vec<u8>,
    /// What it holds that this release doesn't understand: all the next
    /// write carries.
    pub kept: KeptStructure,
    /// Each item kept whole that one of this release's at its key
    /// replaced.
    pub replaced: Vec<NotUnderstood>,
}

impl KeptStructure {
    /// `body` written carrying what this holds.
    fn written(&self, body: &Body) -> anyhow::Result<Written> {
        read_back(self.0.write(body)?)
    }

    /// How many items it holds whole: a later release's, never shown.
    pub fn not_understood(&self) -> usize {
        self.0.not_understood().len()
    }
}

/// A body written, with what it holds that this release doesn't
/// understand.
fn read_back(written: Rewritten) -> anyhow::Result<Written> {
    let (_, now) = schema().read(&written.bytes).map_err(|e| anyhow!("the body written doesn't read back: {e}"))?;
    Ok(Written { bytes: written.bytes, kept: KeptStructure(now), replaced: written.replaced })
}

/// The items the keeping helpers keep whole, by their list's name and the
/// keys from the top down to theirs. Every key in this file is an id.
struct NotUnderstoodItems(HashSet<(String, Vec<u64>)>);

impl NotUnderstoodItems {
    fn of(items: &[NotUnderstood]) -> NotUnderstoodItems {
        let id = |key: &ItemKey| match key {
            ItemKey::Unsigned(id) => Some(*id),
            _ => None,
        };
        let found = items.iter().filter_map(|item| {
            let list = item.list.rsplit('.').next().unwrap_or_default().to_string();
            let keys = item.inside.iter().chain([&item.key]).map(id).collect::<Option<Vec<u64>>>()?;
            Some((list, keys))
        });
        NotUnderstoodItems(found.collect())
    }

    fn has(&self, list: &str, keys: &[u64]) -> bool {
        self.0.contains(&(list.to_string(), keys.to_vec()))
    }

    fn session(&self, session: u64) -> bool {
        self.has("sessions", &[session])
    }

    fn tab(&self, session: u64, tab: u64) -> bool {
        self.has("tabs", &[session, tab])
    }

    fn part(&self, session: u64, tab: u64, part: u64) -> bool {
        self.has("parts", &[session, tab, part])
    }

    fn pinned(&self, id: u64) -> bool {
        self.has("pins", &[id])
    }
}

#[cfg(test)]
pub(crate) mod later;
#[cfg(test)]
mod tests;
