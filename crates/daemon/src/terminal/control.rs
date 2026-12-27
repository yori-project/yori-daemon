//! Control (D26): who drives, taken, handed, given back or
//! released, what moved it, the lead whose size the terminal follows, and
//! everyone told.

use super::asks::take_asks;
use super::event::Event;
use super::people::{Person, Watcher, Who};
use super::watching::presence;
use super::{Seat, State, Terminal};
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_proto::AskOutcome;
use yori_proto::holder::ToHolder;
use yori_vt::{MAX_COLS, MAX_ROWS};

/// What moved control: [`yori_proto::ControlHow`], with
/// who did it as the daemon knows them.
#[derive(Clone, Debug)]
pub enum How {
    Took,
    Handed {
        by: Who,
    },
    HandedBack,
    FirstKey,
    Attached,
    Released,
    DriverLeft,
    /// `by`: the Owner who lowered them, where named (they are in the
    /// session); `owner`: an Owner did it.
    Lowered {
        by: Option<Who>,
        owner: bool,
    },
    Ended,
    /// `by`, an Owner of its session, took it into a private session of
    /// their own.
    TakenPrivate {
        by: Who,
    },
}

impl How {
    /// As the protocol says it to a connection of person `me`.
    pub fn told(&self, me: Person) -> yori_proto::ControlHow {
        use yori_proto::ControlHow as H;
        match self {
            How::Took => H::Took,
            How::Handed { by } => H::Handed { by: by.told(me) },
            How::HandedBack => H::HandedBack,
            How::FirstKey => H::FirstKey,
            How::Attached => H::Attached,
            How::Released => H::Released,
            How::DriverLeft => H::DriverLeft,
            How::Lowered { by, owner } => H::Lowered { by: by.as_ref().map(|w| w.told(me)), owner: *owner },
            How::Ended => H::Ended,
            How::TakenPrivate { by } => H::TakenPrivate { by: by.told(me) },
        }
    }
}

impl State {
    /// Its conversation, while its program runs (as [`Terminal::is_running`]).
    pub(super) fn running_conversation(&self) -> Option<yori_proto::Conversation> {
        (self.ended.is_none() && !self.exiting).then(|| self.conversation.clone()).flatten()
    }

    /// The person who drives it, if anyone does: the lead's.
    pub(super) fn driving(&self) -> Option<Person> {
        self.driver.and_then(|d| self.watchers.get(&d)).map(|w| w.person)
    }

    /// Connection `id` drives it: it watches it, and is of the person who
    /// drives it (D26).
    pub(super) fn drives(&self, id: u64) -> bool {
        let person = self.watchers.get(&id).map(|w| w.person);
        person.is_some() && person == self.driving()
    }

    /// Every connection that drives it, in the order they connected.
    pub(super) fn drivers(&self) -> Vec<u64> {
        self.watchers.keys().copied().filter(|id| self.drives(*id)).collect()
    }

    /// The person connection `id` is, if it watches.
    pub(super) fn person(&self, id: u64) -> Option<Person> {
        self.watchers.get(&id).map(|w| w.person)
    }
}

impl Terminal {
    /// Connection `id`, of the person who drives it, leads from now on:
    /// the terminal takes its size, and everyone is told.
    pub(super) fn lead(&self, state: &mut State, id: u64) {
        state.driver = Some(id);
        self.sync_lead(state);
        if let Some((cols, rows)) = state.watchers.get(&id).map(|w| (w.cols, w.rows)) {
            self.apply_size(state, cols, rows);
        }
        self.announce_locked(state);
    }

