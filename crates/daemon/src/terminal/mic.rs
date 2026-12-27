//! Per-terminal microphone authority inside [`Terminal`] (M10i Q3–Q4).
//!
//! Enforces driving rules (Owners and driving Editors only; Viewers and
//! non-driving Editors refused; Owners never silently steal driving from
//! another driver), tracks `control_generation`, updates `Present::mic`
//! presence, and emits `Event::MicStopped` / `Event::MicRecording`.

use super::control::How;
use super::event::Event;
use super::people::Who;
use super::{MicRevoked, Seat, State, Terminal};
use anyhow::{Context as _, Result, bail};
use yori_proto::mic::MicStopReason;

/// Outcome of claiming the live microphone slot on a terminal.
pub struct ClaimedMic {
    pub terminal_id: u64,
    pub control_generation: u64,
    /// Previous window of the same person that lost the mic (sent `TakenOver`).
    pub displaced_conn: Option<u64>,
    pub session_id: u64,
    pub session_name: String,
    pub address: String,
    pub who: Who,
}

impl Terminal {
    /// Register a callback invoked whenever an active microphone stream is revoked.
    pub fn set_mic_revoked(&self, callback: MicRevoked) {
        *self.on_mic_revoked.lock().unwrap() = Some(callback);
    }
    /// Attempt to claim the live microphone slot for connection `conn_id`.
    ///
    /// Rules (M10i Q4):
    /// - Terminal must be running and spawned with `mic_ready`.
    /// - Caller must be attached (`watchers`) and allowed to drive (Owner or Editor).
    /// - If nobody drives yet, caller claims driving (same rule as first keystroke).
    /// - If another person drives, refuse (never silently steal driving).
    /// - If another connection of the same driving person holds the mic, take over
    ///   and return `displaced_conn` so the daemon revokes the previous stream.
    pub fn claim_mic(&self, conn_id: u64) -> Result<ClaimedMic> {
        let mut state = self.state.lock().unwrap();
        if state.ended.is_some() {
            bail!("{} has ended: nobody can pass a microphone to it", self.address());
        }
        if !state.mic_ready {
            bail!("{} was started before microphone support — start a new terminal", self.address());
        }
        let watcher = state.watchers.get(&conn_id).context("not attached to this terminal")?.clone();
        if !watcher.who.role.can_drive() {
            bail!("viewers can't pass a microphone");
        }
        let session = self.session();
        if !watcher.may_type(session) {
            bail!("{} may no longer drive {}", watcher.who.name, self.address());
        }
        if state.driver.is_none() {
            if !watcher.may_start_driving(session) {
                bail!(
                    "what {}'s key is trusted with is changing: can't drive {} now",
                    watcher.who.name,
                    self.address()
                );
            }
            self.hand_to(&mut state, conn_id, How::Took);
        } else if !state.drives(conn_id) {
            bail!("someone else drives {} — take or ask for control first", self.address());
        }

        let displaced_conn = state.mic_holder.filter(|&prev| prev != conn_id);
        state.mic_holder = Some(conn_id);
        state.control_generation = state.control_generation.wrapping_add(1);
        let control_generation = state.control_generation;
        if let Some(prev) = displaced_conn {
            let _ = self.events.send(Event::MicStopped { to: prev, reason: MicStopReason::TakenOver });
        }
        self.announce_locked(&mut state);
        let Seat { session: session_id, name: session_name } = self.seat.lock().unwrap().clone();
        Ok(ClaimedMic {
            terminal_id: self.id,
            control_generation,
            displaced_conn,
            session_id,
            session_name,
            address: self.address(),
            who: watcher.who,
        })
    }

    /// Release the live microphone slot if `conn_id` currently holds it.
    /// Returns `true` if `conn_id` was holding it.
    pub fn release_mic(&self, conn_id: u64) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.mic_holder != Some(conn_id) {
            return false;
        }
        state.mic_holder = None;
        state.control_generation = state.control_generation.wrapping_add(1);
        self.announce_locked(&mut state);
        true
    }

    /// Revoke any active microphone stream on this terminal (e.g. helper crash,
    /// stream lost, terminal exit, or control move). Returns the connection id
    /// that held it, if any.
    pub fn revoke_mic(&self, reason: MicStopReason) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        self.revoke_mic_locked(&mut state, reason)
    }

    /// Revoke the microphone stream only if `conn_id` currently holds it.
    pub fn revoke_mic_if(&self, conn_id: u64, reason: MicStopReason) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        if state.mic_holder != Some(conn_id) {
            return None;
        }
        self.revoke_mic_locked(&mut state, reason)
    }

    /// Connection id currently holding the live microphone, if any.
    pub fn mic_holder(&self) -> Option<u64> {
        self.state.lock().unwrap().mic_holder
    }

    /// Internal locked revocation helper called whenever `state.driver` changes,
    /// a watcher detaches, or the terminal ends.
    pub(super) fn revoke_mic_locked(&self, state: &mut State, reason: MicStopReason) -> Option<u64> {
        state.control_generation = state.control_generation.wrapping_add(1);
        let holder = state.mic_holder.take()?;
        let _ = self.events.send(Event::MicStopped { to: holder, reason });
        self.announce_locked(state);
        if let Some(cb) = self.on_mic_revoked.lock().unwrap().clone() {
            cb(self.id);
        }
        Some(holder)
    }

    /// Current control generation (monotonically bumped on control/mic transitions).
    pub fn control_generation(&self) -> u64 {
        self.state.lock().unwrap().control_generation
    }

    /// Update whether `yori mic` reports at least one uncorked capture stream
    /// open on this terminal, notifying attached `"mic"`-capable clients.
    pub fn set_mic_recording(&self, recording: bool) {
        let mut state = self.state.lock().unwrap();
        if state.mic_recording == recording {
            return;
        }
        state.mic_recording = recording;
        let _ = self.events.send(Event::MicRecording { recording });
    }

    pub fn mic_recording(&self) -> bool {
        self.state.lock().unwrap().mic_recording
    }
}
