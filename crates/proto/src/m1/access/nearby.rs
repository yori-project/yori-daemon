//! The machines nearby, each way: those announcing on the LAN, asked
//! once, or watched on a channel of the watch's own as they come and go.

use super::super::areas::Taken;
use super::super::checked::{a_fingerprint, u16_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, NearbyMachine, ServerMsg};
use anyhow::Result;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::Nearby(_) => Taken::Mine(Ok(ClientMsg::Nearby { id })),
        ToDaemon::WatchNearby(_) => Taken::Mine(Ok(ClientMsg::WatchNearby { id })),
        other => Taken::Not(other),
    }
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Nearby { .. } => ToDaemon::Nearby(wire::Nearby {}),
        ClientMsg::WatchNearby { .. } => ToDaemon::WatchNearby(wire::WatchNearby {}),
        _ => return None,
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Nearby(list) => list
            .machines
            .into_iter()
            .map(nearby_of)
            .collect::<Result<_>>()
            .map(|machines| ServerMsg::Nearby { id, machines }),
        FromDaemon::WatchingNearby(_) => Ok(ServerMsg::WatchingNearby { id }),
        FromDaemon::NearbyFound(m) => nearby_of(m).map(ServerMsg::NearbyFound),
        FromDaemon::NearbyGone(g) => {
            a_fingerprint(g.fingerprint).map(|fingerprint| ServerMsg::NearbyGone { fingerprint })
        }
        FromDaemon::NearbyEnded(e) => Ok(ServerMsg::NearbyEnded { why: e.why }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Nearby { machines, .. } => {
            FromDaemon::Nearby(wire::NearbyList { machines: machines.iter().map(wire_nearby).collect() })
        }
        ServerMsg::WatchingNearby { .. } => FromDaemon::WatchingNearby(wire::WatchingNearby {}),
        ServerMsg::NearbyFound(machine) => FromDaemon::NearbyFound(wire_nearby(machine)),
        ServerMsg::NearbyGone { fingerprint } => {
            FromDaemon::NearbyGone(wire::NearbyGone { fingerprint: fingerprint.0.to_vec() })
        }
        ServerMsg::NearbyEnded { why } => FromDaemon::NearbyEnded(wire::NearbyEnded { why: why.clone() }),
        _ => return None,
    })
}

fn nearby_of(m: wire::NearbyMachine) -> Result<NearbyMachine> {
    Ok(NearbyMachine {
        name: m.name,
        fingerprint: a_fingerprint(m.fingerprint)?,
        addresses: m.addresses,
        tag: m.tag.map(|t| u16_of("the key code's tag", t)).transpose()?,
    })
}

fn wire_nearby(m: &NearbyMachine) -> wire::NearbyMachine {
    wire::NearbyMachine {
        name: m.name.clone(),
        fingerprint: m.fingerprint.0.to_vec(),
        addresses: m.addresses.clone(),
        tag: m.tag.map(u32::from),
    }
}
