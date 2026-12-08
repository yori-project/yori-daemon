//! Room on the machine: no item of a chat is ever let
//! go to make room for another chat's post. Each chat counts only what it
//! holds past its floor, so a post that leaves its chat within the floor
//! always fits; past it, a post fits while what every chat counts stays
//! within the machine's bound. A message that doesn't fit lets go of its
//! own chat's oldest items, and a piece of history lets nothing go; either
//! refused `MachineFull` has its session's watches told `ChatAgain(Room)`
//! once there is room again for the most a message or a piece may be.

use super::Inner;
use super::session_chat::SessionChat;
use yori_proto::chat::{MAX_CHAT_HISTORY_PIECE, MAX_CHAT_MESSAGE};

/// What the machine's other chats leave for a post to one chat.
#[derive(Debug, Clone, Copy)]
pub(super) struct Room {
    /// What every other chat holds past its floor, in bytes.
    pub others: usize,
}

impl Inner {
    /// The room every chat but `session`'s leaves it.
    pub(super) fn room_for(&self, session: u64) -> Room {
        Room { others: self.chats.iter().filter(|(of, _)| **of != session).map(|(_, chat)| chat.counted()).sum() }
    }

    /// `session`'s devices were refused `MachineFull`: its watches are told
    /// once there is room.
    pub(super) fn wants_room(&mut self, session: u64) {
        self.wants_room.insert(session);
    }

    /// Once every chat together counts at least the most a message or a
    /// piece of history may be below the machine's bound (nothing, under a
    /// bound smaller than that, as a test's), the sessions refused
    /// `MachineFull` are told there is room.
    pub(super) fn note_room(&mut self) {
        if self.wants_room.is_empty() {
            return;
        }
        let counted: usize = self.chats.values().map(SessionChat::counted).sum();
        let most_post = MAX_CHAT_MESSAGE.max(MAX_CHAT_HISTORY_PIECE);
        if counted <= self.bounds.machine_bytes.saturating_sub(most_post) {
            self.untold.room_again.extend(std::mem::take(&mut self.wants_room));
        }
    }
}
