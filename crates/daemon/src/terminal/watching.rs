//! Watching: a member attaching and detaching, who is here, who looks and
//! who drives, and a member who fell behind redrawn.

use super::asks::take_asks;
use super::control::How;
use super::event::{Event, Joining, Resync};
use super::people::{Keyed, Person, Watcher, Who};
use super::{State, Terminal};
use anyhow::{Result, anyhow};
use std::collections::BTreeMap;
use std::sync::Arc;
use yori_proto::{AskOutcome, Presence, Present};

/// A terminal's presence as it is now, and the person each member in it is
/// (D26), so each receiver is told who among them is its own person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub presence: Presence,
    persons: BTreeMap<u64, Person>,
}

impl Seen {
    /// As connection `me_id`, of person `me`, is told it: `you` on each
    /// member of its own person.
    pub fn to(&self, me_id: u64, me: Person) -> Presence {
        let mut p = self.presence.clone();
        for m in &mut p.members {
            m.you = m.id == me_id || self.persons.get(&m.id) == Some(&me);
        }
        p
    }
}

impl Terminal {
    /// Member `id` attaches it: they watch it from now on. Returns the
    /// screen (the redraw of its current state, shared with everyone else
    /// who attaches or falls behind at that state), the terminal's size,
    /// whether the screen is approximate and whether the terminal is
    /// unreachable, and its events. If they may drive and nobody drives it,
    /// they drive it, and the terminal takes their size (its lead, D26); if
    /// their person drives it already (another window of this machine's
    /// owners, or of the same member), they drive it too, and the size
    /// stays the lead's until they type or resize. Anyone else watches.
    ///
    /// If the screen is too big to send in one message, this is undone
    /// (watchers, driver and size as they were) and is an error.
    /// With `history`, the newest that many lines of its history too, of
    /// the same state as the redraw.
    #[allow(clippy::too_many_arguments)]
    pub fn watch(
        &self,
        id: u64,
        who: Who,
        person: Person,
        keyed: Option<Keyed>,
        cols: u16,
        rows: u16,
        history: Option<usize>,
    ) -> Result<Joining> {
        let mut state = self.state.lock().unwrap();
        let (driver, (old_cols, old_rows)) = (state.driver, state.screen.size());
        let joining = Watcher { who, person, keyed, cols, rows };
        // Nobody starts driving a terminal whose program has ended: there is
        // nothing to type to, nor a PTY to resize.
        let leads = state.ended.is_none() && state.driver.is_none() && joining.may_start_driving(self.session());
        state.watchers.insert(id, joining);
        if leads {
            state.driver = Some(id);
            self.sync_lead(&mut state);
            self.apply_size(&mut state, cols, rows);
        }
        match state.redraw() {
            Ok(screen) => {
                let history = history.map(|lines| state.history(lines));
                let events = self.events.subscribe();
                // Under the lock, before any output at a new size can
                // follow: everyone (the joiner too, after `Attached`)
                // learns who is here and the size first.
                self.announce_locked(&mut state);
                if leads {
                    self.moved(&mut state, None, How::Attached);
                }
                // Another window of the person asked: it hears of the asks
                // made of them, as their other windows did.
                if !leads && state.drives(id) {
                    for a in &state.asks {
                        let _ = self.events.send(Event::ControlRequested { by: a.by, to: id });
                    }
                }
                Ok(Joining {
                    screen,
                    history,
                    size: state.screen.size(),
                    approximate: state.approximate.is_some(),
                    unreachable: state.unreachable,
                    ended: state.ended,
                    agent: Terminal::agent_status(&state),
                    input_mode: state.input_mode,
                    mic_recording: state.mic_recording,
                    events,
                })
            }
            Err(e) => {
                state.watchers.remove(&id);
                state.driver = driver;
                self.sync_lead(&mut state);
                self.apply_size(&mut state, old_cols, old_rows);
                Err(anyhow!("{e}"))
            }
        }
    }

    /// How many redraws this terminal's screen has been built into: one per
    /// screen state that someone needed, however many needed it.
    pub fn redraws_built(&self) -> u64 {
        self.state.lock().unwrap().redraws_built
    }

