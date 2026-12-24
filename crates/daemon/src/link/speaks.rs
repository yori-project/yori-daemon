//! How the daemon speaks to one holder: major 1, or legacy at a revision,
//! each message turned into that major's bytes and back. Every holder this
//! build starts speaks major 1; legacy is for the holders of 0.1.1 and
//! older still running, spoken through the frozen `yori_proto::legacy`
//! until they drain.

use crate::state::LEGACY_MAJOR;
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use yori_proto::holder::m1::{Received, decode_from_holder, encode_to_holder};
use yori_proto::holder::{FromHolder, MAX_FRAME, ToHolder};
use yori_proto::legacy::holder as legacy;
use yori_proto::major::Major;

/// The holder protocol a link speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaks {
    /// Legacy, at `revision`: the lower of the holder's and 9, 0.1.1's.
    Legacy { revision: u32 },
    /// Major 1.
    One,
}

impl Speaks {
    /// Its protocol major's number, as a terminal's record keeps it.
    pub fn major(self) -> u32 {
        match self {
            Speaks::Legacy { .. } => LEGACY_MAJOR,
            Speaks::One => Major::One.number().into(),
        }
    }

    /// Whether the holder does what legacy's `revision` brought: a holder
    /// of major 1 does all of it.
    pub fn has(self, revision: u32) -> bool {
        match self {
            Speaks::Legacy { revision: spoken } => spoken >= revision,
            Speaks::One => true,
        }
    }

    /// The revision both speak, in legacy's terms, as a status read by a
    /// client of legacy says it: major 1 does all that 9 does.
    pub fn revision(self) -> u32 {
        match self {
            Speaks::Legacy { revision } => revision,
            Speaks::One => legacy::REVISION,
        }
    }

    /// `msg` as a frame's body in this major, within the frame limit both
    /// ends keep. A legacy holder is sent only what its revision knows: its
    /// callers ask [`Speaks::has`] first.
    pub fn encode(self, msg: ToHolder) -> Result<Bytes> {
        let frame = match self {
            Speaks::Legacy { .. } => {
                postcard::to_stdvec(&legacy::ToHolder::try_from(msg)?).context("encoding a message")?
            }
            Speaks::One => encode_to_holder(msg),
        };
        if frame.len() > MAX_FRAME {
            bail!("a message of {} bytes is past the frame limit, {MAX_FRAME}", frame.len());
        }
        Ok(frame.into())
    }

    /// The message a frame from the holder holds, in this major. Bytes it
    /// can't read are an error, which ends the connection.
    pub fn decode(self, frame: &[u8]) -> Result<Received<FromHolder>> {
        match self {
            Speaks::Legacy { .. } => {
                let msg: legacy::FromHolder = postcard::from_bytes(frame).context("decoding a message")?;
                // Its terminals' folders come only right after its terminal
                // list, which the handshake reads.
                Ok(msg.into_own().map_or(Received::Unknown, Received::Message))
            }
            Speaks::One => decode_from_holder(frame),
        }
    }
}
