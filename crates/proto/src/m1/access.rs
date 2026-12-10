//! Machines, trust and invites: who has access to this machine and how it
//! is reached, and the machines this home reaches. This machine's key and
//! who may connect ([`trust`]), its network ([`net`]), the machines this
//! home dials ([`machines`]) and relays ([`relays`]), invites
//! ([`invites`]), pairing ([`pairing`]) and the machines nearby
//! ([`nearby`]), each
//! in a module of its own, and one [`AREA`] for them all.

mod invites;
mod machines;
mod nearby;
mod net;
mod pairing;
mod relays;
mod trust;

pub(super) use invites::{invite_end_of, wire_invite_end};

use super::areas::{Area, Taken, first_taker};
use crate::wire::yori::client::m1::from_daemon::Message as FromDaemon;
use crate::wire::yori::client::m1::to_daemon::Message as ToDaemon;
use crate::{ClientMsg, ServerMsg};

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    change: machines::change,
    wire_change: machines::wire_change,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &[
            "Key",
            "Net",
            "Trust",
            "Untrust",
            "TrustName",
            "TrustAdd",
            "MemberRole",
            "Machines",
            "MachineAdd",
            "MachineRemove",
            "MachineName",
            "MachineReached",
            "ReachedMachine",
            "MachineSsh",
            "Relay",
            "Invite",
            "InviteWait",
            "Invites",
            "InviteRemove",
            "ConfirmJoin",
            "PairOpen",
            "PairDial",
            "Nearby",
            "WatchNearby",
            "PairConfirm",
        ],
        to_clients: &[
            "Key",
            "Net",
            "Trust",
            "Untrusted",
            "Trusted",
            "AccessChanged",
            "DirectPaths",
            "Machines",
            "MachineAdded",
            "HomeRelay",
            "Invites",
            "Inviting",
            "JoinAsked",
            "JoinEnded",
            "InviteOver",
            "Pairing",
            "PairCode",
            "PairConfirmed",
            "PairEnded",
            "PairClosed",
            "PairNotice",
            "Nearby",
            "WatchingNearby",
            "NearbyFound",
            "NearbyGone",
            "NearbyEnded",
        ],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    type Asked = fn(u64, ToDaemon) -> Taken<ClientMsg, ToDaemon>;
    let parts: [Asked; 7] =
        [trust::asked, net::asked, machines::asked, relays::asked, invites::asked, pairing::asked, nearby::asked];
    first_taker(case, parts, |part, case| part(id, case))
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let parts = [trust::ask, net::ask, machines::ask, relays::ask, invites::ask, pairing::ask, nearby::ask];
    parts.iter().find_map(|part| part(msg))
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    type Told = fn(u64, FromDaemon) -> Taken<ServerMsg, FromDaemon>;
    let parts: [Told; 7] =
        [trust::told, net::told, machines::told, relays::told, invites::told, pairing::told, nearby::told];
    first_taker(case, parts, |part, case| part(id, case))
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let parts = [trust::tell, net::tell, machines::tell, relays::tell, invites::tell, pairing::tell, nearby::tell];
    parts.iter().find_map(|part| part(msg))
}
