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
use crate::chat_relay::file_values::exact;
use crate::wire::yori::files::m1 as wire;
use std::collections::VecDeque;
use yori_chat::MessageId;

/// How many of a chat's latest messages are remembered. A client posts a
/// message again only once it has taken what the machine held for its
/// home when it last answered, so one that was taken was taken moments
/// before: among the last few, far fewer than this.
const REMEMBERED: usize = 256;

/// The latest messages a chat took, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Recent(VecDeque<([u8; 32], Posted)>);

impl Recent {
    /// Where the message `id` was put, if it was taken lately.
    pub fn posted(&self, id: &MessageId) -> Option<Posted> {
        self.0.iter().find(|(taken, _)| taken == id.as_bytes()).map(|(_, posted)| *posted)
    }

    /// The message `id` was taken, and put where `posted` says.
    pub fn remember(&mut self, id: &MessageId, posted: Posted) {
        // A list a later release kept longer is cut to this one's length.
        while self.0.len() >= REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((*id.as_bytes(), posted));
    }

    /// Its hot file's list, oldest first.
    pub fn to_wire(&self) -> Vec<wire::chat_relay_hot::Taken> {
        let taken = |(message, posted): &([u8; 32], Posted)| wire::chat_relay_hot::Taken {
            order: posted.order,
            message: message.to_vec(),
            at: posted.at,
        };
        self.0.iter().map(taken).collect()
    }

    /// What its hot file's list holds.
    pub fn from_wire(recent: Vec<wire::chat_relay_hot::Taken>) -> Result<Recent, String> {
        let taken = |taken: wire::chat_relay_hot::Taken| {
            Ok((exact(taken.message, "message id")?, Posted { order: taken.order, at: taken.at }))
        };
        recent.into_iter().map(taken).collect::<Result<_, String>>().map(Recent)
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

    #[test]
    fn a_list_longer_than_this_release_remembers_is_cut_to_its_length_by_the_next_message() {
        let id = |n: usize| MessageId::of(&n.to_be_bytes());
        let mut longer = Recent::default();
        longer.0.extend((0..REMEMBERED + 5).map(|n| (*id(n).as_bytes(), Posted { order: n as u64, at: 7 })));
        let mut recent = Recent::from_wire(longer.to_wire()).unwrap();
        recent.remember(&id(999), Posted { order: 999, at: 7 });
        assert_eq!(recent.0.len(), REMEMBERED);
        assert_eq!(recent.posted(&id(5)), None, "the oldest went");
        assert_eq!(recent.posted(&id(6)), Some(Posted { order: 6, at: 7 }));
    }
}
