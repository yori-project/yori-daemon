//! This machine's key and who may connect, each way: the key, the trust
//! store's devices and members, a removal and what it ended, names,
//! roles, and the news that who has access changed.

use super::super::areas::Taken;
use super::super::checked::a_fingerprint;
use super::super::people::{role_of, wire_role};
use super::super::times::{ms_of, seconds_of};
use super::fixed_bytes::key_of;
use crate::wire::yori::client::m1 as wire;
use crate::{Added, ClientMsg, KeyInfo, MemberSession, ServerMsg, TrustInfo, TrustedDevice, TrustedMember, Untrusted};
use anyhow::{Result, bail};
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;
use wire::trusted_device::Added as WireAdded;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Key(k) => Ok(ClientMsg::Key { id, new: k.new }),
        ToDaemon::Trust(_) => Ok(ClientMsg::Trust { id }),
        ToDaemon::Untrust(u) => Ok(ClientMsg::Untrust { id, who: u.who, session: u.session, check: u.check }),
        ToDaemon::TrustName(n) => Ok(ClientMsg::TrustName { id, who: n.who, name: n.name }),
        ToDaemon::TrustAdd(a) => key_of("the key", a.key).map(|key| ClientMsg::TrustAdd { id, key, name: a.name }),
        ToDaemon::MemberRole(r) => {
            role_of(r.role).map(|role| ClientMsg::MemberRole { id, who: r.who, session: r.session, role })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Key { new, .. } => ToDaemon::Key(wire::Key { new: *new }),
        ClientMsg::Trust { .. } => ToDaemon::Trust(wire::Trust {}),
        ClientMsg::Untrust { who, session, check, .. } => {
            ToDaemon::Untrust(wire::Untrust { who: who.clone(), session: session.clone(), check: *check })
        }
        ClientMsg::TrustName { who, name, .. } => {
            ToDaemon::TrustName(wire::TrustName { who: who.clone(), name: name.clone() })
        }
        ClientMsg::TrustAdd { key, name, .. } => {
            ToDaemon::TrustAdd(wire::TrustAdd { key: key.to_vec(), name: name.clone() })
        }
        ClientMsg::MemberRole { who, session, role, .. } => ToDaemon::MemberRole(wire::MemberRole {
            who: who.clone(),
            session: session.clone(),
            role: wire_role(*role).into(),
        }),
        _ => return None,
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Key(k) => key_info_of(k).map(|key| ServerMsg::Key { id, key }),
        FromDaemon::Trust(t) => trust_of(t).map(|trust| ServerMsg::Trust { id, trust }),
        FromDaemon::Untrusted(u) => untrusted_of(u).map(|untrusted| ServerMsg::Untrusted { id, untrusted }),
        FromDaemon::Trusted(d) => device_of(d).map(|device| ServerMsg::Trusted { id, device }),
        FromDaemon::AccessChanged(_) => Ok(ServerMsg::AccessChanged),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Key { key, .. } => FromDaemon::Key(wire::KeyInfo {
            name: key.name.clone(),
            fingerprint: key.fingerprint.0.to_vec(),
            key: key.key.to_vec(),
        }),
        ServerMsg::Trust { trust, .. } => FromDaemon::Trust(wire::TrustInfo {
            devices: trust.devices.iter().map(wire_device).collect(),
            members: trust.members.iter().map(wire_member).collect(),
        }),
        ServerMsg::Untrusted { untrusted, .. } => FromDaemon::Untrusted(wire_untrusted(untrusted)),
        ServerMsg::Trusted { device, .. } => FromDaemon::Trusted(wire_device(device)),
        ServerMsg::AccessChanged => FromDaemon::AccessChanged(wire::AccessChanged {}),
        _ => return None,
    })
}

/// A role in one session, read: every area that says what a key has
/// where shares it.
pub(super) fn member_session_of(s: wire::MemberSession) -> Result<MemberSession> {
    Ok(MemberSession { session: s.session, name: s.name, role: role_of(s.role)? })
}

