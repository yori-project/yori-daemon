//! What a client and a daemon say about relays, each way: what a daemon is
//! asked about them, and its home relay as it tells its owners.

use super::super::areas::Taken;
use super::super::checked::{key_of, maybe_key_of, required};
use super::super::people::{role_of, wire_role};
use super::machines::{gives_of, no_relay_of, wire_gives, wire_no_relay};
use crate::relay::{HomeRelay, JoinedAt, MachineRelayChange, NoRelay, RelayAsk};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Result, bail};
use wire::from_daemon::Message as FromDaemon;
use wire::relay_ask::Ask;
use wire::relay_ask::machine_relay_change::Change as ChangeCase;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::Relay(r) => Taken::Mine(relay_ask_of(id, r).map(ClientMsg::Relay)),
        ToDaemon::SetHomeRelay(s) => Taken::Mine(Ok(ClientMsg::Relay(RelayAsk::SetHomeRelay { id, relay: s.relay }))),
        other => Taken::Not(other),
    }
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::Relay(ask) = msg else { return None };
    match ask {
        RelayAsk::SetHomeRelay { relay, .. } => {
            Some(ToDaemon::SetHomeRelay(wire::SetHomeRelay { relay: relay.clone() }))
        }
        other => Some(ToDaemon::Relay(wire::RelayAsk { ask: Some(wire_ask(other)) })),
    }
}

pub(super) fn told(_: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::HomeRelay(h) => Taken::Mine(home_relay_of(h).map(|relay| ServerMsg::HomeRelay { relay })),
        other => Taken::Not(other),
    }
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::HomeRelay { relay } = msg else { return None };
    Some(FromDaemon::HomeRelay(wire_home_relay(relay)))
}

fn relay_ask_of(id: u64, r: wire::RelayAsk) -> Result<RelayAsk> {
    Ok(match required("what is asked of relays", r.ask)? {
        Ask::PairOpen(_) => RelayAsk::PairOpen { id },
        Ask::Invite(i) => RelayAsk::Invite { id, session: i.session, role: role_of(i.role)?, expires: i.expires },
        Ask::MachineAdd(a) => machine_add_of(id, a)?,
        Ask::MachineRelay(m) => RelayAsk::MachineRelay { id, who: m.who, change: relay_change_of(m.change)? },
        Ask::ReachMe(on) => RelayAsk::ReachMe { id, on },
    })
}

fn machine_add_of(id: u64, a: wire::relay_ask::MachineAdd) -> Result<RelayAsk> {
    use wire::relay_ask::JoinedAt as Wire;
    let joined_at = match Wire::try_from(a.joined_at) {
        Ok(Wire::Relay) => JoinedAt::Relay,
        Ok(Wire::Addresses) => JoinedAt::Addresses,
        Ok(Wire::Unspecified) => bail!("where the join reached the machine is missing"),
        Err(_) => bail!("a join reached the machine a way this release doesn't know ({})", a.joined_at),
    };
    Ok(RelayAsk::MachineAdd {
        id,
        key: key_of("the machine's key", a.key)?,
        name: a.name,
        addresses: a.addresses,
        gives: gives_of(a.gives)?,
        relay: a.relay,
        let_in_by: maybe_key_of("the device that let this home in", a.let_in_by)?,
        joined_at,
    })
}

fn relay_change_of(change: Option<ChangeCase>) -> Result<MachineRelayChange> {
    use wire::relay_ask::home::Home as HomeCase;
    Ok(match required("what changes of the machine's relay", change)? {
        ChangeCase::Home(h) => MachineRelayChange::Home(match required("the machine's home relay", h.home)? {
            HomeCase::Relay(relay) => Ok(relay),
            HomeCase::None(why) => Err(no_relay_of(why)?),
        }),
        ChangeCase::Dial(on) => MachineRelayChange::Dial(on),
        ChangeCase::Told(told) => MachineRelayChange::Told(told.addresses),
    })
}

fn wire_ask(ask: &RelayAsk) -> Ask {
    match ask {
        RelayAsk::PairOpen { .. } => Ask::PairOpen(wire::PairOpen {}),
        RelayAsk::Invite { session, role, expires, .. } => {
            Ask::Invite(wire::Invite { session: session.clone(), role: wire_role(*role).into(), expires: *expires })
        }
        RelayAsk::MachineAdd { key, name, addresses, gives, relay, let_in_by, joined_at, .. } => {
            let joined_at = match joined_at {
                JoinedAt::Relay => wire::relay_ask::JoinedAt::Relay,
                JoinedAt::Addresses => wire::relay_ask::JoinedAt::Addresses,
            };
            Ask::MachineAdd(wire::relay_ask::MachineAdd {
                key: key.to_vec(),
                name: name.clone(),
                addresses: addresses.clone(),
                gives: Some(wire_gives(gives)),
                relay: relay.clone(),
                let_in_by: let_in_by.map(|k| k.to_vec()),
                joined_at: joined_at.into(),
            })
        }
        RelayAsk::MachineRelay { who, change, .. } => Ask::MachineRelay(wire::relay_ask::MachineRelayChange {
            who: who.clone(),
            change: Some(wire_relay_change(change)),
        }),
        RelayAsk::ReachMe { on, .. } => Ask::ReachMe(*on),
        RelayAsk::SetHomeRelay { .. } => unreachable!("handled in ask() as ToDaemon::SetHomeRelay"),
    }
}

fn wire_relay_change(change: &MachineRelayChange) -> ChangeCase {
    use wire::relay_ask::home::Home as HomeCase;
    match change {
        MachineRelayChange::Home(home) => {
            let home = match home {
                Ok(relay) => HomeCase::Relay(relay.clone()),
                Err(why) => HomeCase::None(wire_no_relay(*why).into()),
            };
            ChangeCase::Home(wire::relay_ask::Home { home: Some(home) })
        }
        MachineRelayChange::Dial(on) => ChangeCase::Dial(*on),
        MachineRelayChange::Told(addresses) => {
            ChangeCase::Told(wire::relay_ask::Addresses { addresses: addresses.clone() })
        }
    }
}

fn home_relay_of(h: wire::HomeRelay) -> Result<Result<HomeRelay, NoRelay>> {
    use wire::home_relay::Relay as Case;
    Ok(match required("this machine's home relay", h.relay)? {
        Case::At(at) => Ok(HomeRelay { relay: at.relay, address: at.address, custom: at.custom }),
        Case::None(why) => Err(no_relay_of(why)?),
    })
}

fn wire_home_relay(relay: &Result<HomeRelay, NoRelay>) -> wire::HomeRelay {
    use wire::home_relay::Relay as Case;
    let relay = match relay {
        Ok(at) => {
            Case::At(wire::home_relay::At { relay: at.relay.clone(), address: at.address.clone(), custom: at.custom })
        }
        Err(why) => Case::None(wire_no_relay(*why).into()),
    };
    wire::HomeRelay { relay: Some(relay) }
}
