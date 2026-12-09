//! Re-add holds: a device
//! the relay marks behind on its own report of "can't follow" is held
//! back from being let in again: its key packages are given to no asker,
//! and it isn't listed as waiting until its hold ends, so no add, a
//! person's or a client's own, lets it in. The first hold is a minute,
//! each next twice the last, at most an hour; the wait goes back to a
//! minute once the device takes something past the welcome that let it
//! in. Every report lengthens the hold. A `Commit` report's lengthening
//! is undone only once two or more devices reported that same commit
//! (the signer note fired), as a bad committer's victims are no faulty
//! homes: the device's next wait goes back to its value before that
//! report, and its current hold is cut to a minute from its start. What
//! undoes it is kept until the wait resets, so a late second report
//! still undoes it.
//!
//! A hold is kept as its wall-clock end and its own length: read back,
//! the time left is the end less now, at most its own length, so a clock
//! that jumps back makes no hold longer, and one that jumps forward ends
//! it early (a re-add sooner). Deciding only: the caller says when now is.

use crate::chat_relay::file_values::device;
use crate::wire::yori::files::m1 as wire;
use std::collections::{BTreeMap, BTreeSet};
use yori_proto::ChatDevice;

/// The first hold, in milliseconds: a minute (a test's short timers make
/// it seconds).
fn first_hold() -> u64 {
    millis(yori_proto::timers::get().chat_hold_first)
}

/// The longest hold, in milliseconds: an hour.
fn most_hold() -> u64 {
    millis(yori_proto::timers::get().chat_hold_most)
}

fn millis(of: std::time::Duration) -> u64 {
    u64::try_from(of.as_millis()).unwrap_or(u64::MAX)
}

