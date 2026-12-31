//! The machines this home dials, each way: listing, adding, naming and
//! forgetting one, what a client of this home was told reaching one, its
//! SSH address, and the news that they changed.

use super::super::areas::Taken;
use super::super::checked::{a_fingerprint, key_of, maybe_key_of, required, u16_of};
use super::super::times::{ms_of, seconds_of};
use super::trust::{member_sessions_of, wire_member_session};
use crate::letter::{Covers, Letter};
use crate::relay::{MachineRelay, NoRelay};
use crate::wire::yori::client::m1 as wire;
use crate::{Change, ClientMsg, Gives, MachineInfo, MachineRefused, ReachKind, ServerMsg, SshAddress};
use anyhow::{Result, bail};
use wire::change::Change as ChangeCase;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Machines(_) => Ok(ClientMsg::Machines { id }),
        ToDaemon::MachineAdd(a) => machine_add_of(id, a),
        ToDaemon::MachineRemove(r) => Ok(ClientMsg::MachineRemove { id, who: r.who }),
        ToDaemon::MachineName(n) => Ok(ClientMsg::MachineName { id, who: n.who, name: n.name }),
        ToDaemon::MachineReached(r) => {
            key_of("the machine's key", r.key).map(|key| ClientMsg::MachineReached { id, key, refused: r.refused })
        }
        ToDaemon::ReachedMachine(r) => reached_of(id, r),
        ToDaemon::MachineSsh(s) => {
            s.ssh.map(ssh_of).transpose().map(|ssh| ClientMsg::MachineSsh { id, who: s.who, ssh })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Machines { .. } => ToDaemon::Machines(wire::Machines {}),
        ClientMsg::MachineAdd { key, name, addresses, gives, let_in_by, .. } => {
            ToDaemon::MachineAdd(wire::MachineAdd {
                key: key.to_vec(),
                name: name.clone(),
                addresses: addresses.clone(),
                gives: Some(wire_gives(gives)),
                let_in_by: let_in_by.map(|k| k.to_vec()),
            })
        }
        ClientMsg::MachineRemove { who, .. } => ToDaemon::MachineRemove(wire::MachineRemove { who: who.clone() }),
        ClientMsg::MachineName { who, name, .. } => {
            ToDaemon::MachineName(wire::MachineName { who: who.clone(), name: name.clone() })
        }
        ClientMsg::MachineReached { key, refused, .. } => {
            ToDaemon::MachineReached(wire::MachineReached { key: key.to_vec(), refused: refused.clone() })
        }
        ClientMsg::ReachedMachine { key, kind, .. } => {
            ToDaemon::ReachedMachine(wire::ReachedMachine { key: key.to_vec(), kind: wire_reach(*kind).into() })
        }
        ClientMsg::MachineSsh { who, ssh, .. } => {
            ToDaemon::MachineSsh(wire::MachineSsh { who: who.clone(), ssh: ssh.as_ref().map(wire_ssh) })
        }
        _ => return None,
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Machines(list) => list
            .machines
            .into_iter()
            .map(machine_of)
            .collect::<Result<_>>()
            .map(|machines| ServerMsg::Machines { id, machines }),
        FromDaemon::MachineAdded(m) => machine_of(m).map(|machine| ServerMsg::MachineAdded { id, machine }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Machines { machines, .. } => {
            FromDaemon::Machines(wire::MachineList { machines: machines.iter().map(wire_machine).collect() })
        }
        ServerMsg::MachineAdded { machine, .. } => FromDaemon::MachineAdded(wire_machine(machine)),
        _ => return None,
    })
}

pub(super) fn change(case: ChangeCase) -> Taken<Change, ChangeCase> {
    match case {
        ChangeCase::Machines(_) => Taken::Mine(Ok(Change::Machines)),
        other => Taken::Not(other),
    }
}

pub(super) fn wire_change(change: &Change) -> Option<ChangeCase> {
    matches!(change, Change::Machines).then_some(ChangeCase::Machines(wire::MachinesChanged {}))
}

/// What a machine gives this home, read: every way a machine is added
/// says it.
pub(super) fn gives_of(gives: Option<wire::Gives>) -> Result<Gives> {
    use wire::gives::Gives as Case;
    Ok(match required("what the machine gives", gives.and_then(|g| g.gives))? {
        Case::Owner(_) => Gives::Owner,
        Case::Sessions(s) => Gives::Sessions(member_sessions_of(s.sessions)?),
    })
}

pub(super) fn wire_gives(gives: &Gives) -> wire::Gives {
    use wire::gives::Gives as Case;
    let gives = match gives {
        Gives::Owner => Case::Owner(wire::gives::Owner {}),
        Gives::Sessions(sessions) => {
            Case::Sessions(wire::gives::Sessions { sessions: sessions.iter().map(wire_member_session).collect() })
        }
    };
    wire::Gives { gives: Some(gives) }
}

/// Why a machine has no relay: one this build doesn't know refuses the
/// message, since a client would otherwise show a guess.
pub(super) fn no_relay_of(number: i32) -> Result<NoRelay> {
    match wire::NoRelay::try_from(number) {
        Ok(wire::NoRelay::Off) => Ok(NoRelay::Off),
        Ok(wire::NoRelay::Unnamed) => Ok(NoRelay::Unnamed),
        Ok(wire::NoRelay::Unspecified) => bail!("why there is no relay is missing"),
        Err(_) => bail!("no relay for reason {number}, which this release doesn't know"),
    }
}

