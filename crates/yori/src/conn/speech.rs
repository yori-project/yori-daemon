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
    /// Major 1: Protocol Buffers envelopes. `yori restart` and `yori
    /// holders` say it to a daemon of this flow, for what legacy no longer
    /// may.
    One,
}

/// What a frame from the daemon is, as this build takes it.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// A message, on its channel.
    Message(u16, Box<ServerMsg>),
    /// Request `id` got nothing this build can read (the daemon doesn't
    /// know the request, or its answer can't be read), and why: never the
    /// daemon's own error.
    NotAnswered { id: u64, why: String },
}

/// A request the daemon left not answered, and why: an `Err` apart from
/// the daemon's own error, which is its words alone.
#[derive(Debug, PartialEq, Eq)]
pub struct NotAnswered(pub String);

impl std::fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAnswered {}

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

    /// What `frame` is: none for one this build can't read (another
    /// version's daemon) that answers no request, passed over. In major 1,
    /// the daemon refusing a request by itself is that request's error on
    /// channel 0, its words alone; the daemon not knowing a request, or an
    /// answer this build can't read, leaves the request not answered.
    pub fn read(self, frame: &[u8]) -> Option<Heard> {
        match self {
            Speech::Legacy { version } => proto::decode_server_on(frame, version)
                .ok()
                .map(|(channel, msg)| Heard::Message(channel, Box::new(msg))),
            Speech::One => m1::decode_told(frame).ok().and_then(told),
        }
    }
}

/// What `told`, read in major 1, is to this build.
fn told(told: Told) -> Option<Heard> {
    let not_answered = |id, why| Some(Heard::NotAnswered { id, why });
    match told {
        Told::Message { channel, msg } => Some(Heard::Message(channel, Box::new(msg))),
        Told::Unsupported(unknown) => {
            not_answered(unknown.id, format!("the daemon doesn't know this request (field {})", unknown.field))
        }
        Told::Refused(refusal) => {
            Some(Heard::Message(0, Box::new(ServerMsg::Error { id: Some(refusal.id), message: refusal.why })))
        }
        Told::Unreadable { id, why, .. } if id != 0 => not_answered(id, format!("its answer couldn't be read: {why}")),
        Told::Unknown { id, field, .. } if id != 0 => {
            not_answered(id, format!("its answer couldn't be read: of a kind this build doesn't know (field {field})"))
        }
        Told::Unreadable { .. } | Told::ChangeUnread { .. } | Told::Unknown { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::Conn;
    use super::*;

    /// The daemon not knowing a request, or an answer this build can't
    /// read, leaves the request not answered, apart from the daemon's own
    /// error, as the client crate says it: only a refusal is the daemon's.
    #[tokio::test]
    async fn a_request_the_daemon_doesnt_know_is_not_answered_and_a_refusal_is_its_own_error() {
        let unknown = m1::encode_unsupported(&m1::Unsupported { channel: 0, id: 1, field: 900 });
        let e = asked_and_answered(unknown).await;
        let not_answered = e.downcast_ref::<NotAnswered>().expect("not answered");
        assert_eq!(not_answered.0, "the daemon doesn't know this request (field 900)");
        // `FromDaemon`'s field 900, empty, answering request 1: a kind no release has.
        let later = vec![0x10, 1, 0xa2, 0x38, 0];
        let e = asked_and_answered(later).await;
        let not_answered = e.downcast_ref::<NotAnswered>().expect("not answered");
        assert_eq!(not_answered.0, "its answer couldn't be read: of a kind this build doesn't know (field 900)");
        let e = asked_and_answered(m1::encode_refusal(&m1::Refusal { id: 1, why: "refused by itself".into() })).await;
        assert!(e.downcast_ref::<NotAnswered>().is_none(), "{e:#}");
        assert_eq!(format!("{e:#}"), "refused by itself");
    }

    /// The `Err` a request on a major 1 connection gets from a daemon
    /// that answers it with `answer`.
    async fn asked_and_answered(answer: Vec<u8>) -> anyhow::Error {
        let (client, daemon) = tokio::io::duplex(64 << 10);
        let (cr, cw) = tokio::io::split(client);
        let (dr, dw) = tokio::io::split(daemon);
        let (mut dr, mut dw) = (proto::reader(dr), proto::writer(dw));
        let mut conn = Conn::new(Box::new(cr), Box::new(cw), Speech::One);
        let daemon = async move {
            proto::recv_frame(&mut dr).await.unwrap().expect("a request");
            proto::send_frame(&mut dw, Bytes::from(answer)).await.unwrap();
            (dr, dw)
        };
        let (asked, _daemon) = tokio::join!(conn.request(|id| ClientMsg::Status { id }), daemon);
        asked.expect_err("answered")
    }
}