    /// Connection `id` takes control (an Owner, or anyone who may drive
    /// when nobody drives) or asks the person who drives it for it (an
    /// Editor, when someone else drives; anyone, with `ask_only`: the
    /// `drive.ask` action), the ask ending
    /// unanswered after `wait`. Their own person driving it
    /// already, it changes nothing (D26: every window of theirs types).
    /// Viewers are refused, and a refusal changes nothing.
    pub fn take_control(&self, id: u64, ask_only: bool, wait: Duration) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let watcher = state.watchers.get(&id).context("not attached to this terminal")?;
        let role = watcher.who.role;
        self.drivable(&state)?;
        if !role.can_drive() {
            bail!("viewers can't drive");
        }
        // Taking, asking (which a hand-over answers) and a first take all
        // start driving: never by a key its grant no longer lets drive,
        // nor while the daemon closes its connection or changes what its
        // key is trusted with.
        if !state.drives(id) {
            self.may_start_driving(watcher)?;
        }
        match state.driver {
            _ if state.drives(id) => {}
            Some(_) if role.is_owner() && !ask_only => self.hand_to(&mut state, id, How::Took),
            Some(_) => self.ask(&mut state, id, wait)?,
            None => self.hand_to(&mut state, id, How::Took),
        }
        Ok(())
    }

    /// Connection `id` stops driving, if its person drives it: nobody
    /// drives then, and every ask ends.
    pub fn release_control(&self, id: u64) {
        let mut state = self.state.lock().unwrap();
        if state.drives(id) {
            self.release(&mut state, How::Released);
        }
    }

    /// Nobody drives it from now on, `how`: every ask ends, both sides
    /// told.
    pub(super) fn release(&self, state: &mut State, how: How) {
        let drove = state.drivers();
        let from = driving_who(state);
        state.driver = None;
        self.sync_lead(state);
        self.revoke_mic_locked(state, yori_proto::mic::MicStopReason::ControlMoved);
        let ended = take_asks(state, |_| true);
        self.announce_locked(state);
        self.moved(state, from, how);
        self.tell_ended(state, ended.iter().map(|a| a.by), AskOutcome::Ended);
        self.withdrawn_from(&drove, ended.iter().map(|a| a.by), AskOutcome::Ended);
        self.schedule_asks(state);
    }

    /// Connection `id` hands control back, if its person drives it: to the
    /// person who drove before, if one of their connections watches it and may
    /// start driving now (guarded so it is never a key being taken away or
    /// changed), the one that looks at it if any; otherwise nobody drives, and
    /// every ask ends.
    pub fn hand_back(&self, id: u64) {
        let mut state = self.state.lock().unwrap();
        if !state.drives(id) {
            return;
        }
        let session = self.session();
        let back = state.drove_before.filter(|p| state.person(id) != Some(*p)).and_then(|before| {
            let theirs: Vec<u64> = state
                .watchers
                .iter()
                .filter(|(_, w)| w.person == before && w.may_start_driving(session))
                .map(|(id, _)| *id)
                .collect();
            theirs.iter().copied().find(|id| state.looking.contains(id)).or(theirs.first().copied())
        });
        match back {
            Some(to) if state.ended.is_none() => self.hand_to(&mut state, to, How::HandedBack),
            _ => self.release(&mut state, How::HandedBack),
        }
    }

    /// The driver (or an Owner watching it) hands control to `to`, who
    /// must watch it and may drive now (checked as it
    /// arrives). A refusal changes nothing.
    pub fn give_control(&self, id: u64, to: u64) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        self.drivable(&state)?;
        let giver = state.watchers.get(&id);
        let mine = state.drives(id) || giver.is_some_and(|m| m.who.role.is_owner());
        if !mine || !giver.is_some_and(|m| m.may_type(self.session())) {
            bail!("only the driver or an owner can hand over control");
        }
        match state.watchers.get(&to) {
            None => bail!("they aren't attached to this terminal"),
            Some(m) if !m.who.role.can_drive() => bail!("{} is a viewer", m.who.name),
            // Handed control starts their driving (or moves their lead):
            // checked as for a take.
            Some(m) => self.may_start_driving(m)?,
        }
        if state.drives(to) {
            self.lead(&mut state, to);
        } else {
            let by = state.watchers.get(&id).map(|w| w.who.clone()).context("not attached to this terminal")?;
            self.hand_to(&mut state, to, How::Handed { by });
        }
        Ok(())
    }

    /// Refused unless `w` may start driving now
    /// ([`Watcher::may_start_driving`]), saying why.
    fn may_start_driving(&self, w: &Watcher) -> Result<()> {
        if !w.may_drive(self.session()) {
            bail!("{} may no longer drive {}", w.who.name, self.address());
        }
        if !w.may_start_driving(self.session()) {
            bail!(
                "what {}'s key is trusted with is changing: they can't start driving {} now",
                w.who.name,
                self.address()
            );
        }
        Ok(())
    }

    /// Refused once its program has ended: nobody drives it from then on
    /// (nothing to type to, no PTY to resize), and a refusal changes nothing.
    fn drivable(&self, state: &State) -> Result<()> {
        if state.ended.is_some() {
            bail!("{} has ended: nobody can drive it", self.address());
        }
        Ok(())
    }

    /// Connection `id`'s person drives it from now on (taken, handed to
    /// them, or their first key while nobody drove), `id` leading. Their
    /// person's ask ends, handed, and so does that of anyone
    /// who may no longer drive, ended, both sides told (the connections
    /// that drove it before, `AskWithdrawn`); every other is put to them,
    /// its wait starting again, each asker told it moved.
    pub(super) fn hand_to(&self, state: &mut State, id: u64, how: How) {
        let drove = state.drivers();
        let from = driving_who(state);
        state.driver = Some(id);
        self.sync_lead(state);
        if state.mic_holder.is_some_and(|h| !state.drives(h)) {
            self.revoke_mic_locked(state, yori_proto::mic::MicStopReason::ControlMoved);
        }
        let who = state.person(id);
        let handed = take_asks(state, |a| Some(a.who) == who);
        let ended = self.drop_asks_of_those_who_may_not_drive(state);
        let now = Instant::now();
        for a in &mut state.asks {
            a.since = now;
        }
        let (cols, rows) = state.watchers.get(&id).map(|m| (m.cols, m.rows)).unwrap_or((80, 24));
        self.apply_size(state, cols, rows);
        self.announce_locked(state);
        self.moved(state, from, how);
        self.tell_ended(state, handed.iter().map(|a| a.by), AskOutcome::Handed);
        self.withdrawn_from(&drove, handed.iter().map(|a| a.by), AskOutcome::Handed);
        self.tell_ended(state, ended.iter().copied(), AskOutcome::Ended);
        self.withdrawn_from(&drove, ended, AskOutcome::Ended);
        self.tell_ended(state, state.asks.iter().map(|a| a.by), AskOutcome::Moved { to: id });
        for to in state.drivers() {
            self.readdress_asks(state, to);
        }
        self.schedule_asks(state);
    }

    pub(super) fn apply_size(&self, state: &mut State, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS));
        // The PTY can't be resized while unreachable, so neither is the
        // screen; an exited terminal has no PTY, and keeps its last screen.
        if state.screen.size() == (cols, rows) || state.unreachable || state.ended.is_some() {
            return;
        }
        // Whether or not it works, the screen may have changed (a failed
        // resize rebuilds it): no redraw built before is of it any more.
        state.resizes += 1;
        state.redraw = None;
        state.histories.clear();
        // The screen first: if it can't take the size, the PTY keeps the old
        // one too, so the program and the screen always agree.
        if state.screen.resize(cols, rows).is_err() {
            return;
        }
        // While the daemon reaches its holder again, the PTY is told once
        // it is reached, never through a connection that is gone.
        if !self.link().send_while_connected(ToHolder::Resize { id: self.holder_id, cols, rows }) {
            state.size_owed = true;
        }
    }

    /// Control moved from `from` (who drove, if anyone) to whoever drives
    /// now, `how`: who drove before is kept for a hand-back
    /// (gone once nobody drives), every streak of keys going nowhere ends,
    /// and every watcher is told, after the presence that shows it. One
    /// person's lead moving between their own windows isn't a move.
    pub(super) fn moved(&self, state: &mut State, from: Option<Who>, how: How) {
        let to = driving_who(state);
        if from.as_ref().map(|w| w.person) == to.as_ref().map(|w| w.person) {
            return;
        }
        state.drove_before = to.as_ref().and(from.as_ref()).map(|w| w.person);
        state.nowhere.clear();
        // Its session's history records the move as an Owner of the
        // machine is told it: every reader is one.
        // Not a private move's: no session's history records one.
        if let Some(history) = state.history.as_ref().filter(|_| !matches!(how, How::TakenPrivate { .. })) {
            let owner = Person::Owner;
            let moved = yori_proto::ControlMove {
                from: from.as_ref().map(|w| w.told(owner)),
                to: to.as_ref().map(|w| w.told(owner)),
                how: how.told(owner),
            };
            let Seat { session, name } = self.seat.lock().unwrap().clone();
            history.control(session, &name, self.id, &self.address(), moved);
        }
        let _ = self.events.send(Event::ControlMoved { from, to, how });
    }

    /// Tell everyone who is here, who drives and the size; and the events.
    pub(super) fn announce_locked(&self, state: &mut State) {
        self.publish(state);
        let _ = self.events.send(Event::Presence(Arc::new(presence(state))));
    }
}

/// Who leads it now, if anyone drives it.
pub(super) fn driving_who(state: &State) -> Option<Who> {
    state.driver.and_then(|d| state.watchers.get(&d)).map(|w| w.who.clone())
}
