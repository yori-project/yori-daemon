//! The client protocol in major 1: each frame's body is an envelope
//! (`ToDaemon`, `FromDaemon`, in `proto/yori/client/m1/`), turned into
//! Yori's own types here, where it arrives, and checked here.
//!
//! A connection opens with the client's [`Hello`] and the daemon's
//! [`Greeting`]; no hello carries a version, and what each side can do is
//! its capabilities. After them, a request whose message a daemon doesn't
//! know arrives with its `oneof` unset and is answered [`Unsupported`] on
//! its channel and id ([`Request`]); a client passes over a message it
//! doesn't know ([`Told`]).
//!
//! Each area's messages are cases of the envelopes' `oneof`s, each turned
//! into its `ClientMsg` or `ServerMsg` by the area's own module, which
//! checks it there ([`areas`] lists them, and says how to add one). A
//! message no area carries isn't said in major 1 ([`encode_client`],
//! [`encode_server`]): only legacy's own, which no client or daemon of
//! this flow says.

mod access;
mod agent_handover;
mod agent_tools;
mod answers;
mod app_bridge;
mod areas;
mod browser;
mod channel;
mod chat;
mod chat_refusal;
mod chat_status;
mod checked;
mod control;
mod files;
mod first;
mod forwards;
mod handover;
mod history;
mod leaving;
mod listing;
mod mic;
mod orchestration;
mod people;
mod ports;
mod request;
mod sandbox;
mod sessions;
mod setup;
mod status;
mod structure;
mod terminals;
mod times;
mod told;
mod updates;
mod worktrees;

pub use first::{Greeting, Hello, Welcome, decode_greeting, decode_hello, encode_greeting, encode_hello};
pub use request::{Refusal, Request, Unsupported, decode_request, encode_refusal, encode_server, encode_unsupported};
pub use told::{Told, decode_told, encode_client};

use crate::MAX_CHANNELS;
use anyhow::{Result, bail};

/// The most capabilities either side lists.
pub const MAX_CAPABILITIES: usize = 256;

/// The most bytes of one capability's name.
pub const MAX_CAPABILITY: usize = 64;

/// The most bytes of a hello's frame, held to it before anything in it is
/// decoded, so a hello can't make millions of empty names: room for every
/// capability at its longest, each with its tag and length (256 × 66
/// bytes), and a name.
pub const MAX_HELLO: usize = 64 << 10;

/// The capabilities a hello or a welcome lists, checked against
/// [`MAX_CAPABILITIES`] and [`MAX_CAPABILITY`].
pub(crate) fn capabilities(listed: Vec<String>) -> Result<Vec<String>> {
    if listed.len() > MAX_CAPABILITIES {
        bail!("{} capabilities listed: the most is {MAX_CAPABILITIES}", listed.len());
    }
    if let Some(long) = listed.iter().find(|c| c.len() > MAX_CAPABILITY) {
        bail!("a capability of {} bytes: the most is {MAX_CAPABILITY}", long.len());
    }
    Ok(listed)
}

/// The channel an envelope says, checked into range.
fn channel_of(channel: u32) -> Result<u16> {
    match u16::try_from(channel) {
        Ok(c) if c <= MAX_CHANNELS => Ok(c),
        _ => bail!("there is no channel {channel}: channels go up to {MAX_CHANNELS}"),
    }
}

#[cfg(test)]
mod tests;