pub(super) fn wire_no_relay(why: NoRelay) -> wire::NoRelay {
    match why {
        NoRelay::Off => wire::NoRelay::Off,
        NoRelay::Unnamed => wire::NoRelay::Unnamed,
    }
}

fn machine_add_of(id: u64, a: wire::MachineAdd) -> Result<ClientMsg> {
    Ok(ClientMsg::MachineAdd {
        id,
        key: key_of("the machine's key", a.key)?,
        name: a.name,
        addresses: a.addresses,
        gives: gives_of(a.gives)?,
        let_in_by: maybe_key_of("the device that let this home in", a.let_in_by)?,
    })
}

fn reached_of(id: u64, r: wire::ReachedMachine) -> Result<ClientMsg> {
    use wire::ReachKind as Wire;
    let kind = match Wire::try_from(r.kind) {
        Ok(Wire::GotIn) => ReachKind::GotIn,
        Ok(Wire::Answering) => ReachKind::Answering,
        Ok(Wire::Ended) => ReachKind::Ended,
        Ok(Wire::Unspecified) => bail!("the reach's kind is missing"),
        Err(_) => bail!("a reach of kind {}, which this release doesn't know", r.kind),
    };
    Ok(ClientMsg::ReachedMachine { id, key: key_of("the machine's key", r.key)?, kind })
}

fn wire_reach(kind: ReachKind) -> wire::ReachKind {
    match kind {
        ReachKind::GotIn => wire::ReachKind::GotIn,
        ReachKind::Answering => wire::ReachKind::Answering,
        ReachKind::Ended => wire::ReachKind::Ended,
    }
}

fn ssh_of(s: wire::SshAddress) -> Result<SshAddress> {
    Ok(SshAddress { address: s.address, port: s.port.map(|p| u16_of("the SSH port", p)).transpose()? })
}

fn wire_ssh(s: &SshAddress) -> wire::SshAddress {
    wire::SshAddress { address: s.address.clone(), port: s.port.map(u32::from) }
}

fn machine_of(m: wire::MachineInfo) -> Result<MachineInfo> {
    Ok(MachineInfo {
        fingerprint: a_fingerprint(m.fingerprint)?,
        key: key_of("the machine's key", m.key)?,
        gives: gives_of(m.gives)?,
        since: seconds_of(m.since_ms),
        refused: m.refused.map(|r| MachineRefused { why: r.why, since: seconds_of(r.since_ms) }),
        ssh: m.ssh.map(ssh_of).transpose()?,
        seen_ago: m.seen_ago,
        relay: m.relay.map(relay_of).transpose()?,
        let_in: m.let_in.into_iter().map(letter_of).collect::<Result<_>>()?,
        name: m.name,
        addresses: m.addresses,
        is_sandbox: m.is_sandbox,
    })
}

fn relay_of(r: wire::machine_info::Relay) -> Result<Result<MachineRelay, NoRelay>> {
    use wire::machine_info::relay::Relay as Case;
    Ok(match required("the machine's relay", r.relay)? {
        Case::At(at) => Ok(MachineRelay { relay: at.relay, on: at.on, relay_only: at.relay_only }),
        Case::None(why) => Err(no_relay_of(why)?),
    })
}

fn letter_of(l: wire::Letter) -> Result<Letter> {
    use wire::letter::covers::Covers as Case;
    let covers = match required("what the letter covers", l.covers.and_then(|c| c.covers))? {
        Case::Every(_) => Covers::Every,
        Case::Session(session) => Covers::Session(session),
    };
    Ok(Letter { device: key_of("the letter's device", l.device)?, covers, machine_itself: l.machine_itself })
}

fn wire_machine(m: &MachineInfo) -> wire::MachineInfo {
    wire::MachineInfo {
        name: m.name.clone(),
        fingerprint: m.fingerprint.0.to_vec(),
        key: m.key.to_vec(),
        addresses: m.addresses.clone(),
        gives: Some(wire_gives(&m.gives)),
        since_ms: ms_of(m.since),
        refused: m.refused.as_ref().map(|r| wire::MachineRefused { why: r.why.clone(), since_ms: ms_of(r.since) }),
        ssh: m.ssh.as_ref().map(wire_ssh),
        seen_ago: m.seen_ago,
        relay: m.relay.as_ref().map(wire_relay),
        let_in: m.let_in.iter().map(wire_letter).collect(),
        is_sandbox: m.is_sandbox,
    }
}

fn wire_relay(relay: &Result<MachineRelay, NoRelay>) -> wire::machine_info::Relay {
    use wire::machine_info::relay::Relay as Case;
    let relay = match relay {
        Ok(at) => Case::At(wire::MachineRelay { relay: at.relay.clone(), on: at.on, relay_only: at.relay_only }),
        Err(why) => Case::None(wire_no_relay(*why).into()),
    };
    wire::machine_info::Relay { relay: Some(relay) }
}

fn wire_letter(l: &Letter) -> wire::Letter {
    use wire::letter::covers::Covers as Case;
    let covers = match l.covers {
        Covers::Every => Case::Every(wire::letter::covers::Every {}),
        Covers::Session(session) => Case::Session(session),
    };
    wire::Letter {
        device: l.device.to_vec(),
        covers: Some(wire::letter::Covers { covers: Some(covers) }),
        machine_itself: l.machine_itself,
    }
}
