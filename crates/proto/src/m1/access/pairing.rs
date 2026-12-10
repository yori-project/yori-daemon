//! Pairing, each way: opening a window, dialing one, and on a pairing's
//! channel the code both screens compare, its confirming, and each
//! attempt's end.

use super::super::areas::Taken;
use super::super::checked::{a_fingerprint, fingerprint_bytes, fingerprint_of, required};
use super::fixed_bytes::{key_of, maybe_key_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, Code, PairCode, PairEnd, PairPeer, PairingInfo, ServerMsg};
use anyhow::Result;
use wire::from_daemon::Message as FromDaemon;
use wire::pair_ended::End;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::PairOpen(_) => Ok(ClientMsg::PairOpen { id }),
        ToDaemon::PairDial(d) => pair_dial_of(id, d),
        ToDaemon::PairConfirm(c) => Ok(ClientMsg::PairConfirm { attempt: c.attempt, yes: c.yes }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::PairOpen { .. } => ToDaemon::PairOpen(wire::PairOpen {}),
        ClientMsg::PairDial { address, key, fingerprint, both, name, .. } => ToDaemon::PairDial(wire::PairDial {
            address: address.clone(),
            key: key.map(|k| k.to_vec()),
            fingerprint: fingerprint_bytes(fingerprint),
            both: *both,
            name: name.clone(),
        }),
        ClientMsg::PairConfirm { attempt, yes } => {
            ToDaemon::PairConfirm(wire::PairConfirm { attempt: *attempt, yes: *yes })
        }
        _ => return None,
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Pairing(p) => pairing_of(p).map(|pairing| ServerMsg::Pairing { id, pairing }),
        FromDaemon::PairCode(c) => pair_code_of(c).map(ServerMsg::PairCode),
        FromDaemon::PairConfirmed(_) => Ok(ServerMsg::PairConfirmed),
        FromDaemon::PairEnded(e) => pair_end_of(e.end).map(ServerMsg::PairEnded),
        FromDaemon::PairClosed(c) => Ok(ServerMsg::PairClosed { why: c.why }),
        FromDaemon::PairNotice(n) => Ok(ServerMsg::PairNotice { why: n.why }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Pairing { pairing, .. } => FromDaemon::Pairing(wire_pairing(pairing)),
        ServerMsg::PairCode(code) => FromDaemon::PairCode(wire_pair_code(code)),
        ServerMsg::PairConfirmed => FromDaemon::PairConfirmed(wire::PairConfirmed {}),
        ServerMsg::PairEnded(end) => FromDaemon::PairEnded(wire::PairEnded { end: Some(wire_pair_end(end)) }),
        ServerMsg::PairClosed { why } => FromDaemon::PairClosed(wire::PairClosed { why: why.clone() }),
        ServerMsg::PairNotice { why } => FromDaemon::PairNotice(wire::PairNotice { why: why.clone() }),
        _ => return None,
    })
}

fn pair_dial_of(id: u64, d: wire::PairDial) -> Result<ClientMsg> {
    Ok(ClientMsg::PairDial {
        id,
        address: d.address,
        key: maybe_key_of("the machine's key", d.key)?,
        fingerprint: fingerprint_of(d.fingerprint)?,
        both: d.both,
        name: d.name,
    })
}

fn pairing_of(p: wire::Pairing) -> Result<PairingInfo> {
    Ok(PairingInfo {
        name: p.name,
        fingerprint: a_fingerprint(p.fingerprint)?,
        window_secs: p.window_secs,
        anywhere: p.anywhere,
    })
}

fn wire_pairing(p: &PairingInfo) -> wire::Pairing {
    wire::Pairing {
        name: p.name.clone(),
        fingerprint: p.fingerprint.0.to_vec(),
        window_secs: p.window_secs,
        anywhere: p.anywhere.clone(),
    }
}

fn pair_code_of(c: wire::PairCode) -> Result<PairCode> {
    let peer = required("the other machine", c.peer)?;
    let peer = PairPeer {
        fingerprint: a_fingerprint(peer.fingerprint)?,
        key: key_of("the other machine's key", peer.key)?,
        name: peer.name,
        user: peer.user,
        address: peer.address,
    };
    Ok(PairCode { attempt: c.attempt, peer, both: c.both, code: Code(c.code) })
}

fn wire_pair_code(c: &PairCode) -> wire::PairCode {
    let peer = wire::pair_code::Peer {
        name: c.peer.name.clone(),
        user: c.peer.user.clone(),
        fingerprint: c.peer.fingerprint.0.to_vec(),
        key: c.peer.key.to_vec(),
        address: c.peer.address.clone(),
    };
    wire::PairCode { attempt: c.attempt, peer: Some(peer), both: c.both, code: c.code.0.clone() }
}

fn pair_end_of(end: Option<End>) -> Result<PairEnd> {
    Ok(match required("how the pairing ended", end)? {
        End::Paired(p) => PairEnd::Paired {
            name: p.name,
            fingerprint: a_fingerprint(p.fingerprint)?,
            let_in_by: maybe_key_of("the device that let this machine in", p.let_in_by)?,
        },
        End::Refused(why) => PairEnd::Refused(why),
    })
}

fn wire_pair_end(end: &PairEnd) -> End {
    match end {
        PairEnd::Paired { name, fingerprint, let_in_by } => End::Paired(wire::pair_ended::Paired {
            name: name.clone(),
            fingerprint: fingerprint.0.to_vec(),
            let_in_by: let_in_by.map(|k| k.to_vec()),
        }),
        PairEnd::Refused(why) => End::Refused(why.clone()),
    }
}
