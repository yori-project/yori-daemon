//! Tests only: legacy's sample of each kind of chat file and the name of
//! its golden file, one place for legacy's own tests and for the capture
//! through the client's own writers. Where a file holds a list, it holds
//! one item for each variant of the enum inside, so the golden bytes have
//! every variant's.

use super::FORMAT;
use super::cannot_follow::{CannotFollow, CannotFollowMark};
use super::chat_state::ChatState;
use super::chats_record::ChatsRecord;
use super::kept::{Kept, KeptRemover};
use super::known::Known;
use super::let_in::LetIn;
use super::stillborn::StillbornMessage;
use serde::Serialize;
use serde::de::DeserializeOwned;
use yori_golden::{GoldenFolder, sample, samples_of_variant, variant_names};

/// The golden file of a chat's state.
pub(crate) const CHAT_STATE: &str = "chat/chat-state.bin";
/// The golden file of the devices let in.
pub(crate) const LET_IN: &str = "chat/chat-let-in.bin";
/// The golden file of a session's record of its chats.
pub(crate) const CHATS: &str = "chat/chat-chats.bin";
/// The golden file of a session's known devices.
pub(crate) const KNOWN: &str = "chat/chat-known.bin";
/// The golden folder of what a home can't follow: one file for each
/// reason, by its name.
pub(crate) const CANNOT_FOLLOW: &str = "chat/chat-cannot-follow";
/// The golden file of a kept chat's file.
pub(crate) const KEPT: &str = "chat/chat-kept.bin";
/// The golden file of a stillborn message.
pub(crate) const STILLBORN: &str = "chat/chat-stillborn.bin";

/// The client's golden files, captured from 0.1.1.
pub(crate) fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

/// A whole file of the kind whose magic is `magic`, holding `body`, as
/// legacy frames it.
pub(crate) fn framed(magic: &[u8; 8], body: &impl Serialize) -> Vec<u8> {
    let mut file = magic.to_vec();
    file.extend(FORMAT.to_be_bytes());
    file.extend(postcard::to_stdvec(body).expect("encoding"));
    file
}

/// A chat's state, its messages set aside one for each way of posting.
pub(crate) fn chat_state() -> ChatState {
    let mut state: ChatState = sample();
    state.unordered = one_per_variant(&state.unordered[0], |unordered, posting| unordered.posting = posting);
    state
}

/// [`chat_state`], each message set aside sealed apart, its ciphertext its
/// own, as in every state 0.1.1 wrote: the sample's share one, which no
/// two seals do.
pub(crate) fn chat_state_sealed_apart() -> ChatState {
    let mut state = chat_state();
    for (unordered, apart) in state.unordered.iter_mut().zip(0..) {
        *unordered.ciphertext.last_mut().expect("a sample's bytes are never empty") ^= apart;
    }
    state
}

/// The devices let in, one into each kind of sessions.
pub(crate) fn let_in() -> Vec<LetIn> {
    one_per_variant(&sample::<LetIn>(), |let_in, sessions| let_in.sessions = sessions)
}

/// A session's record of its chats, its chat come into each way.
pub(crate) fn chats_record() -> ChatsRecord {
    let mut record: ChatsRecord = sample();
    let entry = &mut record.entries[0];
    entry.came_in = one_per_variant(&entry.came_in[0], |came_in, how| came_in.how = how);
    record
}

/// [`chats_record`], each time come into its chat numbered apart, in the
/// order they came, as in every record 0.1.1 wrote: the sample's share one
/// number, which no two times do.
pub(crate) fn chats_record_numbered_apart() -> ChatsRecord {
    let mut record = chats_record();
    let came_in = &mut record.entries[0].came_in;
    let last = came_in.len() as u64 - 1;
    for (came, nth) in came_in.iter_mut().zip(0..) {
        came.sequence -= last - nth;
    }
    record
}

/// A session's known devices.
pub(crate) fn known() -> Known {
    sample()
}

/// What a home can't follow, for each reason, with its golden file.
pub(crate) fn cannot_follow() -> Vec<(String, CannotFollowMark)> {
    let names = variant_names::<CannotFollow>().iter();
    let mark = |(number, name)| {
        (
            format!("{CANNOT_FOLLOW}/{name}.bin"),
            CannotFollowMark { why: samples_of_variant(number).swap_remove(0), ..sample() },
        )
    };
    names.enumerate().map(mark).collect()
}

/// A kept chat's file: each thing kept, and a device taken out by each
/// kind of remover.
pub(crate) fn kept() -> Vec<Kept> {
    let mut kept = every_variant::<Kept>();
    let left = |by| Kept::Left { order: 1, at: 2, device: [3; 32], by };
    kept.extend(every_variant::<KeptRemover>().into_iter().map(left));
    kept
}

/// A stillborn message of the first chat given up at its sequence (the
/// writer counts `nth` itself, so a sample's own number couldn't be
/// written), in a chat whose id is as long as a real one's, so no field
/// encodes as its neighbour does.
pub(crate) fn stillborn() -> StillbornMessage {
    StillbornMessage { chat: vec![0xc4; 32], nth: 1, ..sample() }
}

/// Samples of each of the enum `E`'s variants, in order, which between
/// them give every enum inside each of its variants too.
fn every_variant<E: DeserializeOwned>() -> Vec<E> {
    (0..variant_names::<E>().len()).flat_map(samples_of_variant).collect()
}

/// `item` once for each of the enum `E`'s variants, `set` putting it in.
fn one_per_variant<T: Clone, E: DeserializeOwned>(item: &T, set: impl Fn(&mut T, E)) -> Vec<T> {
    let with = |variant| {
        let mut one = item.clone();
        set(&mut one, variant);
        one
    };
    every_variant::<E>().into_iter().map(with).collect()
}
