//! Terminals entering and leaving the list: started, abandoned, exited
//! (each session keeping at most its bound of exited ones), lost or
//! removed, and the kept terminals a session holds while they aren't
//! listed.

use super::{Kept, Sessions};
use crate::state::TerminalEntry;
use crate::structure;
use crate::structure::body::SessionTabs;
use crate::terminal::{Ending, Terminal};
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_proto::MAX_EXITED;

impl Sessions {
    /// The kept terminal `entry` of the session `k` names isn't listed now
    /// (its holder isn't answering yet): the session holds it, so it comes
    /// back with its number and name.
    pub fn hold(&mut self, k: &Kept, entry: TerminalEntry) {
        self.kept_session(k);
        let s = self.by_id.get_mut(&k.session).expect("there or just made");
        s.next_number = s.next_number.max(entry.number.saturating_add(1));
        s.held.retain(|h| h.id != entry.id);
        s.held.push(entry);
    }

    /// Each start under way, said by the session it is in: a terminal not
    /// listed yet, which a holder of this build's runs once it starts.
    pub fn starting(&self) -> Vec<String> {
        let each = |s: &super::Session| {
            s.starting.iter().map(|_| format!("a terminal starting in {}", s.name)).collect::<Vec<_>>()
        };
        self.by_id.values().flat_map(each).collect()
    }

    /// Every terminal a session holds, with that session's id, name and
    /// where it comes in listings.
    pub fn held(&self) -> Vec<(u64, String, u64, TerminalEntry)> {
        self.by_id.values().flat_map(|s| s.held.iter().map(|e| (s.id, s.name.clone(), s.created, e.clone()))).collect()
    }

    /// Take out the held terminals `which` picks (their holder is gone, or
    /// answered without them): they never come back. A session left with
    /// nothing is removed. Returns their addresses.
    pub fn release_held(&mut self, which: impl Fn(&TerminalEntry) -> bool) -> Vec<String> {
        let mut released = Vec::new();
        let ids: Vec<u64> = self.by_id.keys().copied().collect();
        for id in ids {
            let Some(s) = self.by_id.get_mut(&id) else { continue };
            let before = released.len();
            s.held.retain(|e| {
                let go = which(e);
                if go {
                    let which = e.name.clone().unwrap_or_else(|| e.number.to_string());
                    released.push(format!("{}/{which}", s.name));
                }
                !go
            });
            // Held terminals aren't listed, and a session with nothing
            // else wasn't either: nothing to tell the events.
            if released.len() != before {
                self.remove_if_empty(id);
            }
        }
        released
    }

    /// The kept terminal `id`, if a session holds it, taken out: it is
    /// listed again, or coming back.
    pub fn take_held(&mut self, id: u64) -> Option<TerminalEntry> {
        let s = self.by_id.values_mut().find(|s| s.held.iter().any(|h| h.id == id))?;
        let at = s.held.iter().position(|h| h.id == id)?;
        Some(s.held.remove(at))
    }

    /// Exit orders up to `order` were given (by an earlier daemon): the
    /// next terminal to exit comes after them.
    pub fn exits_after(&mut self, order: u64) {
        self.next_exit = self.next_exit.max(order.saturating_add(1));
    }

    /// The terminal begun at its place started: it is in its session now.
    pub fn started(&mut self, terminal: Arc<Terminal>) {
        let id = terminal.session();
        let Some(s) = self.by_id.get_mut(&id) else { return };
        s.starting.remove(&terminal.id());
        s.written.retain(|e| e.id != terminal.id());
        terminal.set_roster(&s.members, None);
        let at = s.terminals.iter().position(|t| t.number() > terminal.number()).unwrap_or(s.terminals.len());
        // It tells the events what it is from now on; then it is listed.
        terminal.publish_to(self.events.clone(), self.history.clone());
        s.terminals.insert(at, terminal);
        self.publish(id);
    }

    /// Terminal `entry`, begun in session `id`, is written down before its
    /// start: kept with the session until it is listed or refused.
    pub fn written_down(&mut self, id: u64, entry: TerminalEntry) {
        if let Some(s) = self.by_id.get_mut(&id) {
            s.written.retain(|e| e.id != entry.id);
            s.written.push(entry);
        }
    }

    /// Terminal `id`, written down before its start, wasn't started: no
    /// session keeps it any more.
    pub fn unwritten(&mut self, id: u64) {
        for s in self.by_id.values_mut() {
            s.written.retain(|e| e.id != id);
        }
    }

    /// The start of `place` (the id its terminal was to take; a private
    /// session's own id) begun in session `id` was given up: a session left
    /// with no terminals is removed. Nothing changes for a start already
    /// listed or given up. Whether this gave it up.
    pub fn abandoned(&mut self, id: u64, place: u64) -> bool {
        if !self.by_id.get_mut(&id).is_some_and(|s| s.starting.remove(&place)) {
            return false;
        }
        self.remove_if_empty(id);
        self.publish(id);
        true
    }

    /// The terminal is gone (it exited, or was lost). Its session is
    /// removed once it has no terminals left. Returns whether it was here.
    pub fn remove(&mut self, terminal: &Arc<Terminal>) -> bool {
        self.remove_noting(terminal, None)
    }

