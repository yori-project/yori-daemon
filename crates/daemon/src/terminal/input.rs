//! Keys and sizes from its watchers: input delivered only from those whose
//! person drives, the notices when input is taken again, and resizes.

use super::control::{How, driving_who};
use super::event::{Event, Notice, Told};
use super::{State, Terminal, unreachable_why};
use crate::link::InputTaken;
use anyhow::{Result, bail};
use std::time::Instant;
#[cfg(test)]
use tokio::sync::broadcast;

impl Terminal {
    /// Synchronize the fast-path lead gate from `state` (caller holds `state`).
    /// Keeps the active lead out of `state.nowhere` so a future loss of control
    /// starts a fresh `KeysGoNowhere` streak.
    pub(super) fn sync_lead(&self, state: &mut State) {
        let active = if state.unreachable || state.ended.is_some() {
            None
        } else {
            state.driver.and_then(|id| {
                state.nowhere.remove(&id);
                state.watchers.get(&id).cloned().map(|w| (id, w))
            })
        };
        self.lead.lock().unwrap().active = active;
    }

    /// Deliver `bytes` from connection `id` to the holder (caller holds `lead`
    /// so paste chunks never interleave with another caller).
    fn deliver_input(&self, id: u64, bytes: &[u8]) -> Result<()> {
        match self.link().input(self.holder_id, id, bytes) {
            InputTaken::Sent | InputTaken::StillRefused => Ok(()),
            // Only about this terminal, never why: another session's input
            // may count toward its holder's bound.
            InputTaken::Refused => Err(Told::InputStopped { address: self.address() }.into()),
            // Nothing stays refused, so nothing says "taken again" later:
            // a notice of its own, which a client shows until keys go again.
            InputTaken::RefusedOnce => Err(Told::InputRefusedOnce { address: self.address() }.into()),
        }
    }

    /// Hot path: if `id` is the current lead on a live, reachable terminal and
    /// still allowed to type, deliver directly without locking `state`.
    fn try_lead_input(&self, id: u64, bytes: &[u8]) -> Option<Result<()>> {
        let mut lead = self.lead.lock().unwrap();
        let (lead_id, watcher) = lead.active.as_ref()?;
        if *lead_id != id || !watcher.may_type(self.session()) {
            return None;
        }
        lead.typed_at = Some(Instant::now());
        Some(self.deliver_input(id, bytes))
    }

    /// Keys from connection `id`, for the program (D26): delivered if its
    /// person drives it and it may still (by its grant this moment, its
    /// connection not being closed: `Watcher::may_type`; another window
    /// of theirs leads from now on, the terminal taking its size, only if
    /// it may start driving, its key's trust not being changed:
    /// `Watcher::may_start_driving`), or if nobody drives it and it may
    /// start driving (it takes it, and the key is sent). Anyone else's go
    /// nowhere, which is not an error: their client says so. An error if
    /// it is unreachable (they can't be delivered, and the member should
    /// know).
    pub fn input(&self, id: u64, bytes: &[u8]) -> Result<()> {
        if let Some(res) = self.try_lead_input(id, bytes) {
            return res;
        }
        let mut state = self.state.lock().unwrap();
        if state.unreachable {
            bail!("{}; your input wasn't delivered", unreachable_why(&self.address()));
        }
        let session = self.session();
        let watcher = state.watchers.get(&id);
        if state.drives(id) && state.driver == Some(id) && watcher.is_some_and(|w| w.may_type(session)) {
            // The lead types.
        } else if state.drives(id) && watcher.is_some_and(|w| w.may_start_driving(session)) {
            self.lead(&mut state, id);
        } else if state.driver.is_none()
            && state.ended.is_none()
            && watcher.is_some_and(|w| w.may_start_driving(session))
        {
            self.hand_to(&mut state, id, How::FirstKey);
        } else {
            // Nowhere: said once per streak, as a value, so
            // a key that lost a race to take it is told too.
            if watcher.is_some() && state.nowhere.insert(id) {
                let driver = driving_who(&state);
                let _ = self.events.send(Event::Notice { to: id, notice: Notice::KeysGoNowhere { driver } });
            }
            return Ok(());
        }
        state.nowhere.remove(&id);
        // Lock order: `state` -> `lead` -> `Link.inner`.
        let mut lead = self.lead.lock().unwrap();
        lead.typed_at = Some(Instant::now());
        self.deliver_input(id, bytes)
    }

    /// Whether member `me` is owed the notice that its input is taken
    /// again, one never having reached its channel (dropped as it fell
    /// behind and was redrawn): said once.
    pub fn taken_again_owed(&self, me: u64) -> bool {
        self.link().taken_again_owed(self.holder_id, me)
    }

    /// Member `me`'s channel was sent the notice that its input is taken again.
    pub fn taken_again_sent(&self, me: u64) {
        self.link().taken_again_sent(self.holder_id, me);
    }

    /// Member `me`'s channel lost events (it fell further behind than the
    /// broadcast keeps): a keys-go-nowhere notice may have been among them,
    /// so its streak ends and its next key that goes nowhere is told again.
    pub fn nowhere_lost(&self, me: u64) {
        self.state.lock().unwrap().nowhere.remove(&me);
    }

    /// Its events, as a channel watching it is sent them. Tests only.
    #[cfg(test)]
    pub fn subscribe_for_tests(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Its input was being refused, and is taken again: tell members `told`
    /// (each connection whose input was refused meanwhile).
    pub fn input_taken_again(&self, told: &[u64]) {
        for &to in told {
            let _ = self.events.send(Event::Notice { to, notice: Notice::TakenAgain });
        }
    }

    /// How much of its driver's input waits to be written to its program
    /// (sent toward its holder, not yet written to its PTY): at most
    /// [`MAX_WAITING_INPUT`](crate::MAX_WAITING_INPUT), and the 6 bytes of a paste's end. For tests; in no protocol.
    #[doc(hidden)]
    pub fn input_waiting(&self) -> u64 {
        self.link().input_waiting(self.holder_id)
    }

    /// How many bytes of keys are held for it while the daemon reaches its
    /// holder again ([`Link::input`]): at most
    /// [`MAX_HELD_INPUT`](crate::link::MAX_HELD_INPUT), and the 6 bytes of a
    /// paste's end. For tests; in no protocol.
    #[doc(hidden)]
    pub fn input_held(&self) -> u64 {
        self.link().input_held(self.holder_id)
    }

    /// A member's window is now `cols` × `rows` (already held to the
    /// ceiling, [`held_size`]). Only the lead's size reaches the terminal:
    /// a resize from another connection of the person who drives it, while
    /// that one looks at it (a focused pane, a `yori attach` window), makes
    /// it the lead (D26). Every other member fits the driver's on their own
    /// device.
    pub fn resize(&self, id: u64, cols: u16, rows: u16) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let Some(member) = state.watchers.get_mut(&id) else { return Ok(()) };
        member.cols = cols;
        member.rows = rows;
        if state.driver == Some(id) {
            self.apply_size(&mut state, cols, rows);
            self.announce_locked(&mut state);
        } else if state.drives(id)
            && state.looking.contains(&id)
            && state.watchers.get(&id).is_some_and(|w| w.may_start_driving(self.session()))
        {
            self.lead(&mut state, id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
