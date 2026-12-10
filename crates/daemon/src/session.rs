//! Sessions: the unit people work in and share (product.md). A session is
//! a named set of terminals on one machine, in the order they were started,
//! with its members and their roles.
//!
//! **Ids are the identity; names are set once.** Every
//! session and every terminal has an opaque id: random, unique on its machine,
//! the same for its whole life, across restarts. A session's name comes from
//! the folder it was started in (the repository there, else the folder itself;
//! `api`, then `api-2`); a terminal's is its number in the session, or a name
//! it was given when it started. Neither ever changes. A terminal belongs to
//! one session for its whole life and never moves, but for one case: a
//! session's Owner taking it out of a shared session into a new session of
//! their own ([`Sessions::take_private`]). A session with no terminals left is
//! removed.
//!
//! A terminal is addressed as `<session>/<terminal>`, the terminal by name
//! or by its number in the session (`pair/2`), as `<session>` alone when
//! the session has exactly one, or by id (`#<16 hex digits>`: a terminal's
//! alone, or a session's in place of its name). Nothing here decides who
//! may do what: the daemon does, by each connection's grant
//! ([`crate::Grant`]); this only keeps the sessions and finds what an
//! address names among those a connection may see. Every change to a
//! session (a terminal in it or out, a member in or out) is told to its
//! [`Events`] under the sessions lock, so subscribers hear of them in order.
//!
//! **Members** are in the session: a connection is one from
//! when it joins (`Join`, or attaching to, starting or creating a terminal
//! in it) until it leaves (`Leave`, or hanging up). Each terminal keeps
//! who watches and who drives it ([`crate::terminal`]); a member's watch
//! and drive state across the session is read from its terminals' facts
//! ([`crate::events::member_info`]), so the two can never disagree.
//!
//! **Structure**: each session keeps its tabs and splits,
//! and the sessions keep this machine's pins and groups. Edits are applied
//! here, one at a time under the sessions' lock, so the daemon orders them
//! ([`crate::structure`]); every change is told to the events, and the
//! daemon is told to write the structure file (`on_structure`).
//!
//! **Only a shared session has a structure**: one a
//! person other than this machine's owners has a role in, as the daemon
//! tells these sessions ([`Sessions::set_shared`]). A solo session's tabs
//! are each device's own: it keeps none, and an edit to it is refused. A
//! session that goes solo drops its structure; one that becomes shared has
//! no tabs until an Owner's device gives it its first.

mod address;
mod arrangement;
mod begin;
mod listed;
mod members;

use crate::events::{Events, Shape};
use crate::state::{SessionRecord, TerminalEntry};
use crate::structure::body::{KeptPins, KeptTabs, SessionTabs};
use crate::structure::{self, Dropped, Gone};
use crate::terminal::{Terminal, Who};
pub use begin::automatic_base;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use yori_proto::{Member, Pinned, Structure, Tab, id_address};

/// The longest name a terminal may be given, in characters (and the most
/// of a folder's name a session's name takes).
pub const MAX_NAME: usize = 64;

/// The name of a session whose folder gives none (`/`).
const FALLBACK_NAME: &str = "session";

/// One session.
pub struct Session {
    /// Opaque: random, unique on this machine, and the same for the
    /// session's whole life, across restarts. It says nothing about how
    /// many sessions there are or were.
    pub id: u64,
    /// Where it comes in listings: sessions are listed in the order they
    /// were started (kept across restarts by the sessions file's order).
    created: u64,
    /// Unique on this machine, set once.
    name: String,
    /// In start order (by number).
    terminals: Vec<Arc<Terminal>>,
    /// The number its next terminal gets: numbers are never reused.
    next_number: u32,
    /// The starts under way in it, each by the id its terminal takes (a
    /// private session's own start by the session's id): while any is, it
    /// isn't removed for being empty, and can't be ended all at once. Each
    /// is taken out once, when it is listed or given up, so a start given
    /// up twice (refused, then its request dropped) counts once.
    starting: BTreeSet<u64>,
    /// The connections in it, by id, with the role each one's grant gives
    /// here. Each of its terminals is told whenever this changes.
    members: BTreeMap<u64, Who>,
    /// Its kept terminals that aren't listed now: lost, or
    /// their holder isn't answering yet. They come back when the daemon
    /// next starts (or when their holder answers), so the sessions file
    /// keeps them, their numbers and names stay theirs, and the session
    /// stays (unlisted while it has no terminals).
    held: Vec<TerminalEntry>,
    /// Its terminals being started that are written down (their entries,
    /// pending): the sessions file keeps them, whatever else is written
    /// meanwhile (a handover's last write too), until each is listed or
    /// refused, so a daemon that adopts one a planned restart overtook
    /// knows it.
    written: Vec<TerminalEntry>,
    /// Its tabs and splits.
    tabs: Vec<Tab>,
    /// Its tabs the structure file keeps unseen, as a later release wrote
    /// them: written back, never shown or changed.
    kept_tabs: KeptTabs,
    /// What took the tabs, panes and splits it no longer has.
    gone: Gone,
}

