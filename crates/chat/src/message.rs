//! A chat message: its text, who sent it and when, signed
//! by the sender's chat key so it proves itself wherever it is read:
//! live, kept, or passed on to a newcomer as history.

use crate::binding::{BINDING_LEN, Binding, KeyUse};
use crate::device::Device;
use crate::error::Refusal;
use crate::id::ChatId;
use crate::key::Keypair;
use crate::origin::Origin;
use crate::text::Text;
use crate::time::Time;
use crate::wire::Reader;
use yori_net::key::SIGNATURE;

/// What a message's signature covers before anything else, so it is
/// never a signature of anything but a chat message.
const MESSAGE_LABEL: &[u8] = b"yori chat message v1\0";

/// A message of a chat. Always checked: there is no `ChatMessage` whose
/// sender's chat key didn't sign it for its chat, or whose sender's
/// device didn't sign that chat key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    sender: Device,
    counter: u64,
    sent_at: Time,
    text: Text,
    origin: Option<Origin>,
    signature: [u8; SIGNATURE],
}

/// What a sender signs of a message beside its chat and itself.
pub(crate) struct Draft {
    pub(crate) counter: u64,
    pub(crate) sent_at: Time,
    pub(crate) text: Text,
    pub(crate) origin: Option<Origin>,
}

impl ChatMessage {
    pub fn sender(&self) -> &Device {
        &self.sender
    }

    /// The sender's number for this message in this chat: each is one
    /// more than its last, so a hole between two kept messages shows
    /// ([`crate::gaps`]).
    pub fn counter(&self) -> u64 {
        self.counter
    }

    /// When it was sent, by the sender's clock.
    pub fn sent_at(&self) -> Time {
        self.sent_at
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    /// Where its sender says it was written, if it said.
    pub fn origin(&self) -> Option<&Origin> {
        self.origin.as_ref()
    }

    pub(crate) fn sign(chat: &ChatId, key: &Keypair, sender: Device, draft: Draft) -> ChatMessage {
        let signature = key.sign(&signed_bytes(chat, &sender, &draft));
        let Draft { counter, sent_at, text, origin } = draft;
        ChatMessage { sender, counter, sent_at, text, origin, signature }
    }

    /// As it is kept and passed on: the sender with its binding, then
    /// the message.
    pub fn to_bytes(&self) -> Vec<u8> {
        [&self.sender.to_bytes()[..], &self.sealed_bytes()].concat()
    }

    /// What [`ChatMessage::to_bytes`] gave, if it proves itself for
    /// `chat`: the sender's device signed its chat key, and that key
    /// signed the message.
    pub fn from_bytes(chat: &ChatId, bytes: &[u8]) -> Result<ChatMessage, Refusal> {
        let (sender, message) = bytes.split_at_checked(BINDING_LEN).ok_or(Refusal::Malformed)?;
        let sender = Binding::from_bytes(sender, KeyUse::Chat).map_err(Refusal::UnboundKey)?;
        ChatMessage::from_sealed_bytes(chat, Device::bound(sender), message)
    }

    /// As it goes inside an MLS message, which names the sender itself:
    /// counter, time, text, origin (empty for none), signature.
    pub(crate) fn sealed_bytes(&self) -> Vec<u8> {
        let text = self.text.as_str().as_bytes();
        let origin = self.origin.as_ref().map_or(&b""[..], |origin| origin.as_str().as_bytes());
        let mut bytes = Vec::with_capacity(text.len() + origin.len() + SIGNATURE + 20);
        bytes.extend_from_slice(&self.counter.to_be_bytes());
        bytes.extend_from_slice(&self.sent_at.unix_millis().to_be_bytes());
        // A text is at most 4 KiB and an origin 256 bytes, so each length fits.
        for part in [text, origin] {
            bytes.extend_from_slice(&(part.len() as u16).to_be_bytes());
            bytes.extend_from_slice(part);
        }
        bytes.extend_from_slice(&self.signature);
        bytes
    }

    /// The message `sender` sealed, if `sender`'s chat key signed it for
    /// `chat`. Taking the sender from MLS is what makes the inner sender
    /// the MLS sender.
    pub(crate) fn from_sealed_bytes(chat: &ChatId, sender: Device, bytes: &[u8]) -> Result<ChatMessage, Refusal> {
        let mut reader = Reader::new(bytes);
        let (Some(counter), Some(sent_at)) = (reader.u64(), reader.u64()) else { return Err(Refusal::Malformed) };
        let text = reader.u16().and_then(|len| reader.take(usize::from(len))).ok_or(Refusal::Malformed)?;
        let origin = reader.u16().and_then(|len| reader.take(usize::from(len))).ok_or(Refusal::Malformed)?;
        let (Some(signature), true) = (reader.array(), reader.is_empty()) else { return Err(Refusal::Malformed) };
        let text = String::from_utf8(text.to_vec()).map_err(|_| Refusal::Malformed)?;
        let text = Text::new(text).map_err(|_| Refusal::TextTooLong)?;
        let origin = match origin {
            [] => None,
            label => Some(Origin::read(label).ok_or(Refusal::Malformed)?),
        };
        let draft = Draft { counter, sent_at: Time::from_unix_millis(sent_at), text, origin };
        if !sender.chat_key().signed(&signed_bytes(chat, &sender, &draft), &signature) {
            return Err(Refusal::BadSignature);
        }
        let Draft { sent_at, text, origin, .. } = draft;
        Ok(ChatMessage { sender, counter, sent_at, text, origin, signature })
    }
}

/// What the sender's chat key signs: the chat, the sender, its counter,
/// its time, the text and the origin (empty for none), each of a fixed
/// length or behind its length.
fn signed_bytes(chat: &ChatId, sender: &Device, draft: &Draft) -> Vec<u8> {
    let text = draft.text.as_str().as_bytes();
    let origin = draft.origin.as_ref().map_or(&b""[..], |origin| origin.as_str().as_bytes());
    [
        MESSAGE_LABEL,
        &(chat.as_bytes().len() as u64).to_be_bytes(),
        chat.as_bytes(),
        sender.device().as_bytes(),
        sender.chat_key().as_bytes(),
        &draft.counter.to_be_bytes(),
        &draft.sent_at.unix_millis().to_be_bytes(),
        &(text.len() as u64).to_be_bytes(),
        text,
        &(origin.len() as u64).to_be_bytes(),
        origin,
    ]
    .concat()
}
