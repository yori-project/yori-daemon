//! Moving's frames, each way: the same frames, field for field.

use crate::legacy::quic::moving::{Frame, Token};
use crate::quic::moving::frame::{Frame as Own, Token as OwnToken};

impl From<Own> for Frame {
    fn from(frame: Own) -> Frame {
        match frame {
            Own::Data { at, bytes } => Frame::Data { at, bytes },
            Own::Ack(delivered) => Frame::Ack(delivered),
            Own::Finish { at } => Frame::Finish { at },
            Own::Resume { token, number } => Frame::Resume { token: Token(token.0), number },
            Own::Resumed { delivered } => Frame::Resumed { delivered },
            Own::Moved { delivered } => Frame::Moved { delivered },
        }
    }
}

impl From<Frame> for Own {
    fn from(frame: Frame) -> Own {
        match frame {
            Frame::Data { at, bytes } => Own::Data { at, bytes },
            Frame::Ack(delivered) => Own::Ack(delivered),
            Frame::Finish { at } => Own::Finish { at },
            Frame::Resume { token, number } => Own::Resume { token: OwnToken(token.0), number },
            Frame::Resumed { delivered } => Own::Resumed { delivered },
            Frame::Moved { delivered } => Own::Moved { delivered },
        }
    }
}