impl Session {
    /// Its name, unique on this machine; it never changes.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its terminals, in start order.
    pub fn terminals(&self) -> &[Arc<Terminal>] {
        &self.terminals
    }

    /// As the sessions file keeps it: with each of its terminals (their
    /// last screens too, for those that exited) and the kept ones it holds,
    /// in start order. Takes each terminal's lock.
    fn record(&self) -> SessionRecord {
        let mut terminals: Vec<TerminalEntry> = self.terminals.iter().map(|t| t.entry()).collect();
        terminals.extend(self.held.iter().cloned());
        terminals.extend(self.written.iter().cloned());
        terminals.sort_by_key(|t| t.number);
        SessionRecord { id: self.id, name: self.name.clone(), terminals }
    }

    /// The name `which` is taken here: by a terminal, or by a kept one it
    /// holds.
    fn taken(&self, which: &str) -> bool {
        self.terminal(which).is_some() || self.held.iter().any(|h| h.name.as_deref() == Some(which))
    }

    /// Its tabs and splits.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// What its listing needs from it; `read_only`: why the machine's
    /// structure can't be changed, if it can't, else why its own can't.
    fn shape(&self, read_only: &Option<String>, shared: bool) -> Shape {
        Shape {
            id: self.id,
            name: self.name.clone(),
            created: self.created,
            members: self
                .members
                .iter()
                .map(|(&id, who)| Member { id, name: who.name.clone(), fingerprint: who.fingerprint, role: who.role })
                .collect(),
            persons: self.members.iter().map(|(&id, who)| (id, who.person)).collect(),
            terminals: self.terminals.iter().map(|t| t.id()).collect(),
            structure: Structure {
                tabs: self.tabs.clone(),
                read_only: read_only.clone().or_else(|| self.kept_whole()),
                kept_unseen: self.kept_tabs.unseen(),
            },
            shared,
        }
    }

    /// The panes of terminals it no longer has (listed, or held to come
    /// back) leave its tabs. Whether any did.
    fn prune(&mut self) -> bool {
        let keep = |id: u64| self.terminals.iter().any(|t| t.id() == id) || self.held.iter().any(|h| h.id == id);
        let why = |id: u64| format!("its terminal {} is gone", id_address(id));
        match structure::prune(&self.tabs, keep, &mut self.gone, why) {
            Some(tabs) => {
                self.tabs = tabs;
                true
            }
            None => false,
        }
    }

    /// Its members changed: each of its terminals is told (for
    /// `Presence`), and by whom a role was lowered, if an Owner did it.
    fn tell_terminals(&self, lowered_by: Option<&Who>) {
        for t in &self.terminals {
            t.set_roster(&self.members, lowered_by);
        }
    }
}

/// Where a terminal adopted after a restart belonged, as the state files
/// kept it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// Its session's id and name.
    pub session: u64,
    pub session_name: String,
    /// Where its session came in the sessions file: listings keep that order.
    pub rank: u64,
    /// The terminal's own id, number and name.
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
}

/// Every session on this daemon.
#[derive(Default)]
pub struct Sessions {
    by_id: BTreeMap<u64, Session>,
    /// Told of every change, for subscribers.
    events: Arc<Events>,
    /// The order the next new session comes in.
    next_created: u64,
    /// Ids that sessions and terminals a restart may bring back have (the
    /// state files name them): nothing new takes one.
    reserved: BTreeSet<u64>,
    /// The order the next terminal to exit gets.
    next_exit: u64,
    /// Told the id of each session removed (its last terminal gone), under
    /// the sessions' lock: it must only hand the work on, deciding whether
    /// the session ended.
    on_removed: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    /// Each session's history: told who is in each session
    /// whenever that may have changed; and handed to each terminal put in
    /// its session, for its control moves.
    history: Option<Arc<crate::history::History>>,
    /// This machine's pins and groups.
    pins: Vec<Pinned>,
    /// Its pinned items the structure file keeps unseen.
    kept_pins: KeptPins,
    /// What took the pins and groups it no longer has.
    pins_gone: Gone,
    /// Why no structure can be changed, if it can't: the structure file is
    /// a later release's, left alone.
    read_only: Option<String>,
    /// The tabs the structure file kept for sessions not here: while the
    /// daemon starts, each session takes its own as it comes back; after,
    /// those of a session that may still be there
    /// ([`Sessions::settle_structure`]), written back as they were read.
    waiting_tabs: BTreeMap<u64, SessionTabs>,
    /// The sessions whose entry left the structure file's contents since
    /// a write took that in.
    structure_dropped: Dropped,
    /// The daemon is still bringing terminals back: a pane of one not back
    /// yet stays until [`Sessions::settle_structure`].
    bringing_back: bool,
    /// Told whenever a structure or the pins change, under the sessions'
    /// lock: it must only hand the work on (the structure file's write).
    on_structure: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The daemon is handing over and has written the structure for the
    /// last time: every edit is refused from then on, decided under this
    /// lock, so none lands in memory after the last write.
    structure_sealed: bool,
    /// The sessions a person other than this machine's owners has a role
    /// in, as the daemon last told ([`Sessions::set_shared`]):
    /// only these keep a structure. Ids of sessions not here yet too (one
    /// coming back after a restart). None until told, and while the trust
    /// store can't be read: nothing is dropped for being solo then.
    shared: Option<BTreeSet<u64>>,
    /// How many solo sessions' tabs the structure file had that were
    /// dropped as the daemon started.
    dropped_solo: usize,
}

