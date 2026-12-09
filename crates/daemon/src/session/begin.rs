//! Where a terminal goes as it starts: a new session named after its
//! folder, a private session taken from a shared one, a session it joins,
//! or the session an adopted terminal belonged to.

use super::{FALLBACK_NAME, Kept, MAX_NAME, Session, Sessions};
use crate::state::TerminalEntry;
use crate::structure::body::{KeptTabs, SessionTabs};
use crate::structure::{self, Gone};
use crate::terminal::{Place, Terminal, Who};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

impl Sessions {
    /// `base`, or `base-2`, `base-3`…: the first no session is called.
    /// Only the machine's owner starts sessions, and it sees them all, so
    /// the suffix tells nobody about a session they can't see.
    fn unique(&self, base: &str) -> String {
        let free = |n: &str| self.by_id.values().all(|s| s.name != n);
        if free(base) {
            return base.to_string();
        }
        (2..).map(|n| format!("{base}-{n}")).find(|n| free(n)).unwrap_or_default()
    }

    /// Start a new session, named after `base` (its folder), whose first
    /// terminal, called `name` (or only numbered), is being started.
    /// Returns where that terminal goes. Until [`Sessions::started`] or
    /// [`Sessions::abandoned`], the session holds its name but isn't listed.
    pub fn begin_new(&mut self, base: &str, name: Option<&str>) -> Result<Place> {
        let name = name.map(checked_terminal_name).transpose()?;
        let session_name = self.unique(&clean_name(base));
        let id = self.fresh_id();
        let created = self.next_created;
        self.next_created += 1;
        let session = Session {
            id,
            created,
            name: session_name.clone(),
            terminals: Vec::new(),
            next_number: 2,
            starting: BTreeSet::new(),
            members: BTreeMap::new(),
            held: Vec::new(),
            written: Vec::new(),
            tabs: Vec::new(),
            kept_tabs: KeptTabs::default(),
            gone: Gone::default(),
        };
        self.by_id.insert(id, session);
        let terminal = self.fresh_id();
        self.by_id.get_mut(&id).expect("just made").starting.insert(terminal);
        Ok(Place { session: id, session_name, id: terminal, number: 1, name })
    }

    /// A new session for a terminal of session `from` that its Owner takes
    /// private: named after it with the first free number
    /// (`api-2`), as [`Sessions::begin_new`] makes a name unique. Until
    /// [`Sessions::take_private`] or [`Sessions::abandoned`] it holds its
    /// name and id but isn't listed. Returns its id and name.
    pub fn begin_private(&mut self, from: u64) -> Result<(u64, String)> {
        let Some(s) = self.by_id.get(&from) else { bail!("the session ended meanwhile") };
        let name = self.unique(&s.name);
        let id = self.fresh_id();
        let created = self.next_created;
        self.next_created += 1;
        let session = Session {
            id,
            created,
            name: name.clone(),
            terminals: Vec::new(),
            next_number: 1,
            starting: BTreeSet::from([id]),
            members: BTreeMap::new(),
            held: Vec::new(),
            written: Vec::new(),
            tabs: Vec::new(),
            kept_tabs: KeptTabs::default(),
            gone: Gone::default(),
        };
        self.by_id.insert(id, session);
        Ok((id, name))
    }