pub(super) fn wire_member_session(s: &MemberSession) -> wire::MemberSession {
    wire::MemberSession { session: s.session, name: s.name.clone(), role: wire_role(s.role).into() }
}

/// Roles in sessions, read.
pub(super) fn member_sessions_of(sessions: Vec<wire::MemberSession>) -> Result<Vec<MemberSession>> {
    sessions.into_iter().map(member_session_of).collect()
}

fn key_info_of(k: wire::KeyInfo) -> Result<KeyInfo> {
    Ok(KeyInfo { name: k.name, fingerprint: a_fingerprint(k.fingerprint)?, key: key_of("the key", k.key)? })
}

fn trust_of(t: wire::TrustInfo) -> Result<TrustInfo> {
    Ok(TrustInfo {
        devices: t.devices.into_iter().map(device_of).collect::<Result<_>>()?,
        members: t.members.into_iter().map(member_of).collect::<Result<_>>()?,
    })
}

fn device_of(d: wire::TrustedDevice) -> Result<TrustedDevice> {
    Ok(TrustedDevice {
        added: added_of(d.added)?,
        name: d.name,
        fingerprint: a_fingerprint(d.fingerprint)?,
        key: key_of("the device's key", d.key)?,
        since: seconds_of(d.since_ms),
        last_seen: d.last_seen_ms.map(seconds_of),
    })
}

/// How a device came to be trusted: one this build doesn't know (a later
/// release's way) refuses the message, as a value it can't show.
fn added_of(number: i32) -> Result<Added> {
    match WireAdded::try_from(number) {
        Ok(WireAdded::Pair) => Ok(Added::Pair),
        Ok(WireAdded::Ssh) => Ok(Added::Ssh),
        Ok(WireAdded::Unspecified) => bail!("how the device was added is missing"),
        Err(_) => bail!("a device added in way {number}, which this build doesn't know"),
    }
}

fn member_of(m: wire::TrustedMember) -> Result<TrustedMember> {
    Ok(TrustedMember {
        name: m.name,
        fingerprint: a_fingerprint(m.fingerprint)?,
        key: key_of("the member's key", m.key)?,
        since: seconds_of(m.since_ms),
        sessions: member_sessions_of(m.sessions)?,
    })
}

fn untrusted_of(u: wire::Untrusted) -> Result<Untrusted> {
    Ok(Untrusted {
        name: u.name,
        fingerprint: a_fingerprint(u.fingerprint)?,
        key: key_of("the key", u.key)?,
        entirely: u.entirely,
        sessions: u.sessions,
        disconnected: u.disconnected,
        watching: u.watching,
        driving: u.driving,
    })
}

fn wire_device(d: &TrustedDevice) -> wire::TrustedDevice {
    let added = match d.added {
        Added::Pair => WireAdded::Pair,
        Added::Ssh => WireAdded::Ssh,
    };
    wire::TrustedDevice {
        name: d.name.clone(),
        fingerprint: d.fingerprint.0.to_vec(),
        key: d.key.to_vec(),
        added: added.into(),
        since_ms: ms_of(d.since),
        last_seen_ms: d.last_seen.map(ms_of),
    }
}

fn wire_member(m: &TrustedMember) -> wire::TrustedMember {
    wire::TrustedMember {
        name: m.name.clone(),
        fingerprint: m.fingerprint.0.to_vec(),
        key: m.key.to_vec(),
        since_ms: ms_of(m.since),
        sessions: m.sessions.iter().map(wire_member_session).collect(),
    }
}

fn wire_untrusted(u: &Untrusted) -> wire::Untrusted {
    wire::Untrusted {
        name: u.name.clone(),
        fingerprint: u.fingerprint.0.to_vec(),
        key: u.key.to_vec(),
        entirely: u.entirely,
        sessions: u.sessions.clone(),
        disconnected: u.disconnected,
        watching: u.watching.clone(),
        driving: u.driving.clone(),
    }
}