    /// As [`Sessions::remove`], `by` (as the event log keeps people)
    /// having removed it: its removal names them. Noted only if it is here
    /// to remove, so a removal that lost a race leaves nothing behind.
    pub fn remove_by(&mut self, terminal: &Arc<Terminal>, by: yori_proto::Person) -> bool {
        self.remove_noting(terminal, Some(by))
    }

    fn remove_noting(&mut self, terminal: &Arc<Terminal>, by: Option<yori_proto::Person>) -> bool {
        let id = terminal.session();
        let Some(s) = self.by_id.get_mut(&id) else { return false };
        let before = s.terminals.len();
        s.terminals.retain(|t| !Arc::ptr_eq(t, terminal));
        let removed = s.terminals.len() != before;
        let mut pruned = false;
        if removed {
            // It tells the events nothing more; then it leaves the listing.
            terminal.unpublish();
            // Its pane leaves its tab, saying why.
            let why = match terminal.ending() {
                Some(Ending::Exited(_)) => format!("its terminal {} was removed", terminal.address()),
                _ => format!("its terminal {} was lost", terminal.address()),
            };
            let gone = terminal.id();
            if let Some(by) = by {
                self.events.removing(gone, by);
            }
            if let Some(tabs) = structure::prune(&s.tabs, |t| t != gone, &mut s.gone, |_| why.clone()) {
                s.tabs = tabs;
                pruned = true;
            }
        }
        self.remove_if_empty(id);
        self.publish(id);
        if pruned {
            self.structure_changed();
        }
        removed
    }

    /// The terminal's program exited (its listing says so): it stays
    /// listed, the latest to have exited. A session with
    /// more than [`MAX_EXITED`] exited terminals then removes those that
    /// exited first, which are returned.
    pub fn exited(&mut self, terminal: &Arc<Terminal>) -> Vec<Arc<Terminal>> {
        match terminal.exit_order() {
            Some(order) => self.exits_after(order),
            None => {
                terminal.set_exit_order(self.next_exit);
                self.next_exit += 1;
            }
        }
        self.trim(terminal.session())
    }

    /// Session `id` keeps at most [`MAX_EXITED`] exited terminals: those
    /// past it that exited first are removed, and returned.
    fn trim(&mut self, id: u64) -> Vec<Arc<Terminal>> {
        let Some(s) = self.by_id.get(&id) else { return Vec::new() };
        let mut exited: Vec<(u64, Arc<Terminal>)> = s
            .terminals
            .iter()
            .filter(|t| matches!(t.ending(), Some(Ending::Exited(_))))
            .map(|t| (t.exit_order().unwrap_or(0), t.clone()))
            .collect();
        exited.sort_by_key(|(order, _)| *order);
        let over = exited.len().saturating_sub(MAX_EXITED);
        let gone: Vec<Arc<Terminal>> = exited.into_iter().take(over).map(|(_, t)| t).collect();
        for t in &gone {
            self.remove(t);
        }
        gone
    }

    /// Every session keeps at most [`MAX_EXITED`] exited terminals (after a
    /// daemon has adopted and listed what it found): the removed ones.
    pub fn trim_all(&mut self) -> Vec<Arc<Terminal>> {
        let ids: Vec<u64> = self.by_id.keys().copied().collect();
        ids.into_iter().flat_map(|id| self.trim(id)).collect()
    }

    /// The terminal was lost (its holder died): it leaves the list. A kept
    /// one stays listed, `lost (kept)`, and comes back when the daemon
    /// next starts; it is removed (or no longer
    /// kept) like an exited one. Returns whether it left the list.
    pub fn lost(&mut self, terminal: &Arc<Terminal>) -> bool {
        if terminal.keep() {
            return false;
        }
        self.remove(terminal)
    }

    /// Session `id` leaves the list once nothing is in it: its tabs wait,
    /// written back as they were, and the daemon is told. Whether it ended
    /// is the daemon's to decide ([`Sessions::forget_waiting_tabs`]): it may
    /// still be there, as a later release's.
    fn remove_if_empty(&mut self, id: u64) {
        let empty = |s: &super::Session| s.terminals.is_empty() && s.starting.is_empty() && s.held.is_empty();
        if !self.by_id.get(&id).is_some_and(empty) {
            return;
        }
        let Some(s) = self.by_id.remove(&id) else { return };
        if !s.tabs.is_empty() || !s.kept_tabs.is_empty() {
            self.waiting_tabs.insert(id, SessionTabs { shown: s.tabs, kept: s.kept_tabs });
        }
        if let Some(removed) = &self.on_removed {
            removed(id);
        }
    }

    /// The running terminals to end for `KillAll` in session `id` (those
    /// that already ended are left as they are), decided under
    /// the lock this is called with, all or none: refused while a terminal
    /// is being started in it (it would be left out), or if `may` refuses
    /// any of them. The caller ends them before letting go of the lock.
    pub fn ending_all(&self, id: u64, may: impl Fn(&Terminal) -> Result<()>) -> Result<Vec<Arc<Terminal>>> {
        let Some(s) = self.by_id.get(&id) else { bail!("the session ended meanwhile") };
        if !s.starting.is_empty() {
            bail!("a terminal is being started in {}: end them all once it has started", s.name);
        }
        let running: Vec<Arc<Terminal>> = s.terminals.iter().filter(|t| t.is_running()).cloned().collect();
        for t in &running {
            may(t)?;
        }
        Ok(running)
    }
}