    /// `moving` (a terminal, then its helpers) leave their session for
    /// session `to`, begun by [`Sessions::begin_private`], taken private by
    /// `by` (connection `mover`), in one step under this lock: their panes
    /// leave their old session's tabs, saying why; for each, control of it ends
    /// and every watcher who may not see `to` stops watching it; those who stay
    /// are `to`'s members; and the events are told once all are there, every
    /// subscriber who may see `to` hearing of it first. Each keeps its id,
    /// number and name. Returns, for each, the connections that no longer
    /// watch it; or why they can't move now (one left its session
    /// meanwhile).
    pub fn take_private(
        &mut self,
        moving: &[Arc<Terminal>],
        to: u64,
        by: &Who,
        mover: u64,
    ) -> Result<Vec<(Arc<Terminal>, Vec<u64>)>> {
        let Some(first) = moving.first() else { bail!("nothing to move") };
        let from = first.session();
        let Some(s) = self.by_id.get(&from) else { bail!("the session ended meanwhile") };
        if let Some(t) = moving.iter().find(|t| !s.terminals.iter().any(|x| Arc::ptr_eq(x, t))) {
            bail!("{} left its session meanwhile", t.address());
        }
        if !self.by_id.contains_key(&to) {
            bail!("the new session went meanwhile");
        }
        let s = self.by_id.get_mut(&from).expect("looked up above");
        s.terminals.retain(|x| !moving.iter().any(|t| Arc::ptr_eq(x, t)));
        // Their panes leave their tabs, as removed terminals' do: an edit
        // naming one says where it went.
        let mut pruned = false;
        for t in moving {
            let (gone, why) = (t.id(), format!("its terminal {} was moved to a private session", t.address()));
            if let Some(tabs) = structure::prune(&s.tabs, |x| x != gone, &mut s.gone, |_| why.clone()) {
                s.tabs = tabs;
                pruned = true;
            }
        }
        let new = self.by_id.get_mut(&to).expect("looked up above");
        new.starting.remove(&to);
        for t in moving {
            new.next_number = new.next_number.max(t.number().saturating_add(1));
            let at = new.terminals.iter().position(|x| x.number() > t.number()).unwrap_or(new.terminals.len());
            new.terminals.insert(at, t.clone());
        }
        let name = new.name.clone();
        let (events, read_only) = (self.events.clone(), self.read_only.clone());
        let (from_shared, to_shared) = (self.shared.contains(&from), self.shared.contains(&to));
        let ids: Vec<u64> = moving.iter().map(|t| t.id()).collect();
        let told = by.told(crate::terminal::Person::Owner);
        let mut members = BTreeMap::new();
        let mut evicted = Vec::new();
        let last = moving.len() - 1;
        for (i, t) in moving.iter().enumerate() {
            let by_id = &mut self.by_id;
            let members = &mut members;
            let gone = t.move_to_private((to, &name), by, mover, |stayed| {
                members.extend(stayed.iter().map(|(id, w)| (*id, w.clone())));
                // Once the last is there, the events hear of them all.
                if i != last {
                    return;
                }
                if let Some(new) = by_id.get_mut(&to) {
                    new.members = members.clone();
                }
                if let (Some(old), Some(new)) = (by_id.get(&from), by_id.get(&to)) {
                    let (old, new) = (old.shape(&read_only, from_shared), new.shape(&read_only, to_shared));
                    events.taken_private(old, new, &ids, told.clone());
                }
            });
            evicted.push((t.clone(), gone));
        }
        // Each terminal's roster is its new session's members: those who
        // stay on any of them.
        if let Some(new) = self.by_id.get(&to) {
            new.tell_terminals(None);
        }
        // Who is in each now, for their histories.
        if let Some(history) = &self.history {
            for id in [from, to] {
                let Some(s) = self.by_id.get(&id) else { continue };
                let people = s
                    .members
                    .values()
                    .filter(|w| !matches!(w.person, crate::terminal::Person::Connection(_)))
                    .map(|w| (w.told(crate::terminal::Person::Owner), w.role))
                    .collect();
                history.people(id, &s.name, people);
            }
        }
        if pruned {
            self.structure_changed();
        }
        Ok(evicted)
    }

    /// Another terminal is being started in session `id`, called `name` (or
    /// only numbered). Returns where it goes.
    pub fn begin_in(&mut self, id: u64, name: Option<&str>) -> Result<Place> {
        let Some(s) = self.by_id.get(&id) else { bail!("the session ended meanwhile") };
        let name = match name {
            Some(n) => {
                let n = checked_terminal_name(n)?;
                if s.taken(&n) {
                    bail!("{} already has a terminal called {n:?}", s.name);
                }
                Some(n)
            }
            None => None,
        };
        let terminal = self.fresh_id();
        let s = self.by_id.get_mut(&id).expect("looked up above");
        let number = s.next_number;
        s.next_number += 1;
        s.starting.insert(terminal);
        Ok(Place { session: id, session_name: s.name.clone(), id: terminal, number, name })
    }

