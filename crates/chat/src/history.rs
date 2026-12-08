//! A chat's history as a newcomer gathers it, piece by piece.
//!
//! What holds of a complete history: every piece was sealed to this
//! device by the one device it was expected from (the one that added
//! it), which is in the chat; no piece is there twice or out of place;
//! and each message was signed by the chat key of the device it names.
//! What doesn't: which messages were passed on, and in what order, is
//! that device's word (a hole between two messages of one sender shows,
//! a cut at either end doesn't), and so is that a sender no longer in
//! the chat ever was ([`History::senders_not_in_chat`]).

use crate::device::Device;
use crate::error::Refusal;
use crate::message::ChatMessage;
use crate::piece::{Piece, Place};
use std::collections::BTreeMap;
use yori_net::PublicKey;

/// The pieces of history taken so far, from one device. It lives as
/// long as the newcomer gathers: a piece is refused as repeated only by
/// the `History` that took it.
#[derive(Debug)]
pub struct History {
    from: PublicKey,
    /// The epoch and total every piece must agree on, once one came.
    shape: Option<(u64, u16)>,
    pieces: BTreeMap<u16, Vec<ChatMessage>>,
    outside: Vec<Device>,
}

impl History {
    /// A history to gather from the device with this device key: the
    /// one that added this device ([`crate::Joined::added_by`]). Pieces
    /// sealed by any other device are refused.
    pub fn from(adder: PublicKey) -> History {
        History { from: adder, shape: None, pieces: BTreeMap::new(), outside: Vec::new() }
    }

    /// Takes a piece whose seal and signature held, with the devices in
    /// the chat now.
    pub(crate) fn take(&mut self, piece: Piece, in_chat: &[Device]) -> Result<(), Refusal> {
        let Place { epoch, index, total } = piece.place;
        if *piece.sealed_by.device() != self.from {
            return Err(Refusal::NotTheSealerExpected);
        }
        if index >= total || self.shape.is_some_and(|shape| shape != (epoch, total)) {
            return Err(Refusal::PieceMisplaced);
        }
        if self.pieces.contains_key(&index) {
            return Err(Refusal::PieceRepeated);
        }
        for message in &piece.messages {
            if !in_chat.contains(message.sender()) && !self.outside.contains(message.sender()) {
                self.outside.push(*message.sender());
            }
        }
        self.shape = Some((epoch, total));
        self.pieces.insert(index, piece.messages);
        Ok(())
    }

    /// Whether every piece is here. Pieces may come in any order.
    pub fn is_complete(&self) -> bool {
        self.shape.is_some_and(|(_, total)| self.pieces.len() == usize::from(total))
    }

    /// The numbers of the pieces not here yet; `None` until one came,
    /// when nobody knows how many there are.
    pub fn missing(&self) -> Option<Vec<u16>> {
        let (_, total) = self.shape?;
        Some((0..total).filter(|index| !self.pieces.contains_key(index)).collect())
    }

    /// The messages taken so far, in the order the adder gave them:
    /// piece by piece, a missing piece's simply not there.
    pub fn messages(&self) -> Vec<ChatMessage> {
        self.pieces.values().flatten().cloned().collect()
    }

    /// The holes in what was taken so far ([`gaps`]).
    pub fn gaps(&self) -> Vec<Gap> {
        gaps(&self.messages())
    }

    /// The senders of messages here that aren't in the chat now, with
    /// the chat key their message names. Their messages prove only that
    /// a chat key their device key signed wrote them: that they were
    /// ever in the chat is the adder's word.
    pub fn senders_not_in_chat(&self) -> &[Device] {
        &self.outside
    }
}

/// A hole in a sender's messages: it sent `missing` messages between two
/// that were kept, and none of them is here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub sender: Device,
    /// The counter of the kept message before the hole.
    pub after: u64,
    /// How many messages are missing.
    pub missing: u64,
}

/// The holes in `messages`, by sender: counters one sender skipped
/// between two of its messages. Messages left out before a sender's
/// first or after its last don't show, and nothing here says the order
/// across senders is the one they were sent in.
pub fn gaps(messages: &[ChatMessage]) -> Vec<Gap> {
    let senders: BTreeMap<[u8; 32], Device> =
        messages.iter().map(|message| (*message.sender().device().as_bytes(), *message.sender())).collect();
    let sent = messages.iter().map(|message| (*message.sender().device().as_bytes(), message.counter()));
    holes(sent)
        .into_iter()
        .map(|hole| Gap { sender: senders[&hole.sender], after: hole.after, missing: hole.missing })
        .collect()
}

/// A hole in one sender's counters, that sender named by `S`: as [`Gap`],
/// for a caller that keeps messages as their senders and counters alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hole<S> {
    pub sender: S,
    /// The counter of the kept message before the hole.
    pub after: u64,
    /// How many messages are missing.
    pub missing: u64,
}

/// The holes in `sent`, each a message's sender and counter: the rule
/// [`gaps`] applies, for messages kept by their senders and counters
/// alone (a client's kept chat). By sender, then counter.
pub fn holes<S: Ord + Copy>(sent: impl IntoIterator<Item = (S, u64)>) -> Vec<Hole<S>> {
    let mut counters: BTreeMap<S, Vec<u64>> = BTreeMap::new();
    for (sender, counter) in sent {
        counters.entry(sender).or_default().push(counter);
    }
    let mut holes = Vec::new();
    for (sender, mut sent) in counters {
        sent.sort_unstable();
        for pair in sent.windows(2) {
            let missing = pair[1].saturating_sub(pair[0]).saturating_sub(1);
            if missing > 0 {
                holes.push(Hole { sender, after: pair[0], missing });
            }
        }
    }
    holes
}

#[cfg(test)]
mod tests {
    use super::{Hole, holes};

    #[test]
    fn a_hole_is_counters_one_sender_skipped_between_two_kept_and_nothing_at_either_end() {
        let sent = [('a', 4), ('b', 9), ('a', 1), ('a', 2), ('b', 9), ('c', 3), ('c', 7)];
        assert_eq!(
            holes(sent),
            [Hole { sender: 'a', after: 2, missing: 1 }, Hole { sender: 'c', after: 3, missing: 3 }],
            "the same counter twice is no hole, and nothing before a sender's first shows"
        );
    }
}
