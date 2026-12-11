//! What a change to the relays tells their watches, whoever waits for
//! the next re-add hold to end, and whoever tells the files not read:
//! noted under the relays' one lock ([`Untold`]), told once it is let go,
//! so no watch is woken while the lock is held.

use super::{ChatRelays, Inner};
use crate::log::Log;

/// What `Inner` noted for the watches, told once its lock is let go.
#[derive(Debug, Default)]
pub(super) struct Untold {
    /// The sessions whose chat changed.
    pub(super) changed: Vec<u64>,
    /// The sessions whose devices may ask again what was refused
    /// `NotKept` (`ChatAgain(Kept)`).
    pub(super) kept_again: Vec<u64>,
    /// The sessions whose devices may ask again what was refused
    /// `MachineFull` (`ChatAgain(Room)`).
    pub(super) room_again: Vec<u64>,
    /// A chat was had back whose holds nothing waits on yet: whoever
    /// waits for the next hold to end looks again.
    pub(super) holds_back: bool,
    /// A chat turned out a later release's or damaged, or one left alone
    /// went with its session: the files not read may differ.
    pub(super) files: bool,
}

impl ChatRelays {
    /// `Inner` under its lock for `work`, then the watches told what it
    /// noted for them.
    pub(super) fn with_inner<T>(&self, work: impl FnOnce(&mut Inner, &Log) -> T) -> T {
        let mut inner = self.inner.lock().unwrap();
        let done = work(&mut inner, &self.log);
        inner.note_room();
        let untold = std::mem::take(&mut inner.untold);
        drop(inner);
        self.tell(untold);
        done
    }

    /// Tell the watches what `Inner` noted for them: called once its lock
    /// is let go.
    fn tell(&self, untold: Untold) {
        untold.changed.into_iter().for_each(|session| self.woke(session));
        untold.kept_again.into_iter().for_each(|session| self.tell_kept_again(session));
        untold.room_again.into_iter().for_each(|session| self.tell_room_again(session));
        if untold.holds_back {
            self.hold_news.notify_one();
        }
        if untold.files {
            self.files_news.send_modify(|changes| *changes = changes.wrapping_add(1));
        }
    }

    /// Told each time the chats left alone or set aside
    /// ([`ChatRelays::left_alone`], [`ChatRelays::set_aside`]) may have
    /// changed, after the change: whoever tells them looks again.
    pub fn files_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.files_news.subscribe()
    }

    /// `session`'s watches tell their devices they may ask again what was
    /// refused `NotKept`.
    fn tell_kept_again(&self, session: u64) {
        if let Some(wake) = self.wakes.lock().unwrap().get(&session) {
            wake.send_modify(|woken| woken.kept_again += 1);
        }
    }

    /// Tell `session`'s watches there is room for what they were refused
    /// `MachineFull`.
    fn tell_room_again(&self, session: u64) {
        if let Some(wake) = self.wakes.lock().unwrap().get(&session) {
            wake.send_modify(|woken| woken.room_again += 1);
        }
    }
}
