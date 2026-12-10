//! A connection's first two frames: the client's hello and the daemon's greeting.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Role;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

/// The client's first frame, on every connection: the protocol version it
/// speaks and the name its person goes by. Encoded as variant 0, then the
/// two fields, so a daemon of any build reads which version a client speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub version: u32,
    pub name: String,
}

/// The daemon's answer to `Hello`, without a channel: the last frame
/// before channels begin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Greeting {
    Welcome(Welcome),
    /// Encoded as variant 10, then the text.
    Refused(String),
}

/// The connection is accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub client_id: u64,
    pub role: Role,
    pub capabilities: Vec<String>,
}

/// How `Hello` is encoded: variant 0 of an enum.
#[derive(Serialize, Deserialize)]
enum HelloFrame {
    Hello { version: u32, name: String },
}

/// The variant number a refusal is encoded as.
const REFUSED: u8 = 10;

/// A [`Hello`] as its frame's bytes.
pub fn encode_hello(hello: &Hello) -> Result<Vec<u8>> {
    let frame = HelloFrame::Hello { version: hello.version, name: hello.name.clone() };
    postcard::to_stdvec(&frame).context("encoding the hello")
}

/// The [`Hello`] in a connection's first frame.
pub fn decode_hello(frame: &[u8]) -> Result<Hello> {
    match postcard::from_bytes::<HelloFrame>(frame) {
        Ok(HelloFrame::Hello { version, name }) => Ok(Hello { version, name }),
        Err(_) => bail!("the client didn't start with Hello"),
    }
}

/// A [`Greeting`] as its frame's bytes.
pub fn encode_greeting(greeting: &Greeting) -> Result<Vec<u8>> {
    let (tag, body) = match greeting {
        Greeting::Welcome(w) => (0, postcard::to_stdvec(w)),
        Greeting::Refused(why) => (REFUSED, postcard::to_stdvec(why)),
    };
    let mut frame = vec![tag];
    frame.extend(body.context("encoding the greeting")?);
    Ok(frame)
}

/// The [`Greeting`] in a frame.
pub fn decode_greeting(frame: &[u8]) -> Result<Greeting> {
    match frame.split_first() {
        Some((0, rest)) => Ok(Greeting::Welcome(postcard::from_bytes(rest).context("decoding the welcome")?)),
        Some((&REFUSED, rest)) => Ok(Greeting::Refused(postcard::from_bytes(rest).context("decoding the refusal")?)),
        _ => bail!("the daemon didn't answer the hello"),
    }
}
