//! What a client reads from a daemon after the greeting.

use super::{Refusal, Unsupported, channel_of};
use crate::wire::yori::client::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;

/// A frame from a daemon after its greeting, as this client reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// The daemon doesn't know the request with this id.
    Unsupported(Unsupported),
    /// The daemon refused the request with this id by itself.
    Refused(Refusal),
    /// A message this client doesn't know, passed over.
    Unknown,
}

/// The [`Told`] in a frame from a daemon. A channel out of range, a
/// frame that doesn't decode or a second greeting is an error.
pub fn decode_told(frame: &[u8]) -> Result<Told> {
    let envelope = wire::FromDaemon::decode(frame).context("decoding a message")?;
    let channel = channel_of(envelope.channel)?;
    match envelope.message {
        None => Ok(Told::Unknown),
        Some(FromDaemon::Unsupported(u)) => {
            Ok(Told::Unsupported(Unsupported { channel, id: envelope.id, field: u.field }))
        }
        Some(FromDaemon::RequestRefused(r)) => Ok(Told::Refused(Refusal { id: envelope.id, why: r.why })),
        Some(FromDaemon::Welcome(_) | FromDaemon::Refused(_)) => bail!("the daemon greeted this client twice"),
    }
}
