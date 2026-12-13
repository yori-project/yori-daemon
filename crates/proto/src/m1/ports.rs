//! Ports, each way: asking for every port the user's programs listen on
//! and its answer, a terminal's ports changing, and the ports a listed
//! terminal carries. A port of 0, an address that is neither 4 nor 16
//! bytes, or more than [`MAX_PORTS`] refuses the message: a port read
//! wrongly would be opened wrongly.

use super::areas::{Area, Taken};
use super::checked::u16_of;
use crate::wire::yori::client::m1 as wire;
use crate::{Change, ClientMsg, MAX_PORTS, Port, ServerMsg};
use anyhow::{Result, bail};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use wire::change::Change as ChangeCase;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    change,
    wire_change,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Ports"], to_clients: &["PortList"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::Ports(_) => Taken::Mine(Ok(ClientMsg::Ports { id })),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    match msg {
        ClientMsg::Ports { .. } => Some(ToDaemon::Ports(wire::Ports {})),
        _ => None,
    }
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::PortList(l) => Taken::Mine(ports_of(l.ports).map(|ports| ServerMsg::PortList { id, ports })),
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    match msg {
        ServerMsg::PortList { ports, .. } => Some(FromDaemon::PortList(wire::PortList { ports: wire_ports(ports) })),
        _ => None,
    }
}

fn change(case: ChangeCase) -> Taken<Change, ChangeCase> {
    match case {
        ChangeCase::Ports(p) => Taken::Mine(ports_of(p.ports).map(|ports| Change::Ports {
            session: p.session,
            terminal: p.terminal,
            ports,
        })),
        other => Taken::Not(other),
    }
}

fn wire_change(change: &Change) -> Option<ChangeCase> {
    match change {
        Change::Ports { session, terminal, ports } => Some(ChangeCase::Ports(wire::TerminalPorts {
            session: *session,
            terminal: *terminal,
            ports: wire_ports(ports),
        })),
        _ => None,
    }
}

/// Ports as a message carries them, checked: at most [`MAX_PORTS`].
pub(super) fn ports_of(ports: Vec<wire::Port>) -> Result<Vec<Port>> {
    if ports.len() > MAX_PORTS {
        bail!("{} ports, past the most a message carries ({MAX_PORTS})", ports.len());
    }
    ports.into_iter().map(port_of).collect()
}

pub(super) fn wire_ports(ports: &[Port]) -> Vec<wire::Port> {
    ports.iter().map(wire_port).collect()
}

fn port_of(p: wire::Port) -> Result<Port> {
    let port = u16_of("a port", p.port)?;
    if port == 0 {
        bail!("port 0 is no port a program listens on");
    }
    let address = match p.address.len() {
        4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(p.address.as_slice())?)),
        16 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(p.address.as_slice())?)),
        n => bail!("a port's address of {n} bytes: neither IPv4's 4 nor IPv6's 16"),
    };
    let program = p.program.and_then(|name| crate::Program { name, script: p.script }.cleaned());
    Ok(Port { port, address, program })
}

fn wire_port(p: &Port) -> wire::Port {
    let address = match p.address {
        IpAddr::V4(a) => a.octets().to_vec(),
        IpAddr::V6(a) => a.octets().to_vec(),
    };
    let program = p.program.as_ref().map(|pr| pr.name.clone());
    let script = p.program.as_ref().and_then(|pr| pr.script.clone());
    wire::Port { port: p.port.into(), address, program, script }
}
