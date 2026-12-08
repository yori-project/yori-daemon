//! The messages a chat relay took lately, by id: a client
//! that didn't hear whether its message was taken (its connection ended,
//! or it stopped and the next client of its home found the message
//! sealed and not seen ordered) posts the same sealed message again, and
//! is answered with the place the relay gave it, the message held once.
//! A message posted again by another device is answered so too, and
//! passed on to nobody twice. Deciding only.
//!
//! This is no defence against replays, and needn't be: a replay older
//! than the last [`REMEMBERED`] is taken as a new item, but only in the
//! epoch it was sealed in (`yori_chat::ChatRelay::take`), and every
//! device refuses a message it opened before (MLS uses each message key
//! once), so nobody reads anything twice. Nor is the id bound to its
//! poster, nor answered only to a device in the chat: a message posted
//! again is answered first, its poster perhaps out of the chat since, and
//! whoever holds its bytes was passed them by the relay, so answering it
//! with the place they were given tells it nothing it didn't hold; an id
//! bound to its poster would hold its re-post as a new item that every
//! device refuses. One older than these is refused as any post would be
//! (its epoch past, its poster out of the chat), though it was taken: so
//! a client takes a refusal of a message it posts again as no answer.

use super::Posted;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use yori_chat::MessageId;

/// How many of a chat's latest messages are remembered. A client posts a
/// message again only once it has taken what the machine held for its
/// home when it last answered, so one that was taken was taken moments
/// before: among the last few, far fewer than this.
const REMEMBERED: usize = 256;

/// The latest messages a chat took, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Recent(VecDeque<([u8; 32], Posted)>);

impl Recent {
    /// Where the message `id` was put, if it was taken lately.
    pub fn posted(&self, id: &MessageId) -> Option<Posted> {
        self.0.iter().find(|(taken, _)| taken == id.as_bytes()).map(|(_, posted)| *posted)
    }

    /// The message `id` was taken, and put where `posted` says.
    pub fn remember(&mut self, id: &MessageId, posted: Posted) {
        if self.0.len() == REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((*id.as_bytes(), posted));
    }
}

#[cfg(test)]
mod tests {
    use super::{REMEMBERED, Recent};
    use crate::chat_relay::session_chat::Posted;
    use yori_chat::MessageId;

    #[test]
    fn the_latest_messages_are_remembered_and_no_more() {
        let mut recent = Recent::default();
        let id = |n: usize| MessageId::of(&n.to_be_bytes());
        for n in 0..=REMEMBERED {
            recent.remember(&id(n), Posted { order: n as u64, at: 7 });
        }
        assert_eq!(recent.posted(&id(REMEMBERED)), Some(Posted { order: REMEMBERED as u64, at: 7 }));
        assert_eq!(recent.posted(&id(1)), Some(Posted { order: 1, at: 7 }));
        assert_eq!(recent.posted(&id(0)), None, "the oldest went");
        assert_eq!(recent.0.len(), REMEMBERED);
    }
}
