//! The holder protocol in major 1: each frame's body is an envelope
//! (`ToHolder`, `FromHolder`, in `proto/yori/holder/m1/`), turned into
//! Yori's own types here, where it arrives, and checked here.
//!
//! The first frame each way is the [`Hello`]. After it a message the
//! other side doesn't know (a later release's: its `oneof` arrives unset)
//! is [`Received::Unknown`], and one with a value out of range, a field it
//! needs missing, or a path, an argument or an environment variable that
//! isn't UTF-8 (a cgroup's directory is taken as its bytes) is
//! [`Received::Refused`]: either is passed over alone,
//! and the connection carries on. Bytes that aren't an envelope, or a
//! second hello, end it.

mod checked;
mod from_holder;
mod to_holder;

pub use from_holder::{decode_from_holder, encode_from_holder, pieces};
pub use to_holder::{decode_to_holder, encode_to_holder};

use super::Hello;
use crate::wire::yori::holder::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::Message as _;

/// A message as it arrived, after the hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received<T> {
    /// One this release knows, checked.
    Message(T),
    /// One this release doesn't know (a later release of the major's):
    /// passed over.
    Unknown,
    /// One refused alone, saying why: a value out of range, or a field it
    /// needs missing.
    Refused(String),
}

/// The daemon's hello as its frame's body.
pub fn encode_hello_to_holder(hello: &Hello) -> Vec<u8> {
    let message = wire::to_holder::Message::Hello(wire_hello(hello));
    wire::ToHolder { message: Some(message) }.encode_to_vec()
}

/// The [`Hello`] a daemon's first frame holds: anything else is an error.
pub fn decode_hello_to_holder(frame: &[u8]) -> Result<Hello> {
    let envelope = wire::ToHolder::decode(frame).context("decoding the daemon's hello")?;
    let Some(wire::to_holder::Message::Hello(hello)) = envelope.message else {
        bail!("the daemon didn't start with its hello")
    };
    own_hello(hello)
}

/// A holder's hello as its frame's body.
pub fn encode_hello_from_holder(hello: &Hello) -> Vec<u8> {
    let message = wire::from_holder::Message::Hello(wire_hello(hello));
    wire::FromHolder { message: Some(message) }.encode_to_vec()
}

/// The [`Hello`] a holder's first frame holds: anything else is an error.
pub fn decode_hello_from_holder(frame: &[u8]) -> Result<Hello> {
    let envelope = wire::FromHolder::decode(frame).context("decoding the holder's hello")?;
    let Some(wire::from_holder::Message::Hello(hello)) = envelope.message else {
        bail!("the holder didn't start with its hello")
    };
    own_hello(hello)
}

fn wire_hello(hello: &Hello) -> wire::HolderHello {
    wire::HolderHello {
        release: hello.release.clone(),
        build: hello.build.clone(),
        pid: hello.pid,
        instance: hello.instance,
        capabilities: hello.capabilities.clone(),
    }
}

fn own_hello(hello: wire::HolderHello) -> Result<Hello> {
    Ok(Hello {
        release: hello.release,
        build: hello.build,
        pid: hello.pid,
        instance: hello.instance,
        capabilities: crate::m1::capabilities(hello.capabilities)?,
    })
}

/// A width said as a `uint32`, checked into a `u16`.
fn cols(value: u32) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("a width of {value} columns is past {}", u16::MAX))
}

/// A height said as a `uint32`, checked into a `u16`.
fn rows(value: u32) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("a height of {value} rows is past {}", u16::MAX))
}

#[cfg(test)]
mod tests;