/// Each device's re-add hold and what lengthens or undoes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Holds(BTreeMap<ChatDevice, ReAdd>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReAdd {
    /// How long its next hold is.
    next_wait: u64,
    hold: Option<Hold>,
    /// What undoes its last `Commit` report's lengthening, until the wait
    /// resets.
    undo: Option<Undo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hold {
    /// When it ends, in milliseconds since 1970 by the relay's clock.
    ends_at: u64,
    /// Its own length.
    length: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Undo {
    /// The epoch of the commit its last `Commit` report named.
    epoch: u64,
    /// Its next wait from before that report.
    wait_before: u64,
}

impl Holds {
    /// `device` reported it can't follow the chat at `now`, the epoch of
    /// the commit it couldn't take with it for a `Commit` report: held
    /// for its wait, and its next wait twice as long.
    pub fn hold(&mut self, device: ChatDevice, now: u64, commit: Option<u64>) {
        let readd = self.0.entry(device).or_insert(ReAdd { next_wait: first_hold(), hold: None, undo: None });
        let length = readd.next_wait;
        if let Some(epoch) = commit {
            readd.undo = Some(Undo { epoch, wait_before: readd.next_wait });
        }
        readd.hold = Some(Hold { ends_at: now.saturating_add(length), length });
        readd.next_wait = length.saturating_mul(2).min(most_hold());
    }

    /// The signer note fired for the commit made in `epoch`, which each of
    /// `reporters` reported: the lengthening its report made is undone.
    pub fn undo(&mut self, epoch: u64, reporters: &BTreeSet<ChatDevice>, now: u64) {
        for device in reporters {
            let Some(readd) = self.0.get_mut(device) else { continue };
            let Some(undo) = readd.undo.filter(|undo| undo.epoch == epoch) else { continue };
            readd.next_wait = undo.wait_before;
            readd.undo = None;
            readd.hold = readd.hold.and_then(|hold| {
                let undone = first_hold();
                let ends_at = hold.ends_at.saturating_sub(hold.length).saturating_add(undone);
                (ends_at > now).then_some(Hold { ends_at, length: undone })
            });
        }
    }

    /// Whether [`Holds::reset`] would change anything of `device`'s.
    pub fn would_reset(&self, device: &ChatDevice) -> bool {
        self.0.get(device).is_some_and(|readd| readd.next_wait != first_hold() || readd.undo.is_some())
    }

    /// `device` took something past the welcome that let it in: its wait
    /// goes back to a minute, and nothing is left to undo.
    pub fn reset(&mut self, device: &ChatDevice) {
        if let Some(readd) = self.0.get_mut(device) {
            readd.next_wait = first_hold();
            readd.undo = None;
        }
    }

    /// Whether anything is kept for a device `which` says.
    pub fn holds_any(&self, which: impl Fn(&ChatDevice) -> bool) -> bool {
        self.0.keys().any(which)
    }

    /// Nothing is kept for the devices `keep` doesn't say (they lost their
    /// role): their holds go with it.
    pub fn keep_only(&mut self, keep: impl Fn(&ChatDevice) -> bool) {
        self.0.retain(|device, _| keep(device));
    }

    /// How many milliseconds of `device`'s hold are left at `now`, if it
    /// is held back.
    pub fn remaining(&self, device: &ChatDevice, now: u64) -> Option<u64> {
        let hold = self.0.get(device)?.hold?;
        let left = hold.ends_at.saturating_sub(now).min(hold.length);
        (left > 0).then_some(left)
    }

    /// Every device held back at `now`, with the milliseconds left.
    pub fn held(&self, now: u64) -> Vec<(ChatDevice, u64)> {
        self.0.keys().filter_map(|device| Some((*device, self.remaining(device, now)?))).collect()
    }

    /// When the next hold to end after `now` ends.
    pub fn next_end(&self, now: u64) -> Option<u64> {
        self.0.values().filter_map(|readd| readd.hold.map(|hold| hold.ends_at)).filter(|end| *end > now).min()
    }

    /// Whether a hold ended in `(since, now]`.
    pub fn ended_between(&self, since: u64, now: u64) -> bool {
        self.0.values().filter_map(|readd| readd.hold).any(|hold| hold.ends_at > since && hold.ends_at <= now)
    }

    /// Read back at `now`: each hold ends at most its own length from now,
    /// whatever the clock did meanwhile.
    pub fn read_back(&mut self, now: u64) {
        for readd in self.0.values_mut() {
            if let Some(hold) = &mut readd.hold {
                hold.ends_at = hold.ends_at.min(now.saturating_add(hold.length));
            }
        }
    }

    /// `device`'s next wait, for tests.
    #[cfg(test)]
    pub fn next_wait(&self, device: &ChatDevice) -> Option<u64> {
        self.0.get(device).map(|readd| readd.next_wait)
    }

    /// Its cold file's list, a hold kept as it is: read back, it is
    /// capped by [`Holds::read_back`].
    pub fn to_wire(&self) -> Vec<wire::chat_relay_cold::unfollowable::ReAdd> {
        let readd = |(device, readd): (&ChatDevice, &ReAdd)| wire::chat_relay_cold::unfollowable::ReAdd {
            device: device.to_vec(),
            next_wait: readd.next_wait,
            hold: readd
                .hold
                .map(|Hold { ends_at, length }| wire::chat_relay_cold::unfollowable::re_add::Hold { ends_at, length }),
            undo: readd.undo.map(|Undo { epoch, wait_before }| wire::chat_relay_cold::unfollowable::re_add::Undo {
                epoch,
                wait_before,
            }),
        };
        self.0.iter().map(readd).collect()
    }

    /// What its cold file's list holds.
    pub fn from_wire(holds: Vec<wire::chat_relay_cold::unfollowable::ReAdd>) -> Result<Holds, String> {
        let readd = |readd: wire::chat_relay_cold::unfollowable::ReAdd| {
            let hold = readd
                .hold
                .map(|wire::chat_relay_cold::unfollowable::re_add::Hold { ends_at, length }| Hold { ends_at, length });
            let undo = readd.undo.map(|wire::chat_relay_cold::unfollowable::re_add::Undo { epoch, wait_before }| {
                Undo { epoch, wait_before }
            });
            Ok((device(readd.device, "re-add hold's device")?, ReAdd { next_wait: readd.next_wait, hold, undo }))
        };
        holds.into_iter().map(readd).collect::<Result<_, String>>().map(Holds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANA: ChatDevice = [1; 32];
    const BEN: ChatDevice = [2; 32];
    const MINUTE: u64 = 60 * 1000;

    #[test]
    fn each_report_holds_twice_as_long_as_the_last_at_most_an_hour_and_taking_something_resets_it() {
        let mut holds = Holds::default();
        let mut now = 0;
        for minutes in [1, 2, 4, 8, 16, 32, 60, 60] {
            holds.hold(ANA, now, None);
            assert_eq!(holds.remaining(&ANA, now), Some(minutes * MINUTE));
            now += minutes * MINUTE;
            assert_eq!(holds.remaining(&ANA, now), None, "ended");
        }
        assert!(holds.would_reset(&ANA));
        holds.reset(&ANA);
        assert!(!holds.would_reset(&ANA));
        holds.hold(ANA, now, None);
        assert_eq!(holds.remaining(&ANA, now), Some(MINUTE));
    }

    #[test]
    fn a_commit_reports_lengthening_is_undone_once_the_note_fires_however_late() {
        let mut holds = Holds::default();
        holds.hold(ANA, 0, None);
        holds.hold(ANA, 10 * MINUTE, Some(5));
        assert_eq!((holds.remaining(&ANA, 10 * MINUTE), holds.next_wait(&ANA)), (Some(2 * MINUTE), Some(4 * MINUTE)));
        holds.hold(BEN, 30 * MINUTE, Some(5));
        let reporters = BTreeSet::from([ANA, BEN]);
        holds.undo(5, &reporters, 30 * MINUTE + 20_000);
        // Ana's hold had ended: only her next wait goes back; Ben's is cut
        // to a minute from its start.
        assert_eq!((holds.remaining(&ANA, 30 * MINUTE), holds.next_wait(&ANA)), (None, Some(2 * MINUTE)));
        assert_eq!((holds.remaining(&BEN, 30 * MINUTE + 20_000), holds.next_wait(&BEN)), (Some(40_000), Some(MINUTE)));
    }

    #[test]
    fn a_hold_read_back_after_the_clock_went_back_is_no_longer_than_its_own_length() {
        let mut holds = Holds::default();
        holds.hold(ANA, 2 * 60 * MINUTE, None);
        holds.read_back(60 * MINUTE);
        assert_eq!(holds.remaining(&ANA, 60 * MINUTE), Some(MINUTE));
        assert_eq!(holds.remaining(&ANA, 61 * MINUTE), None, "ends a minute from when it was read back");
    }
}
