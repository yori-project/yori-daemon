//! The version 2 bridge: the little of protocol version 2 that `yori
//! restart` still speaks, so a daemon of an M2 build (which serves versions
//! 1 to 3, never 4) can be asked to hand its terminals over to this one. Only
//! `Status` and `Handover` are sent, and only their answers, an `Error` and the
//! version 2 `Welcome` are read; nothing else of versions 1 to 3 is left in
//! this build.
//!
//! Version 2 frames carry no channel: each is a postcard enum, its variant
//! number first. The numbers here are the ones versions 1 to 3 gave (they
//! only ever added variants at the end), and the bodies ([`BuildInfo`],
//! [`DaemonStatus`]) encode as they did then. The hello is [`crate::Hello`]
//! with version [`VERSION`]; the new daemon reads M2's state files and
//! adopts its holders itself.

use crate::{BuildInfo, DaemonStatus, Role};
use anyhow::{Context as _, Result, bail};
use serde::Serialize;

/// The version this bridge says hello with: the oldest that has `Status`
/// and `Handover`, and one every M2 daemon serves.
pub const VERSION: u32 = 2;

/// What the bridge asks an older daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Version 2's `ClientMsg::Status` (variant 11): the reply is `Status`.
    Status,
    /// Version 2's `ClientMsg::Handover` (variant 12): the reply is `HandoverOk`.
    Handover { successor: BuildInfo, force: bool, check: bool },
}

/// What the bridge reads from an older daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Version 2's `ServerMsg::Welcome` (variant 0).
    Welcome { client_id: u64, role: Role },
    /// Variant 10.
    Error(String),
    /// Variant 11.
    Status(DaemonStatus),
    /// Variant 12.
    HandoverOk { terminals: u32 },
    /// Any other variant (by number), which the bridge never asked for.
    Other(u32),
}

const WELCOME: u32 = 0;
const ERROR: u32 = 10;
const STATUS: u32 = 11;
const HANDOVER: u32 = 12;

/// `request` as a version 2 frame's bytes.
pub fn encode(request: &Request) -> Result<Vec<u8>> {
    fn tagged(tag: u32, body: &impl Serialize) -> Result<Vec<u8>> {
        let frame = postcard::to_stdvec(&tag)?;
        Ok(postcard::to_extend(body, frame)?)
    }
    match request {
        Request::Status => tagged(STATUS, &()),
        Request::Handover { successor, force, check } => tagged(HANDOVER, &(successor, force, check)),
    }
    .context("encoding a version 2 request")
}

/// A version 2 frame from an older daemon.
pub fn decode(frame: &[u8]) -> Result<Answer> {
    let (tag, body) = postcard::take_from_bytes::<u32>(frame).context("decoding a version 2 message")?;
    let answer = match tag {
        WELCOME => {
            postcard::from_bytes::<(u64, Role)>(body).map(|(client_id, role)| Answer::Welcome { client_id, role })
        }
        ERROR => postcard::from_bytes(body).map(Answer::Error),
        STATUS => postcard::from_bytes(body).map(Answer::Status),
        HANDOVER => postcard::from_bytes(body).map(|terminals| Answer::HandoverOk { terminals }),
        other => return Ok(Answer::Other(other)),
    };
    match answer {
        Ok(a) => Ok(a),
        Err(e) => bail!("decoding a version 2 message (variant {tag}): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EndedTerminal, HolderInfo, TerminalStatus};

    fn build() -> BuildInfo {
        BuildInfo { version: "0.1.0".into(), build: "ab".into(), generation: 1, holder_revision: 4, state_format: 5 }
    }

    #[test]
    fn the_bridge_says_what_an_m2_daemon_reads() {
        // Byte for byte what an M2 `yori restart` sent: `ClientMsg::Status`
        // was variant 11 and `Handover` variant 12, with a `BuildInfo`
        // (version, build, generation, holder revision, state format) and
        // two booleans.
        assert_eq!(encode(&Request::Status).unwrap(), [11]);
        let handover = encode(&Request::Handover { successor: build(), force: true, check: false }).unwrap();
        assert_eq!(handover, [12, 5, b'0', b'.', b'1', b'.', b'0', 2, b'a', b'b', 1, 4, 5, 1, 0]);
    }

    #[test]
    fn the_bridge_reads_what_an_m2_daemon_answers() {
        assert_eq!(decode(&[0, 7, 2]).unwrap(), Answer::Welcome { client_id: 7, role: Role::Owner });
        assert_eq!(decode(&[10, 2, b'n', b'o']).unwrap(), Answer::Error("no".into()));
        assert_eq!(decode(&[12, 3]).unwrap(), Answer::HandoverOk { terminals: 3 });
        // M2's `Lost` (14): never asked for, but read without failing.
        assert_eq!(decode(&[14]).unwrap(), Answer::Other(14));
        let status = DaemonStatus {
            build: crate::Build { release: "0.1.0".into(), build: "ab".into() },
            pid: 9,
            holders: vec![HolderInfo {
                build: "ab".into(),
                version: "0.1.0".into(),
                generation: 1,
                revision: 3,
                pid: Some(10),
                terminals: 1,
                current: true,
                problem: None,
            }],
            terminals: vec![TerminalStatus {
                name: "pair".into(),
                holder: "ab".into(),
                approximate: None,
                unreachable: false,
            }],
            lost: vec![],
            ended: vec![EndedTerminal { name: "old".into(), code: Some(1) }],
            left_alone: Vec::new(),
            set_aside: Vec::new(),
        };
        // As an M2 daemon encodes `ServerMsg::Status(status)`: variant 11, then the status.
        let mut frame = vec![11];
        frame.extend(postcard::to_stdvec(&status).unwrap());
        assert_eq!(decode(&frame).unwrap(), Answer::Status(status));
        assert!(decode(&[11, 0xff]).is_err());
        assert!(decode(&[]).is_err());
    }
}
