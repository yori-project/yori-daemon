//! What a client reads from a daemon after the greeting, each message as
//! its area turns it into Yori's own; and what it says.

use super::request::case_field;
use super::{Refusal, Unsupported, areas, channel_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;

/// A frame from a daemon after its greeting, as this client reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Told {
    /// A message, on its channel.
    Message { channel: u16, msg: ServerMsg },
    /// The daemon doesn't know the request with this id.
    Unsupported(Unsupported),
    /// The daemon refused the request with this id by itself.
    Refused(Refusal),
    /// A message of a kind this client doesn't know, on `channel`: the
    /// envelope's field `field`. One that answers request `id` answers it
    /// so, never leaving it waiting.
    Unknown { channel: u16, id: u64, field: u32 },
    /// A message of a kind this client knows (the envelope's field
    /// `field`), on `channel`, that it can't read (a value out of range, a
    /// case of a later release): `why`. One that answers request `id`
    /// answers it so, never leaving it waiting.
    Unreadable { channel: u16, id: u64, field: u32, why: String },
    /// Event `seq`, whose change this client can't read (none said, or one
    /// of a later release): its listing has missed it, and takes a fresh
    /// snapshot. `why`, for its log.
    ChangeUnread { seq: u64, why: String },
}

/// The [`Told`] in a frame from a daemon. A channel out of range, a
/// frame that doesn't decode or a second greeting is an error: the client
/// passes over that message.
pub fn decode_told(frame: &[u8]) -> Result<Told> {
    let envelope = wire::FromDaemon::decode(frame).context("decoding a message")?;
    let channel = channel_of(envelope.channel)?;
    match envelope.message {
        None => Ok(Told::Unknown { channel, id: envelope.id, field: case_field(frame) }),
        Some(FromDaemon::Unsupported(u)) => {
            Ok(Told::Unsupported(Unsupported { channel, id: envelope.id, field: u.field }))
        }
        Some(FromDaemon::RequestRefused(r)) => Ok(Told::Refused(Refusal { id: envelope.id, why: r.why })),
        Some(FromDaemon::Welcome(_) | FromDaemon::Refused(_)) => bail!("the daemon greeted this client twice"),
        Some(case) => Ok(read(channel, envelope.id, case_field(frame), case)),
    }
}

/// `case` (the envelope's field `field`), on `channel` with the
/// envelope's `id`, as the area that takes it reads it, or what it is when
/// that can't be read.
fn read(channel: u16, id: u64, field: u32, case: FromDaemon) -> Told {
    let event = match &case {
        FromDaemon::Event(e) => Some(e.seq),
        _ => None,
    };
    match (areas::told(id, case), event) {
        (Ok(msg), _) => Told::Message { channel, msg },
        (Err(e), Some(seq)) => Told::ChangeUnread { seq, why: format!("{e:#}") },
        (Err(e), None) => Told::Unreadable { channel, id, field, why: format!("{e:#}") },
    }
}

/// `msg` on `channel` as its frame's body: none for a message no area of
/// major 1 carries yet, which isn't said.
pub fn encode_client(channel: u16, msg: &ClientMsg) -> Option<Vec<u8>> {
    let message = areas::ask(msg)?;
    let envelope = wire::ToDaemon { channel: channel.into(), id: msg.id().unwrap_or(0), message: Some(message) };
    Some(envelope.encode_to_vec())
}
