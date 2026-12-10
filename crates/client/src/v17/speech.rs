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

    /// What `frame` is. In major 1, the daemon refusing a request by
    /// itself (a value out of range) is that request's error on channel 0,
    /// where its answer is waited for; the daemon saying it doesn't know a
    /// request, or an answer this client can't read, is that request not
    /// answered.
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
    /// Request `id` got nothing this client can read on channel 0 (the
    /// daemon doesn't know the request, or its answer, of the envelope's
    /// `field`, can't be read), and why: logged, and whoever waits for it
    /// is told so, never as the daemon's refusal.
    NotAnswered { id: u64, field: u32, why: String },
    /// A message on a channel other than 0 this client can't read, of the
    /// envelope's `field`, and why: the answer to request `id` that opened
    /// `channel`, or (`id` 0) one on a channel already open. Logged, and
    /// the reader closes a channel an unreadable answer opened, and ends
    /// whatever reads one already open.
    UnreadOnChannel { channel: u16, id: u64, field: u32, why: String },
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
    match told {
        Told::Message { channel, msg } => Read::Message(channel, Box::new(msg)),
        Told::Unsupported(unknown) => Read::NotAnswered {
            id: unknown.id,
            field: unknown.field,
            why: format!("the daemon doesn't know this request (field {})", unknown.field),
        },
        Told::Refused(refusal) => {
            Read::Message(0, Box::new(ServerMsg::Error { id: Some(refusal.id), message: refusal.why }))
        }
        Told::Unreadable { channel, id, field, why } => not_read(channel, id, field, why),
        Told::Unknown { channel, id, field } => {
            not_read(channel, id, field, format!("of a kind this build doesn't know (field {field})"))
        }
        Told::ChangeUnread { seq, why } => Read::ChangeUnread { seq, why },
    }
}

/// A message this client couldn't read, of the envelope's `field`, and
/// why. An answer to request `id` on channel 0 leaves that request not
/// answered; one on another channel is kept with it, for the reader;
/// anything else is passed over, for the log.
fn not_read(channel: u16, id: u64, field: u32, why: String) -> Read {
    match (channel, id) {
        (0, 0) => Read::Unread(Unread::message(channel, field, why)),
        (0, id) => Read::NotAnswered { id, field, why: format!("its answer couldn't be read: {why}") },
        (channel, id) => Read::UnreadOnChannel { channel, id, field, why },
    }
}
