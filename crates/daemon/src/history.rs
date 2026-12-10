//! Each session's **history**: what its
//! machine records of who came and went, who drove what and when, roles
//! and invites, and terminals started and ended. Never content: no input,
//! output, titles, folders, looking, asks or "Not now".
//!
//! The daemon decides every entry, as structured values
//! ([`yori_proto::Happened`]): the same facts it tells clients as they
//! happen (control moves are exactly what [`yori_proto::ControlMove`] says
//! to every watcher), numbered in the order it decided them, with the time
//! by its own clock. Nothing here is worded: the app and `yori history`
//! word them (D27).
//!
//! **Where**: `state/history/<session id>.log` (0600, in a 0700
//! folder), its format first, then its header and each entry
//! length-delimited, Protocol Buffers (`proto/yori/files/m1/history.proto`,
//! no part over 64 KiB): an entry is never encoded again once written, so
//! one a later release wrote that this build doesn't understand, or whose
//! content Yori can't hold, is kept as its bytes, placed by its number
//! and time and never shown, and a file needing a feature this build
//! lacks is left alone. The header requires every feature its entries do:
//! an entry needing one it lacks is written with the whole file again,
//! never appended.
//! Every session's entries are kept in memory too (within the machine's
//! bound), so a read never waits for the disk; a writer thread of its own
//! appends each entry as it is decided (never before) and syncs within a
//! second, so a crash loses at most that second, and a planned restart
//! waits for it ([`History::flush`]). A torn last entry (a crash during
//! its write) is cut off; a file that can't be read otherwise is moved
//! aside, said in the log, and a new one started.
//!
//! **Bounds**: at most [`MAX_ENTRIES`] entries or [`MAX_BYTES`] per
//! session: past either, the oldest tenth goes, and the first entry left
//! says how many went ([`Happened::Dropped`]). At most [`MACHINE_BYTES`]
//! for the machine: past it, typing entries go first (as below), then the
//! oldest entries of the sessions that ended longest ago (then of the live
//! ones, oldest first). A session removed keeps its history [`KEPT_FOR`]
//! (30 days), then it is deleted.
//!
//! **Typing**: `yori send` and `yori keys`
//! make one [`Happened::TypedInto`] per caller (terminal and person),
//! terminal and minute ([`TYPING_MINUTE`], from its first): more within it
//! count on that entry, told again with its number. Typing entries are
//! bounded on their own, the newest [`MAX_TYPING`] per session: past it
//! the oldest go, the first left of them saying how many
//! ([`Happened::TypingDropped`]). They never count toward the session's
//! bounds above, nor make any other entry go; for the machine's, they go
//! first (those of the sessions that ended longest ago first). They are
//! kept in a file of their own beside the session's (`<id>.typing.log`,
//! the same format), written whole as each entry is made (so the one
//! before it is written finished), at a handover, as the daemon stops and
//! as the session ends: never on a count alone, so a crash loses at most
//! the counts of the minutes still open, never an entry. Nothing waits on
//! a timer for a minute to end.
//!
//! **Reconnects**: a person (a key, or the machine's own socket)
//! joins with their first connection in a session and leaves with their
//! last; a leave followed by their coming back within [`RECONNECT`] is
//! recorded as neither, and so is driving that stops because its driver's
//! last window went and comes back to that person within it. Who was in a
//! session, and who drove each terminal, are read back from the entries
//! when a daemon starts, so a restart (planned, or after a crash) that
//! people come back from within a minute records nothing either.

mod body;
mod bounds;
mod legacy;
mod load;
mod on_disk;
mod read;
mod record;
mod stored;
mod typing;
mod writer;

use crate::events::Events;
use crate::log::Log;
use body::KeptHeader;
pub(crate) use on_disk::file_kind;
pub use on_disk::{dir, read_all};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use stored::Stored;
use writer::{Op, Unwritten, write_all};
use yori_proto::{ControlMove, FileLeftAlone, FileSetAside, Fingerprint, Happened, Person, Role};

/// The most entries one session's history keeps.
pub const MAX_ENTRIES: usize = 10_000;

/// The most bytes one session's history takes on disk.
pub const MAX_BYTES: usize = 2 << 20;

/// The most bytes every history of the machine takes together.
pub const MACHINE_BYTES: usize = 64 << 20;

