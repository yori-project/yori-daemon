//! What a daemon reads from a client after the hello, and what it says:
//! each message as its area turns it into Yori's own, and the answer to a
//! message it doesn't know or refuses alone.

use super::{areas, channel_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use prost::encoding::{DecodeContext, decode_key, skip_field};
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

/// A frame from a client after its hello, as this daemon reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// A message, on its channel.
    Message { channel: u16, msg: ClientMsg },
    /// A message this daemon doesn't know (its `oneof` arrived unset),
    /// answered [`Unsupported`]; the connection carries on.
    Unknown(Unsupported),
    /// A message with a value out of range, refused alone, on channel 0
    /// with its id ([`encode_refusal`]); the connection carries on.
    Refused(Refusal),
    /// A request its area refused before reading it, past a bound its type
    /// sets: this answer, its area's own value, on channel 0 with its id;
    /// the connection carries on.
    Answered(Box<ServerMsg>),
}

/// A request refused by itself: its id, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub id: u64,
    pub why: String,
}

/// The answer to a request whose message the daemon doesn't know, on
/// its channel and with its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    pub channel: u16,
    pub id: u64,
    /// The number of the envelope's field the daemon skipped: 0 when
    /// there was none.
    pub field: u32,
}

/// The [`Request`] in a frame from a client: one on a channel out of
/// range, or with a value its area refuses, is refused alone. A frame that
/// doesn't decode or a second hello is an error.
pub fn decode_request(frame: &[u8]) -> Result<Request> {
    let envelope = wire::ToDaemon::decode(frame).context("decoding a message")?;
    let channel = match channel_of(envelope.channel) {
        Ok(channel) => channel,
        Err(why) => return Ok(refused(envelope.id, &why)),
    };
    match envelope.message {
        None => Ok(Request::Unknown(Unsupported { channel, id: envelope.id, field: case_field(frame) })),
        Some(ToDaemon::Hello(_)) => bail!("the client said hello twice"),
        Some(case) => Ok(read_case(channel, envelope.id, case)),
    }
}

/// The request `case`, on `channel` with the envelope's `id`, as its area
/// answers it before reading it, or reads it.
fn read_case(channel: u16, id: u64, case: ToDaemon) -> Request {
    if let Some(answer) = areas::answered(id, &case) {
        return Request::Answered(Box::new(answer));
    }
    match areas::asked(id, case) {
        Ok(msg) => Request::Message { channel, msg },
        Err(why) => refused(id, &why),
    }
}

/// Request `id` refused alone, saying `why`.
fn refused(id: u64, why: &anyhow::Error) -> Request {
    Request::Refused(Refusal { id, why: format!("{why:#}") })
}

/// `msg` on `channel` as its frame's body: none for a message no area of
/// major 1 carries yet, which isn't said.
pub fn encode_server(channel: u16, msg: &ServerMsg) -> Option<Vec<u8>> {
    let message = areas::tell(msg)?;
    let envelope = wire::FromDaemon { channel: channel.into(), id: msg.id().unwrap_or(0), message: Some(message) };
    Some(envelope.encode_to_vec())
}

/// `unsupported` as its frame's body.
pub fn encode_unsupported(unsupported: &Unsupported) -> Vec<u8> {
    let message = FromDaemon::Unsupported(wire::Unsupported { field: unsupported.field });
    let channel = u32::from(unsupported.channel);
    wire::FromDaemon { channel, id: unsupported.id, message: Some(message) }.encode_to_vec()
}

/// `refusal` as its frame's body: `RequestRefused` on channel 0, since
/// the channel may be what was out of range.
pub fn encode_refusal(refusal: &Refusal) -> Vec<u8> {
    let message = FromDaemon::RequestRefused(wire::RequestRefused { why: refusal.why.clone() });
    wire::FromDaemon { channel: 0, id: refusal.id, message: Some(message) }.encode_to_vec()
}

/// The envelope's channel and id: every other field of a frame whose
/// `oneof` arrived unset is the message the library skipped.
const ENVELOPE_FIELDS: [u32; 2] = [1, 2];

/// The number of the first field of `frame`, an envelope that decoded,
/// that isn't its channel or id: the case of its `oneof`, which names the
/// message's kind where this build doesn't know it or can't read it. 0 if
/// there is none. The library says only that it skipped one, so the tags
/// are walked once more, here alone.
pub(super) fn case_field(frame: &[u8]) -> u32 {
    let mut rest = frame;
    while !rest.is_empty() {
        let Ok((tag, wire_type)) = decode_key(&mut rest) else { return 0 };
        if !ENVELOPE_FIELDS.contains(&tag) {
            return tag;
        }
        if skip_field(wire_type, tag, &mut rest, DecodeContext::default()).is_err() {
            return 0;
        }
    }
    0
}
