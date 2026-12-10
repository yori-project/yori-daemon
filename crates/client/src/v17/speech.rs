//! How one connection's frames are said and read: in legacy, in the
//! shape of the version its daemon speaks, or in major 1. Chosen once, as
//! the connection is greeted; everything else in the client works with
//! Yori's own messages, whichever it is.

use super::unread::{Unread, UnreadKind};
use crate::Error;
use bytes::Bytes;
use yori_proto::m1::{self, Told};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// How a connection speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Speech {
    /// Legacy, in the shape of `version` ([`proto::daemon_version`]).
    Legacy { version: u32 },
    /// Major 1: Protocol Buffers envelopes. Clients don't offer it until
    /// it carries every message they send; tests reach it through
    /// [`crate::Client::connect_in_major_one_for_tests`].
    #[cfg_attr(
        not(feature = "test-hooks"),
        expect(dead_code, reason = "offered by tests only, until it carries every message")
    )]
    One,
}

impl Speech {
    /// `msg` on `channel`, as this connection says it. In major 1 a
    /// message no area carries yet is an error, never sent.
    pub(super) fn frame(self, channel: u16, msg: &ClientMsg) -> Result<Bytes, Error> {
        let frame = match self {
            Speech::Legacy { version } => {
                proto::encode_client_on(channel, msg, version).map_err(|e| Error::NotAnswered(format!("{e:#}")))?
            }
            Speech::One => m1::encode_client(channel, msg)
                .ok_or_else(|| Error::NotAnswered(format!("{} isn't said in major 1 yet", msg.kind())))?,
        };
        Ok(Bytes::from(frame))
    }

    /// What `frame` is. In major 1, the daemon saying it doesn't know a
    /// request, refusing one by itself (a value out of range), or an answer
    /// this client can't read, is that request's error on channel 0, where
    /// its answer is waited for.
    pub(super) fn read(self, frame: &[u8]) -> Read {
        match self {
            Speech::Legacy { version } => match proto::decode_server_on(frame, version) {
                Ok((channel, msg)) => Read::Message(channel, Box::new(msg)),
                Err(e) => unread(e),
            },
            Speech::One => m1::decode_told(frame).map_or_else(unread, read_told),
        }
    }
}

/// What a frame from the daemon is, as this client takes it.
pub(super) enum Read {
    /// A message, on its channel.
    Message(u16, Box<ServerMsg>),
    /// Event `seq`, whose change this client can't read (`why`, for its
    /// log): its listing missed it, and takes a fresh snapshot.
    ChangeUnread { seq: u64, why: String },
    /// Something it can't read that answers no request: passed over, and
    /// logged.
    Unread(Unread),
}

/// A frame that doesn't decode, for `e`.
fn unread(e: impl std::fmt::Display) -> Read {
    Read::Unread(Unread { kind: UnreadKind::Frame, why: format!("{e:#}") })
}

/// What `told`, read in major 1, is to this client.
pub(super) fn read_told(told: Told) -> Read {
    let error = |id, message| Read::Message(0, Box::new(ServerMsg::Error { id: Some(id), message }));
    match told {
        Told::Message { channel, msg } => Read::Message(channel, Box::new(msg)),
        Told::Unsupported(unknown) => {
            error(unknown.id, format!("the daemon doesn't know this request (field {})", unknown.field))
        }
        Told::Refused(refusal) => error(refusal.id, refusal.why),
        Told::Unreadable { id, why, .. } if id != 0 => error(id, format!("its answer couldn't be read: {why}")),
        Told::Unknown { id, field, .. } if id != 0 => {
            error(id, format!("its answer is of a kind this build doesn't know (field {field})"))
        }
        Told::ChangeUnread { seq, why } => Read::ChangeUnread { seq, why },
        Told::Unreadable { channel, field, why, .. } => {
            let why = format!("on channel {channel}: {why}");
            Read::Unread(Unread { kind: UnreadKind::Message { field }, why })
        }
        Told::Unknown { channel, field, .. } => {
            let why = format!("on channel {channel}, of a kind this build doesn't know (field {field})");
            Read::Unread(Unread { kind: UnreadKind::Message { field }, why })
        }
    }
}