    /// Where a terminal adopted after a restart goes: back in the session
    /// the state files kept, with its id, number and name (the session made
    /// again if no other terminal brought it back yet), or, with no record
    /// (a terminal of a build from before sessions), in a session of its own
    /// named after `fallback` (its holder's name for it).
    /// Also returns the kept entry its session held for it, if it did: its
    /// holder answered after all.
    pub fn begin_adopted(&mut self, kept: Option<&Kept>, fallback: &str) -> (Place, Option<TerminalEntry>) {
        let Some(k) = kept else {
            let base = fallback.split('/').next().unwrap_or_default();
            return (self.begin_new(base, None).expect("an unnamed terminal is never refused"), None);
        };
        self.kept_session(k);
        // One its session held comes back as itself.
        let held = self.take_held(k.id);
        let terminal_ids: BTreeSet<u64> =
            self.by_id.values().flat_map(|s| s.terminals.iter().map(|t| t.id())).collect();
        let id = if terminal_ids.contains(&k.id) || self.by_id.contains_key(&k.id) { self.fresh_id() } else { k.id };
        let s = self.by_id.get_mut(&k.session).expect("there or just made");
        let taken = k.number == 0
            || s.terminals.iter().any(|t| t.number() == k.number)
            || s.held.iter().any(|h| h.number == k.number);
        let number = if taken { s.next_number } else { k.number };
        s.next_number = s.next_number.max(number + 1);
        let name = k.name.clone().filter(|n| !s.taken(n));
        s.starting.insert(id);
        (Place { session: s.id, session_name: s.name.clone(), id, number, name }, held)
    }

    /// The session `k` names, made again (with its name and where it came
    /// in the sessions file) if nothing brought it back yet.
    pub(super) fn kept_session(&mut self, k: &Kept) {
        if self.by_id.contains_key(&k.session) {
            return;
        }
        let name = self.unique(&k.session_name);
        let SessionTabs { shown: tabs, kept: kept_tabs } = self.waiting_tabs.remove(&k.session).unwrap_or_default();
        self.next_created = self.next_created.max(k.rank.saturating_add(1));
        let session = Session {
            id: k.session,
            created: k.rank,
            name,
            terminals: Vec::new(),
            next_number: 1,
            starting: BTreeSet::new(),
            members: BTreeMap::new(),
            held: Vec::new(),
            written: Vec::new(),
            tabs,
            kept_tabs,
            gone: Gone::default(),
        };
        self.by_id.insert(k.session, session);
    }
}

/// The name a session started in `folder` takes (before it is made
/// unique): the name of the repository it is in (the nearest folder above
/// it, itself included, with a `.git`), else the folder's own name. Looks
/// at the file system: call it off the async threads.
pub fn automatic_base(folder: Option<&Path>) -> String {
    let Some(folder) = folder else { return FALLBACK_NAME.into() };
    let named = folder.ancestors().find(|a| a.join(".git").exists()).unwrap_or(folder);
    match named.file_name() {
        Some(name) => clean_name(&name.to_string_lossy()),
        None => FALLBACK_NAME.into(),
    }
}

/// `name` as a session's name can use it: no `/` or control characters,
/// not starting with `#` (ids do), at most [`MAX_NAME`] characters, never
/// blank.
pub(super) fn clean_name(name: &str) -> String {
    let clean: String =
        name.chars().filter(|c| !c.is_control()).map(|c| if c == '/' { '-' } else { c }).take(MAX_NAME).collect();
    let clean = clean.trim().trim_start_matches('#').trim();
    if clean.is_empty() { FALLBACK_NAME.into() } else { clean.into() }
}

/// A name a terminal is given when it starts, trimmed: never blank, a
/// number (it would read as another terminal's number), or starting with
/// `#` (it would read as an id); no `/` or control characters.
fn checked_terminal_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a terminal name can't be blank");
    }
    if name.contains('/') {
        bail!("a terminal name can't have a / in it: {name:?}");
    }
    if name.chars().any(char::is_control) {
        bail!("a terminal name can't have control characters in it: {name:?}");
    }
    if name.chars().count() > MAX_NAME {
        bail!("a terminal name is at most {MAX_NAME} characters");
    }
    if name.starts_with('#') {
        bail!("a terminal name can't start with #: {name} reads as an id");
    }
    if name.chars().all(|c| c.is_ascii_digit()) {
        bail!("a terminal name can't be a number: {name} reads as the terminal numbered {name}");
    }
    Ok(name.into())
}