    /// How many histories of this terminal's screen were built: one per
    /// screen state and size of history (one of [`HISTORY_SIZES`]) someone asked for.
    pub fn histories_built(&self) -> u64 {
        self.state.lock().unwrap().histories_built.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Who is here, who drives and the size, now.
    pub fn presence(&self) -> Seen {
        presence(&self.state.lock().unwrap())
    }

    /// For a member who fell behind: the redraw of the screen as it is now
    /// (or why there can't be one: too big to send), never the output they
    /// missed; who is here, who drives and the size now (the presences
    /// they missed are dropped too); whether the screen is approximate; and
    /// the events after it, all taken under one lock. Members who fall
    /// behind at the same state share one redraw. `None` once connection
    /// `me` no longer watches it (taken into a private session it may not
    /// see): nothing more of it is for them.
    pub fn resync(&self, me: u64) -> Option<Resync> {
        let mut state = self.state.lock().unwrap();
        if !state.watchers.contains_key(&me) {
            return None;
        }
        Some(Resync {
            screen: state.redraw(),
            presence: presence(&state),
            approximate: state.approximate.is_some(),
            ended: state.ended,
            agent: Terminal::agent_status(&state),
            input_mode: state.input_mode,
            mic_recording: state.mic_recording,
            events: self.events.subscribe(),
        })
    }

    /// Member `id` detaches it (its channel closed, they left the session,
    /// their connection dropped, or the daemon closed their channels):
    /// they no longer watch it. If it was their person's last connection
    /// driving it, nobody drives it then, and nothing is held for anyone
    /// (D26): the first who may drive to attach it, type into it or take
    /// it drives it. If another connection of their person still watches
    /// it, that one leads, and the terminal takes its size.
    pub fn unwatch(&self, id: u64) {
        let mut state = self.state.lock().unwrap();
        let Some(gone) = state.watchers.remove(&id) else { return };
        // Told nothing more of its input (lock order: terminal, then link).
        self.link().forget_member(self.holder_id, id);
        state.looking.remove(&id);
        state.nowhere.remove(&id);
        if state.mic_holder == Some(id) {
            self.revoke_mic_locked(&mut state, yori_proto::mic::MicStopReason::StreamLost);
        }
        // Their ask goes with them: the driver's card goes.
        let withdrawn = !take_asks(&mut state, |a| a.by == id).is_empty();
        let mut ended = Vec::new();
        let mut left = None;
        if state.driver == Some(id) {
            // Another window of theirs takes the lead: the newest.
            let next = state.watchers.iter().rev().find(|(_, w)| w.person == gone.person).map(|(id, _)| *id);
            state.driver = next;
            self.sync_lead(&mut state);
            match next.and_then(|n| state.watchers.get(&n)).map(|w| (w.cols, w.rows)) {
                Some((cols, rows)) => self.apply_size(&mut state, cols, rows),
                // Nobody drives now: nobody is left to ask.
                None => {
                    ended = take_asks(&mut state, |_| true);
                    left = Some(gone.who.clone());
                }
            }
        }
        self.announce_locked(&mut state);
        if let Some(gone) = left {
            self.moved(&mut state, Some(gone), How::DriverLeft);
        }
        if withdrawn {
            self.withdrawn(&state, id, AskOutcome::Ended);
        }
        self.tell_ended(&state, ended.iter().map(|a| a.by), AskOutcome::Ended);
        self.schedule_asks(&mut state);
    }

    /// Member `id`'s client says whether they look at it now. Taken only while
    /// they watch it; a change tells its watchers (`Presence`) and nothing
    /// else: never the events, so who looks where never reaches anyone who
    /// doesn't watch it. Returns whether it changed anything.
    pub fn set_looking(&self, id: u64, looking: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        if !state.watchers.contains_key(&id) {
            return false;
        }
        let changed = if looking { state.looking.insert(id) } else { state.looking.remove(&id) };
        if changed {
            let _ = self.events.send(Event::Presence(Arc::new(presence(&state))));
        }
        changed
    }
}

/// The session's members (and anyone watching, should the session not
/// have said yet), whether each watches, drives (D26: each connection of
/// the person who drives it), looks at and asks for it, who leads and the
/// size, as `state` has them.
pub(super) fn presence(state: &State) -> Seen {
    let (cols, rows) = state.screen.size();
    let mut who: BTreeMap<u64, &Who> = state.roster.iter().map(|(id, w)| (*id, w)).collect();
    for (id, w) in &state.watchers {
        who.entry(*id).or_insert(&w.who);
    }
    let persons = who.iter().map(|(id, w)| (*id, w.person)).collect();
    let members = who
        .into_iter()
        .map(|(id, w)| Present {
            id,
            name: w.name.clone(),
            fingerprint: w.fingerprint,
            role: w.role,
            watching: state.watchers.contains_key(&id),
            driving: state.drives(id),
            looking: state.looking.contains(&id) && state.watchers.contains_key(&id),
            // Per person, as `driving` (D26): each window of the asker's.
            asking: state.person(id).is_some_and(|p| state.asks.iter().any(|a| a.who == p)),
            // Each receiver's own (`Seen::to`).
            you: false,
            // Only on the window that asked, in the order asks were made.
            ask_order: state.asks.iter().position(|a| a.by == id).and_then(|i| u32::try_from(i).ok()),
            mic: state.mic_holder == Some(id),
        })
        .collect();
    Seen { presence: Presence { members, driver: state.driver, cols, rows }, persons }
}
