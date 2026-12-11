//! Major 1's first frames: the client's hello, and the daemon's welcome
//! or refusal.

use super::capabilities;
use crate::wire::yori::client::m1 as wire;
use crate::{Build, Made, Role};
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

/// The client's first frame: who connects and what it can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// The name its person goes by in sessions, for others to see; never
    /// an identity or a role.
    pub name: String,
    pub capabilities: Vec<String>,
}

/// The daemon's answer to [`Hello`], the first frame back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Greeting {
    Welcome(Welcome),
    /// The connection is refused, in words for a person, and closes.
    Refused(String),
}

/// The connection is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    /// This connection's member id in every session it joins.
    pub client_id: u64,
    /// The most the connection's grant gives, for the client to show; the
    /// daemon decides every request by the grant itself.
    pub role: Role,
    pub capabilities: Vec<String>,
    pub build: Build,
}

/// `hello` as its frame's body.
pub fn encode_hello(hello: &Hello) -> Vec<u8> {
    let hello = wire::Hello { name: hello.name.clone(), capabilities: hello.capabilities.clone() };
    wire::ToDaemon { channel: 0, id: 0, message: Some(ToDaemon::Hello(hello)) }.encode_to_vec()
}

/// The [`Hello`] a connection's first frame holds: anything else is an
/// error.
pub fn decode_hello(frame: &[u8]) -> Result<Hello> {
    let envelope = wire::ToDaemon::decode(frame).context("decoding the hello")?;
    let Some(ToDaemon::Hello(hello)) = envelope.message else { bail!("the client didn't start with Hello") };
    Ok(Hello { name: hello.name, capabilities: capabilities(hello.capabilities)? })
}

/// `greeting` as its frame's body.
pub fn encode_greeting(greeting: &Greeting) -> Vec<u8> {
    let message = match greeting {
        Greeting::Welcome(w) => FromDaemon::Welcome(wire::Welcome {
            client_id: w.client_id,
            role: wire_role(w.role).into(),
            capabilities: w.capabilities.clone(),
            build: Some(wire_build(&w.build)),
        }),
        Greeting::Refused(why) => FromDaemon::Refused(wire::Refused { why: why.clone() }),
    };
    wire::FromDaemon { channel: 0, id: 0, message: Some(message) }.encode_to_vec()
}

/// The [`Greeting`] a daemon's first frame holds. A welcome without a
/// role or a build is refused, naming what it lacks.
pub fn decode_greeting(frame: &[u8]) -> Result<Greeting> {
    let envelope = wire::FromDaemon::decode(frame).context("decoding the greeting")?;
    match envelope.message {
        Some(FromDaemon::Welcome(w)) => Ok(Greeting::Welcome(welcome(w)?)),
        Some(FromDaemon::Refused(r)) => Ok(Greeting::Refused(r.why)),
        _ => bail!("the daemon didn't answer the hello"),
    }
}

fn welcome(w: wire::Welcome) -> Result<Welcome> {
    let role = match w.role() {
        wire::Role::Viewer => Role::Viewer,
        wire::Role::Editor => Role::Editor,
        wire::Role::Owner => Role::Owner,
        wire::Role::Unspecified => bail!("a welcome without a role"),
    };
    let build = build_of(w.build.context("a welcome without a build")?);
    Ok(Welcome { client_id: w.client_id, role, capabilities: capabilities(w.capabilities)?, build })
}

/// A daemon's build as major 1 says it. One said released without a
/// commit is read as a build that doesn't say, and logged: a released
/// build always says its commit.
pub(super) fn build_of(b: wire::Build) -> Build {
    let made = match (b.commit.is_empty(), b.released) {
        (false, true) => Made::Released { commit: b.commit },
        (false, false) => Made::Local { commit: b.commit },
        (true, false) => Made::Unsaid,
        (true, true) => {
            tracing::warn!(release = %b.release, build = %b.build, "a daemon said its build was released without its commit: read as a build that doesn't say");
            Made::Unsaid
        }
    };
    Build { release: b.release, build: b.build, made }
}

/// `b` as major 1 says it.
pub(super) fn wire_build(b: &Build) -> wire::Build {
    let commit = b.made.commit().unwrap_or_default().to_string();
    wire::Build { release: b.release.clone(), build: b.build.clone(), commit, released: b.made.released() }
}

fn wire_role(role: Role) -> wire::Role {
    match role {
        Role::Viewer => wire::Role::Viewer,
        Role::Editor => wire::Role::Editor,
        Role::Owner => wire::Role::Owner,
    }
}
