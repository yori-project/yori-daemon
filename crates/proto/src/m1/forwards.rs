//! Forwards, asked of a client's own daemon: open one, stop one, list
//! them, and the list as news to its owners.

use super::areas::{Area, Taken};
use super::checked::{key_of, required, u16_of};
use crate::forwards::{ForwardAsk, ForwardInfo, ForwardTold};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Result, bail};
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Forwarding"], to_clients: &["Forwarding"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Forward(f) => forward_of(id, f),
        ToDaemon::StopForward(s) => {
            port_of("the port", s.port).map(|port| ForwardAsk::StopForward { id, machine: s.machine, port })
        }
        ToDaemon::Forwards(_) => Ok(ForwardAsk::Forwards { id }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read.map(ClientMsg::Forwarding))
}

fn forward_of(id: u64, f: wire::Forward) -> Result<ForwardAsk> {
    let local = f.local.map(|local| port_of("the local port", local)).transpose()?;
    Ok(ForwardAsk::Forward { id, machine: f.machine, port: port_of("the port", f.port)?, local })
}

/// A TCP port, 1 to 65535.
fn port_of(name: &str, value: u32) -> Result<u16> {
    match u16_of(name, value)? {
        0 => bail!("{name} is 0"),
        port => Ok(port),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::Forwarding(ask) = msg else { return None };
    Some(match ask {
        ForwardAsk::Forward { machine, port, local, .. } => ToDaemon::Forward(wire::Forward {
            machine: machine.clone(),
            port: (*port).into(),
            local: local.map(u32::from),
        }),
        ForwardAsk::StopForward { machine, port, .. } => {
            ToDaemon::StopForward(wire::StopForward { machine: machine.clone(), port: (*port).into() })
        }
        ForwardAsk::Forwards { .. } => ToDaemon::Forwards(wire::Forwards {}),
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Forwarded(f) => required("the forward", f.forward)
            .and_then(info_of)
            .map(|forward| ForwardTold::Forwarded { id, forward, elsewhere: f.elsewhere }),
        FromDaemon::ForwardList(l) => infos_of(l).map(|forwards| ForwardTold::Forwards { id, forwards }),
        FromDaemon::ForwardsChanged(l) => infos_of(l).map(|forwards| ForwardTold::Changed { forwards }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read.map(ServerMsg::Forwarding))
}

fn infos_of(list: wire::ForwardList) -> Result<Vec<ForwardInfo>> {
    list.forwards.into_iter().map(info_of).collect()
}

fn info_of(f: wire::ForwardInfo) -> Result<ForwardInfo> {
    Ok(ForwardInfo {
        machine: f.machine,
        key: key_of("the machine's key", f.key)?,
        port: port_of("the port", f.port)?,
        local: port_of("the local port", f.local)?,
        listening: f.listening,
    })
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::Forwarding(told) = msg else { return None };
    Some(match told {
        ForwardTold::Forwarded { forward, elsewhere, .. } => {
            FromDaemon::Forwarded(wire::Forwarded { forward: Some(wire_info(forward)), elsewhere: elsewhere.clone() })
        }
        ForwardTold::Forwards { forwards, .. } => FromDaemon::ForwardList(wire_list(forwards)),
        ForwardTold::Changed { forwards } => FromDaemon::ForwardsChanged(wire_list(forwards)),
    })
}

fn wire_list(forwards: &[ForwardInfo]) -> wire::ForwardList {
    wire::ForwardList { forwards: forwards.iter().map(wire_info).collect() }
}

fn wire_info(f: &ForwardInfo) -> wire::ForwardInfo {
    wire::ForwardInfo {
        machine: f.machine.clone(),
        key: f.key.to_vec(),
        port: f.port.into(),
        local: f.local.into(),
        listening: f.listening,
    }
}