/// How long a removed session's history is kept, in milliseconds: 30 days.
pub const KEPT_FOR: u64 = 30 * 24 * 60 * 60 * 1000;

/// How soon a person who left may come back for it to be a reconnect,
/// recorded as neither a leave nor a join, in milliseconds.
pub const RECONNECT: u64 = 60 * 1000;

/// The most of a terminal's command an entry keeps, in bytes.
pub const MAX_COMMAND: usize = 1024;

/// The longest folder a terminal's start keeps, in bytes:
/// the longest path a folder can have. A longer one names no folder, and
/// isn't kept.
pub const MAX_FOLDER: usize = 4096;

/// The most typing entries one session's history keeps, apart from its
/// other entries.
pub const MAX_TYPING: usize = 500;

/// How long one typing entry counts a caller's typing into a terminal,
/// from its first, in milliseconds: a minute.
pub const TYPING_MINUTE: u64 = 60 * 1000;

/// The format of the history files this build writes, the history's file
/// major: 3, the first of the versioning flow. Formats 1 and 2, legacy's,
/// are read and written again in it.
pub const FORMAT: u32 = 3;

/// The clock entries are timed by: milliseconds since 1970.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The machine's own clock.
pub fn wall_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    })
}

/// How a person is told apart for joining and leaving: by their key's
/// fingerprint, the machine's own socket being one person with none.
type Key = Option<Fingerprint>;

/// The same person drives, as D26 counts people: the machine's owners are
/// one, a member is their key.
fn same_driver(a: &Person, b: &Person) -> bool {
    (a.you && b.you) || (!a.you && !b.you && a.fingerprint.is_some() && a.fingerprint == b.fingerprint)
}

/// An entry decided, but held a minute in case it is a reconnect.
#[derive(Clone, Debug)]
enum Held {
    /// `who` left (their last connection in the session went) at `at`.
    Left { who: Person, at: u64 },
    /// Nobody drives `terminal` since its driver's last window went, at
    /// `at`: the move as watchers were told it.
    DriverLeft { terminal: u64, address: String, moved: ControlMove, at: u64 },
    /// `by` was let in with invite `invite`, as `role`, at `at`: held for
    /// their coming into the session, which records one `Joined` with the
    /// invite (the owner, 2026-11-12), else recorded as `InviteUsed`.
    Invited { invite: u64, by: Person, role: Role, at: u64 },
}

/// One held entry: its session, and when it is recorded unless undone.
#[derive(Clone, Debug)]
struct Pending {
    session: u64,
    held: Held,
    due: u64,
}

/// One session's history.
struct SessionLog {
    name: String,
    /// The header its file was read with, whose rewrite keeps what this
    /// build doesn't understand of it (none: a new file, or a legacy one).
    header: Option<KeptHeader>,
    /// What its file's header requires as last written or read: an entry
    /// needing more is written with the whole file again.
    required: BTreeSet<String>,
    /// Its entries, oldest first.
    entries: VecDeque<Stored>,
    /// What `entries` take on disk, the header apart.
    bytes: usize,
    /// The number the next entry takes.
    next: u64,
    /// When it ended (its session removed), if it has.
    ended: Option<u64>,
    /// Who is in it now, as its entries and this daemon's sessions say.
    present: BTreeMap<Key, Person>,
    /// Its file needs writing whole (it was cut, or is new): appends to it
    /// wait for that.
    whole: bool,
    /// Its typing entries, and the note of those that went, oldest first:
    /// bounded apart from `entries`, kept in a file of their own.
    typing: VecDeque<Stored>,
    /// The header its typing entries' file was read with.
    typing_header: Option<KeptHeader>,
    /// What `typing` takes on disk, the header apart.
    typing_bytes: usize,
    /// Each open typing entry's number, by who typed (the terminal it came
    /// from, the person) and into which terminal.
    open: BTreeMap<(Option<u64>, Key, u64), u64>,
    /// A count has grown since the typing file was written.
    typing_dirty: bool,
}

impl SessionLog {
    fn new(name: &str) -> SessionLog {
        SessionLog {
            name: name.to_string(),
            header: None,
            required: BTreeSet::new(),
            entries: VecDeque::new(),
            bytes: 0,
            next: 1,
            ended: None,
            present: BTreeMap::new(),
            whole: true,
            typing: VecDeque::new(),
            typing_header: None,
            typing_bytes: 0,
            open: BTreeMap::new(),
            typing_dirty: false,
        }
    }

