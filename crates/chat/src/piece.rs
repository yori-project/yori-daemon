//! One piece of a chat's history as it is sealed: who
//! sealed it, for whom, where it goes among the pieces, and the kept
//! messages, signed by the sealing device's chat key. The seal itself
//! names no sender, so without the signature anyone who knows the
//! newcomer's public key could make a piece.

use crate::device::Device;
use crate::error::Refusal;
use crate::id::ChatId;
use crate::key::Keypair;
use crate::message::ChatMessage;
use crate::wire::Reader;
use yori_net::PublicKey;
use yori_net::key::SIGNATURE;

/// The most the messages of one piece take before it is sealed, in
/// bytes: room for several of the longest messages, and never one blob
/// of a whole chat.
pub const MAX_HISTORY_PIECE_BYTES: usize = 64 << 10;

/// What a piece's signature covers before anything else.
const PIECE_LABEL: &[u8] = b"yori chat history piece v1\0";

const LEN_BYTES: usize = 2;

/// Where a piece goes: the chat's epoch when it was sealed, its number
/// from 0 and how many pieces there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) epoch: u64,
    pub(crate) index: u16,
    pub(crate) total: u16,
}

/// A piece that was opened and whose signature holds.
pub(crate) struct Piece {
    pub(crate) sealed_by: Device,
    pub(crate) place: Place,
    pub(crate) messages: Vec<ChatMessage>,
}

/// `messages` in order, as the bodies of pieces: each at most
/// [`MAX_HISTORY_PIECE_BYTES`], every message behind its length. Always
/// at least one, so a newcomer can tell an empty history from none.
pub(crate) fn bodies(messages: &[ChatMessage]) -> Vec<Vec<u8>> {
    let mut bodies = Vec::new();
    let mut body = Vec::new();
    for message in messages {
        let bytes = message.to_bytes();
        if !body.is_empty() && body.len() + LEN_BYTES + bytes.len() > MAX_HISTORY_PIECE_BYTES {
            bodies.push(std::mem::take(&mut body));
        }
        // A message is a little over 4 KiB at most, so its length fits.
        body.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        body.extend_from_slice(&bytes);
    }
    bodies.push(body);
    bodies
}

/// What a piece is sealed for and by.
pub(crate) struct Sealing<'a> {
    pub(crate) chat: &'a ChatId,
    pub(crate) sealer: &'a Device,
    pub(crate) newcomer: &'a PublicKey,
}

/// A piece ready to seal: the sealer's device key, the place, the
/// sealer's signature, the body.
pub(crate) fn signed(sealing: &Sealing<'_>, key: &Keypair, place: Place, body: &[u8]) -> Vec<u8> {
    let signature = key.sign(&signed_bytes(sealing, place, body));
    [
        &sealing.sealer.device().as_bytes()[..],
        &place.epoch.to_be_bytes(),
        &place.index.to_be_bytes(),
        &place.total.to_be_bytes(),
        &signature,
        body,
    ]
    .concat()
}

/// An opened piece, if a device among `in_chat` signed it for `chat` and
/// for the device `newcomer`, and every message in it proves itself.
pub(crate) fn read(chat: &ChatId, newcomer: &PublicKey, in_chat: &[Device], plain: &[u8]) -> Result<Piece, Refusal> {
    let mut reader = Reader::new(plain);
    let (Some(sealer), Some(epoch), Some(index), Some(total), Some(signature)) =
        (reader.array::<32>(), reader.u64(), reader.u16(), reader.u16(), reader.array::<SIGNATURE>())
    else {
        return Err(Refusal::Malformed);
    };
    let place = Place { epoch, index, total };
    let body = reader.rest();
    let sealed_by = in_chat.iter().find(|device| *device.device().as_bytes() == sealer);
    let sealed_by = *sealed_by.ok_or(Refusal::SealerNotInChat)?;
    let sealing = Sealing { chat, sealer: &sealed_by, newcomer };
    if !sealed_by.chat_key().signed(&signed_bytes(&sealing, place, body), &signature) {
        return Err(Refusal::SealerNotInChat);
    }
    Ok(Piece { sealed_by, place, messages: messages(chat, body)? })
}

fn messages(chat: &ChatId, body: &[u8]) -> Result<Vec<ChatMessage>, Refusal> {
    let mut reader = Reader::new(body);
    let mut messages = Vec::new();
    while !reader.is_empty() {
        let bytes = reader.u16().and_then(|len| reader.take(usize::from(len))).ok_or(Refusal::Malformed)?;
        messages.push(ChatMessage::from_bytes(chat, bytes)?);
    }
    Ok(messages)
}

/// What the sealing device's chat key signs: the chat, itself, the
/// newcomer, the place and the body, each of a fixed length but the
/// chat's id, which is behind its length, and the body, which is last.
fn signed_bytes(sealing: &Sealing<'_>, place: Place, body: &[u8]) -> Vec<u8> {
    [
        PIECE_LABEL,
        &(sealing.chat.as_bytes().len() as u64).to_be_bytes(),
        sealing.chat.as_bytes(),
        sealing.sealer.device().as_bytes(),
        sealing.newcomer.as_bytes(),
        &place.epoch.to_be_bytes(),
        &place.index.to_be_bytes(),
        &place.total.to_be_bytes(),
        body,
    ]
    .concat()
}