impl Sessions {
    /// No sessions yet, telling `events` of every change.
    pub fn with_events(events: Arc<Events>) -> Sessions {
        Sessions { events, ..Sessions::default() }
    }

    /// Tell `removed` the id of each session removed from now on (its last
    /// terminal gone), under the sessions' lock: it must only hand it on.
    pub fn on_removed(mut self, removed: Arc<dyn Fn(u64) + Send + Sync>) -> Sessions {
        self.on_removed = Some(removed);
        self
    }

    /// Record each session's people in `history`, and each terminal's
    /// control moves.
    pub fn with_history(mut self, history: Arc<crate::history::History>) -> Sessions {
        self.history = Some(history);
        self
    }

    /// Tell `changed` whenever a structure or the pins change, under the
    /// sessions' lock: it must only hand the work on.
    pub fn on_structure(mut self, changed: Arc<dyn Fn() + Send + Sync>) -> Sessions {
        self.on_structure = Some(changed);
        self
    }

    /// Where every change is told.
    pub fn events(&self) -> &Arc<Events> {
        &self.events
    }

    /// Tell the events what session `id` is now (or that it is gone). Once
    /// the daemon has brought its terminals back, the panes of terminals it
    /// no longer has leave its tabs first.
    fn publish(&mut self, id: u64) {
        let bringing_back = self.bringing_back;
        let pruned = match self.by_id.get_mut(&id) {
            Some(s) if !bringing_back => s.prune(),
            _ => false,
        };
        match self.by_id.get(&id) {
            Some(s) => self.events.session(s.shape(&self.read_only, self.is_shared(id))),
            None => self.events.session_gone(id),
        }
        // Who is in it now, as people: a key, or the
        // machine's own socket.
        if let (Some(history), Some(s)) = (&self.history, self.by_id.get(&id)) {
            let people = s
                .members
                .values()
                .filter(|w| !matches!(w.person, crate::terminal::Person::Connection(_)))
                .map(|w| (w.told(crate::terminal::Person::Owner), w.role))
                .collect();
            history.people(id, &s.name, people);
        }
        if pruned {
            self.structure_changed();
        }
    }

    /// `ids` belong to sessions or terminals a restart may bring back:
    /// nothing new takes them.
    pub fn reserve(&mut self, ids: impl IntoIterator<Item = u64>) {
        self.reserved.extend(ids);
    }

    /// An id no session or terminal has or may come back with.
    fn fresh_id(&self) -> u64 {
        loop {
            let id = random_id();
            let taken = id == 0
                || self.reserved.contains(&id)
                || self.by_id.contains_key(&id)
                || self.by_id.values().any(|s| s.starting.contains(&id) || s.terminals.iter().any(|t| t.id() == id));
            if !taken {
                return id;
            }
        }
    }

    /// Every session in the order they were started, the empty ones being
    /// started included.
    pub fn iter(&self) -> impl Iterator<Item = &Session> {
        let mut all: Vec<&Session> = self.by_id.values().collect();
        all.sort_by_key(|s| s.created);
        all.into_iter()
    }

    /// The session with id `id`, if there is one.
    pub fn get(&self, id: u64) -> Option<&Session> {
        self.by_id.get(&id)
    }

    /// Every terminal, session by session, each in start order.
    pub fn terminals(&self) -> Vec<Arc<Terminal>> {
        self.iter().flat_map(|s| s.terminals.iter().cloned()).collect()
    }

    /// Every terminal whose program hasn't ended (running or unreachable):
    /// those in holders.
    pub fn running(&self) -> Vec<Arc<Terminal>> {
        self.terminals().into_iter().filter(|t| t.is_running()).collect()
    }

    /// The session called `name`.
    pub fn named(&self, name: &str) -> Option<&Session> {
        self.by_id.values().find(|s| s.name == name)
    }

    /// Every session as the sessions file keeps it, in order.
    pub fn records(&self) -> Vec<SessionRecord> {
        self.iter().map(Session::record).collect()
    }
}

/// A random 64-bit id: opaque (not a count, so it says nothing about other
/// sessions or terminals) and not a secret.
pub(crate) fn random_id() -> u64 {
    use std::io::Read as _;
    let mut bytes = [0u8; 8];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok() {
        return u64::from_ne_bytes(bytes);
    }
    // No /dev/urandom: a randomly keyed hash of the time and pid.
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    h.finish()
}

#[cfg(test)]
mod tests;