    /// When its oldest entry was, for which history loses entries first.
    fn oldest(&self) -> u64 {
        self.entries.front().map_or(0, Stored::at)
    }

    /// When its oldest typing entry was.
    fn oldest_typing(&self) -> u64 {
        self.typing.iter().find(|e| !is_note(e)).map_or(0, Stored::at)
    }

    /// How many typing entries it keeps, the note apart.
    fn typing_kept(&self) -> usize {
        self.typing.iter().filter(|e| !is_note(e)).count()
    }

    /// What it takes on disk, its typing entries too.
    fn all_bytes(&self) -> usize {
        self.bytes + self.typing_bytes
    }
}

struct Inner {
    sessions: BTreeMap<u64, SessionLog>,
    /// What every session's entries take on disk.
    total: usize,
    pending: Vec<Pending>,
    /// A handover took the state: nothing more is recorded, until it fails.
    sealed: bool,
    /// Writing has stopped for good ([`History::stop`]).
    stopped: bool,
    /// Wakes the timer for the next due entry or the next expiry.
    timer: Option<crate::TaskGuard>,
    timer_at: Option<u64>,
}

/// The daemon's session histories.
pub struct History {
    me: Weak<History>,
    inner: Mutex<Inner>,
    /// Where the files are; `None` (a daemon without a home): in memory
    /// only.
    dir: Option<PathBuf>,
    clock: Clock,
    events: Arc<Events>,
    log: Log,
    writer: Mutex<Option<std::sync::mpsc::Sender<Op>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The sessions whose files a later release wrote, or need features
    /// this release lacks, and why: left as they are, never written over
    /// nor deleted.
    left: Mutex<BTreeMap<u64, FileLeftAlone>>,
    /// The files found damaged as they were loaded, and where each copy
    /// went: for the daemon's status to say.
    set_aside: Mutex<Vec<FileSetAside>>,
    /// The sessions whose last whole write failed, shared with the writer.
    unwritten: Unwritten,
}

impl History {
    /// The histories of a daemon whose home is `home` (none: kept in
    /// memory only), each new entry told to `events`, timed by `clock`.
    /// Nothing is read yet ([`History::load`]).
    pub fn new(home: Option<&Path>, events: Arc<Events>, log: Log, clock: Clock) -> Arc<History> {
        body::read_schemas();
        let dir = home.map(dir);
        let unwritten = Unwritten::default();
        let (writer, thread) = match &dir {
            Some(d) => {
                let (tx, rx) = std::sync::mpsc::channel();
                let (d, log, unwritten) = (d.clone(), log.clone(), unwritten.clone());
                let thread = std::thread::Builder::new()
                    .name("yori-history".into())
                    .spawn(move || write_all(&d, &rx, &unwritten, &log))
                    .ok();
                (thread.is_some().then_some(tx), thread)
            }
            None => (None, None),
        };
        Arc::new_cyclic(|me| History {
            me: me.clone(),
            inner: Mutex::new(Inner {
                sessions: BTreeMap::new(),
                total: 0,
                pending: Vec::new(),
                sealed: false,
                stopped: false,
                timer: None,
                timer_at: None,
            }),
            dir,
            clock,
            events,
            log,
            writer: Mutex::new(writer),
            thread: Mutex::new(thread),
            left: Mutex::new(BTreeMap::new()),
            set_aside: Mutex::new(Vec::new()),
            unwritten,
        })
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.writer.lock().unwrap().take();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

/// The terminal an entry is about, if it is about one.
fn terminal_of(what: &Happened) -> Option<u64> {
    match what {
        Happened::Control { terminal, .. }
        | Happened::TerminalStarted { terminal, .. }
        | Happened::TerminalEnded { terminal, .. }
        | Happened::TerminalLost { terminal, .. }
        | Happened::TerminalRemoved { terminal, .. }
        | Happened::TerminalKept { terminal, .. } => Some(*terminal),
        _ => None,
    }
}

fn is_note(e: &Stored) -> bool {
    e.understood().is_some_and(|e| matches!(e.what, Happened::Dropped { .. } | Happened::TypingDropped { .. }))
}

/// `text`, cut to at most `max` bytes at a character's edge.
fn cut(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut at = max;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
    }
    text
}

#[cfg(test)]
mod tests;
