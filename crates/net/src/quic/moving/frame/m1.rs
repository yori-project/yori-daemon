//! Moving's frames in major 1: each one `MoveFrame`
//! (`proto/yori/move/m1/`), turned into Yori's own [`Frame`] where it
//! arrives and checked there. One whose `oneof` arrives unset is of a kind
//! a later release added: passed over, as a field this build doesn't know
//! is.

use super::{Frame, MOST_DATA, Token};
use crate::wire::yori::r#move::m1 as wire;
use prost::Message as _;
use std::io::{Error, ErrorKind};
use wire::move_frame::Frame as Case;

/// `frame` as its frame's body.
pub(super) fn encode(frame: Frame) -> Vec<u8> {
    let case = match frame {
        Frame::Data { at, bytes } => Case::Data(wire::Data { at, bytes }),
        Frame::Ack(delivered) => Case::Ack(wire::Ack { delivered }),
        Frame::Finish { at } => Case::Finish(wire::Finish { at }),
        Frame::Resume { token, number } => Case::Resume(wire::Resume { token: token.0.to_vec(), number }),
        Frame::Resumed { delivered } => Case::Resumed(wire::Resumed { delivered }),
        Frame::Moved { delivered } => Case::Moved(wire::Moved { delivered }),
    };
    wire::MoveFrame { frame: Some(case) }.encode_to_vec()
}

/// The frame a frame's body holds; `None` for a kind this build doesn't
/// know. An error of [`ErrorKind::InvalidData`] for one that isn't a frame.
pub(super) fn decode(body: &[u8]) -> std::io::Result<Option<Frame>> {
    let frame = wire::MoveFrame::decode(body).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
    let Some(case) = frame.frame else { return Ok(None) };
    Ok(Some(match case {
        Case::Data(data) if data.bytes.len() > MOST_DATA => {
            return Err(invalid(format!("a data frame of {} bytes is more than one carries", data.bytes.len())));
        }
        Case::Data(data) => Frame::Data { at: data.at, bytes: data.bytes },
        Case::Ack(ack) => Frame::Ack(ack.delivered),
        Case::Finish(finish) => Frame::Finish { at: finish.at },
        Case::Resume(resume) => Frame::Resume { token: token(resume.token)?, number: resume.number },
        Case::Resumed(resumed) => Frame::Resumed { delivered: resumed.delivered },
        Case::Moved(moved) => Frame::Moved { delivered: moved.delivered },
    }))
}

fn token(bytes: Vec<u8>) -> std::io::Result<Token> {
    let len = bytes.len();
    let token = bytes.try_into().map_err(|_| invalid(format!("a move's token of {len} bytes, not 16")))?;
    Ok(Token(token))
}

fn invalid(why: String) -> Error {
    Error::new(ErrorKind::InvalidData, why)
}
