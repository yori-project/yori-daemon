//! How this machine is reached over the network, each way: `Net`'s
//! status, and the news of whether it goes direct.

use super::super::areas::Taken;
use super::super::checked::a_fingerprint;
use super::trust::{member_sessions_of, wire_member_session};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, DirectPaths, NetConnection, NetStatus, ServerMsg};
use anyhow::{Result, bail};
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::Net(_) => Taken::Mine(Ok(ClientMsg::Net { id })),
        other => Taken::Not(other),
    }
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    matches!(msg, ClientMsg::Net { .. }).then_some(ToDaemon::Net(wire::Net {}))
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Net(n) => net_of(n).map(|net| ServerMsg::Net { id, net }),
        FromDaemon::DirectPaths(d) => {
            direct_paths_of(d.direct_paths).map(|direct_paths| ServerMsg::DirectPaths { direct_paths })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Net { net, .. } => FromDaemon::Net(wire_net(net)),
        ServerMsg::DirectPaths { direct_paths } => {
            FromDaemon::DirectPaths(wire::DirectPathsNow { direct_paths: wire_direct_paths(*direct_paths).into() })
        }
        _ => return None,
    })
}

fn net_of(n: wire::NetStatus) -> Result<NetStatus> {
    Ok(NetStatus {
        direct_paths: direct_paths_of(n.direct_paths)?,
        listening: n.listening,
        not_listening: n.not_listening,
        problems: n.problems,
        connections: n.connections.into_iter().map(connection_of).collect::<Result<_>>()?,
    })
}

fn connection_of(c: wire::NetConnection) -> Result<NetConnection> {
    Ok(NetConnection {
        member: c.member,
        address: c.address,
        rtt_us: c.rtt_us,
        name: c.name,
        fingerprint: a_fingerprint(c.fingerprint)?,
        owner: c.owner,
        sessions: member_sessions_of(c.sessions)?,
    })
}

/// Whether direct paths are on: a value this build doesn't know (a later
/// release's reason they are off) refuses the message, since a client
/// would otherwise show a guess.
fn direct_paths_of(number: i32) -> Result<DirectPaths> {
    match wire::DirectPaths::try_from(number) {
        Ok(wire::DirectPaths::On) => Ok(DirectPaths::On),
        Ok(wire::DirectPaths::OffNetworksUnreadable) => Ok(DirectPaths::OffNetworksUnreadable),
        Ok(wire::DirectPaths::Unspecified) => bail!("whether direct paths are on is missing"),
        Err(_) => bail!("direct paths {number}, which this release doesn't know"),
    }
}

fn wire_direct_paths(direct_paths: DirectPaths) -> wire::DirectPaths {
    match direct_paths {
        DirectPaths::On => wire::DirectPaths::On,
        DirectPaths::OffNetworksUnreadable => wire::DirectPaths::OffNetworksUnreadable,
    }
}

fn wire_net(n: &NetStatus) -> wire::NetStatus {
    wire::NetStatus {
        listening: n.listening.clone(),
        not_listening: n.not_listening.clone(),
        problems: n.problems.clone(),
        connections: n.connections.iter().map(wire_connection).collect(),
        direct_paths: wire_direct_paths(n.direct_paths).into(),
    }
}

fn wire_connection(c: &NetConnection) -> wire::NetConnection {
    wire::NetConnection {
        member: c.member,
        address: c.address.clone(),
        rtt_us: c.rtt_us,
        name: c.name.clone(),
        fingerprint: c.fingerprint.0.to_vec(),
        owner: c.owner,
        sessions: c.sessions.iter().map(wire_member_session).collect(),
    }
}
