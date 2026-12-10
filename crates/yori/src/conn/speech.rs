//! How a connection's frames are said and read: in legacy, in the shape
//! of the version its daemon speaks, or in major 1. Chosen once, as the
//! connection is greeted.

use anyhow::{Context as _, Result};
use bytes::Bytes;
use yori_proto::m1::{self, Told};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// How a connection speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speech {
    /// Legacy, in the shape of `version` ([`proto::daemon_version`]).
    Legacy { version: u32 },
    /// Major 1: Protocol Buffers envelopes. Only `yori restart` says it
    /// yet, to a daemon of this flow, for what legacy no longer may.
    One,
}

impl Speech {
    /// `msg` on `channel`, as this connection says it. In major 1 a
    /// message no area carries yet is an error, never sent.
    pub fn frame(self, channel: u16, msg: &ClientMsg) -> Result<Bytes> {
        let frame = match self {
            Speech::Legacy { version } => proto::encode_client_on(channel, msg, version)?,
            Speech::One => {
                m1::encode_client(channel, msg).with_context(|| format!("{} isn't said in major 1 yet", msg.kind()))?
            }
        };
        Ok(Bytes::from(frame))
    }

    /// What `frame` is, on its channel: none for one this build can't
    /// read (another version's daemon), passed over. In major 1, the daemon
    /// saying it doesn't know a request, refusing one by itself, or an
    /// answer this build can't read, is that request's error on channel 0,
    /// where its answer is waited for.
    pub fn read(self, frame: &[u8]) -> Option<(u16, ServerMsg)> {
        match self {
            Speech::Legacy { version } => proto::decode_server_on(frame, version).ok(),
            Speech::One => m1::decode_told(frame).ok().and_then(told),
        }
    }
}

/// What `told`, read in major 1, is to this build.
fn told(told: Told) -> Option<(u16, ServerMsg)> {
    let error = |id, message| Some((0, ServerMsg::Error { id: Some(id), message }));
    match told {
        Told::Message { channel, msg } => Some((channel, msg)),
        Told::Unsupported(unknown) => {
            error(unknown.id, format!("the daemon doesn't know this request (field {})", unknown.field))
        }
        Told::Refused(refusal) => error(refusal.id, refusal.why),
        Told::Unreadable { id, why, .. } if id != 0 => error(id, format!("its answer couldn't be read: {why}")),
        Told::Unknown { id, field, .. } if id != 0 => {
            error(id, format!("its answer couldn't be read: of a kind this build doesn't know (field {field})"))
        }
        Told::Unreadable { .. } | Told::ChangeUnread { .. } | Told::Unknown { .. } => None,
    }
}
