//! How a connection is spoken to, by the major it settled on: legacy (at
//! 0.1.1's version, the only one let in) or major 1. Reading and saying
//! a message differ by major here, at the edge, and nowhere else: what a
//! connection is served, every permission, its grant and its registration
//! for trust changes are one for both.

use crate::version;
use anyhow::{Context as _, Result};
use bytes::Bytes;
use yori_proto::m1::{self, Request};
use yori_proto::{self as proto, Build, ClientMsg, PROTOCOL_VERSION, ServerMsg, Welcome};

/// The major a connection speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Speech {
    Legacy,
    One,
}

/// A frame from a client, as its major reads it.
pub(crate) enum Heard {
    /// A message, on its channel.
    Message(u16, ClientMsg),
    /// One this daemon answers at once in the major's own words (a
    /// message it doesn't know, or one refused alone), the connection
    /// carrying on: the answer's frame.
    Answered(Bytes),
    /// One this build can't read: told so on its channel, the connection
    /// carrying on.
    Unreadable(u16, Box<ServerMsg>),
    /// One refused as it is heard, told so on its channel, the connection
    /// carrying on.
    Refused(u16, Box<ServerMsg>),
}

/// A message to a client, as its major says it.
pub(crate) enum Said {
    Frame(Bytes),
    /// One its major doesn't carry: never sent, why in words.
    NotCarried(String),
}

impl Speech {
    /// What a daemon's welcome lists it can do: in legacy, 0.1.1's frozen
    /// list, so a client of 0.1.1 is never sent a name from after it; in
    /// major 1, every capability registered.
    pub(crate) fn capabilities(self) -> Vec<String> {
        let listed = match self {
            Speech::Legacy => proto::legacy::CAPABILITIES,
            Speech::One => proto::CAPABILITIES,
        };
        listed.iter().map(|c| c.to_string()).collect()
    }

    /// The frame that welcomes a connection: in major 1 with `build`.
    pub(crate) fn welcome(self, welcome: Welcome, build: Build) -> Result<Bytes> {
        let frame = match self {
            Speech::Legacy => proto::encode_greeting(&proto::Greeting::Welcome(welcome))?,
            Speech::One => {
                let Welcome { client_id, role, capabilities } = welcome;
                m1::encode_greeting(&m1::Greeting::Welcome(m1::Welcome { client_id, role, capabilities, build }))
            }
        };
        Ok(Bytes::from(frame))
    }

    /// What `frame` from a client is. An error ends the connection: in
    /// major 1, a frame that isn't an envelope, or a second hello.
    pub(crate) fn heard(self, frame: &[u8]) -> Result<Heard> {
        match self {
            Speech::Legacy => Ok(heard_in_legacy(frame)),
            Speech::One => Ok(match m1::decode_request(frame)? {
                Request::Message { channel, msg } => Heard::Message(channel, msg),
                Request::Unknown(unsupported) => Heard::Answered(Bytes::from(m1::encode_unsupported(&unsupported))),
                Request::Refused(refusal) => Heard::Answered(Bytes::from(m1::encode_refusal(&refusal))),
                Request::Answered(answer) => {
                    Heard::Answered(Bytes::from(m1::encode_server(0, &answer).context("major 1 carries its answer")?))
                }
            }),
        }
    }

    /// `msg` on `channel`, as this major says it.
    pub(crate) fn said(self, channel: u16, msg: &ServerMsg) -> Result<Said> {
        match self {
            Speech::Legacy => Ok(Said::Frame(Bytes::from(proto::encode_on(channel, msg)?))),
            Speech::One => Ok(match m1::encode_server(channel, msg) {
                Some(frame) => Said::Frame(Bytes::from(frame)),
                None => Said::NotCarried("major 1 doesn't carry it yet".into()),
            }),
        }
    }
}

/// The release whose protocol is legacy: the oldest a daemon speaks to.
pub(crate) const LEGACY_RELEASE: &str = "0.1.1";

/// The first release whose files [`LEGACY_RELEASE`] can't read.
const FIRST_AFTER_LEGACY: &str = "0.1.2";

/// Why a hand-over heard in legacy is refused, `force` or not: only a
/// release before [`FIRST_AFTER_LEGACY`] speaks it, and that one can't read
/// the files of this machine, which runs this build's release.
fn going_back_refused() -> String {
    let running = version::release_of(version::current());
    format!(
        "this machine runs Yori {running}, whose files {LEGACY_RELEASE} can't read: install {FIRST_AFTER_LEGACY} or later"
    )
}

/// Why a checked end heard in legacy is refused: legacy has no way to say
/// who is on a terminal, so nothing is ended. It names the release that
/// brought the checked end, as the capability registry gives it.
fn checked_end_refused() -> String {
    let since = yori_proto::capability::CHECKED_END_SINCE;
    format!("a checked end needs a client of Yori {since} or later: nothing was ended")
}

/// A legacy frame: one this build can't read is answered with an error on
/// its channel, and so is every hand-over and checked end, refused; the
/// rest go on.
fn heard_in_legacy(frame: &[u8]) -> Heard {
    match proto::decode_on(frame) {
        Ok((channel, msg)) => match refused_in_legacy(&msg) {
            Some((id, message)) => Heard::Refused(channel, Box::new(ServerMsg::Error { id: Some(id), message })),
            None => Heard::Message(channel, msg),
        },
        Err(e) => {
            let channel = postcard::take_from_bytes::<u16>(frame).map_or(0, |(c, _)| c);
            let message = format!(
                "this daemon couldn't read that message ({e:#}): it speaks protocol {PROTOCOL_VERSION}, so it may \
                 be from another version of Yori"
            );
            Heard::Unreadable(channel, Box::new(ServerMsg::Error { id: None, message }))
        }
    }
}

/// The id of `msg`, and why, if legacy refuses it: a hand-over in any
/// shape, or a checked end.
fn refused_in_legacy(msg: &ClientMsg) -> Option<(u64, String)> {
    if let ClientMsg::EndChecked { id, .. } = msg {
        return Some((*id, checked_end_refused()));
    }
    hand_over_id(msg).map(|id| (id, going_back_refused()))
}

/// The id of `msg` if it asks for a hand-over, in any shape.
fn hand_over_id(msg: &ClientMsg) -> Option<u64> {
    match msg {
        ClientMsg::LegacyHandover { id, .. }
        | ClientMsg::LegacyHandoverInPlace { id, .. }
        | ClientMsg::Handover { id, .. }
        | ClientMsg::HandoverInPlace { id, .. } => Some(*id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::capability::FILES_NOT_READ_NEWS;

    /// A client of 0.1.1 is welcomed with 0.1.1's own list, frozen, so it
    /// is never sent a name registered after it; one of major 1 with every
    /// capability registered.
    #[test]
    fn legacy_is_welcomed_with_its_frozen_capabilities_and_major_1_with_every_one() {
        let legacy = Speech::Legacy.capabilities();
        assert_eq!(legacy, proto::legacy::CAPABILITIES, "legacy's frozen list");
        assert!(!legacy.iter().any(|c| c == FILES_NOT_READ_NEWS));
        assert_eq!(Speech::One.capabilities(), proto::CAPABILITIES);
        assert!(Speech::One.capabilities().iter().any(|c| c == FILES_NOT_READ_NEWS));
    }
}
