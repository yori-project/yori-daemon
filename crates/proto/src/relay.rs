//! What a client and a daemon say about relays (version
//! 38, [`crate::RELAY_SINCE`], capability `"relay"`). A relay passes the
//! connection between two machines that can't reach each other; each
//! daemon has one **home relay** (its `network.relay`), and each machine
//! a home dials is dialed through that machine's home relay or not.
//!
//! A relay is written as text here (`relay.example.org`, with its port
//! and pin when it has them), and a machine at its relay as a `y1:`
//! address (`y1:<key>@<relay>`): the daemon reads and writes both
//! (`crates/net`), and a client shows them as it was told.

use crate::{Gives, Role};
use serde::{Deserialize, Serialize};

/// What a daemon is asked about relays ([`crate::ClientMsg::Relay`]),
/// each on channel 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelayAsk {
    /// As `PairOpen`, for someone outside this machine's networks: the
    /// daemon is at its home relay while the window lasts, and `Pairing`
    /// carries the `y1:` address they pair with
    /// ([`crate::PairingInfo::anywhere`]). Refused when this machine uses
    /// no relay.
    PairOpen { id: u64 },
    /// As `Invite`, for someone outside this machine's networks: the
    /// daemon is at its home relay while the invite lives, and `Inviting`
    /// carries the `y1:` address they join at
    /// ([`crate::InviteInfo::anywhere`]). Refused when this machine uses
    /// no relay.
    Invite { id: u64, session: String, role: Role, expires: u32 },
    /// As `MachineAdd` (on this machine's own socket only), for a machine
    /// whose home relay is `relay`, as the join that reached it was told:
    /// how it is dialed from now on follows where it was joined
    /// (`joined_at`). Reply `MachineAdded`.
    MachineAdd {
        id: u64,
        key: [u8; 32],
        name: String,
        addresses: Vec<String>,
        gives: Gives,
        relay: String,
        /// As `MachineAdd`'s: the device that let this home in there, kept
        /// with the machine's record.
        let_in_by: Option<[u8; 32]>,
        /// Where the join reached it.
        joined_at: JoinedAt,
    },
    /// Owner of the machine, on this machine's own socket only. Change
    /// what this home keeps of the relay of machine `who` (a name, key or
    /// fingerprint prefix, as `MachineRemove`). Reply `Done`.
    MachineRelay { id: u64, who: String, change: MachineRelayChange },
    /// An Owner of the machine, from another machine. Let this
    /// connection's key in through this machine's home relay from now on
    /// (`on`), or no longer: while any key it lets in reaches it so, the
    /// daemon is at its home relay whenever it listens. Refused when this
    /// machine uses no relay. Reply `Done`.
    ReachMe { id: u64, on: bool },
    /// Owner of the machine only. Set `network.relay` in `config.toml` to
    /// `Some(relay)` (a relay address or `"off"`), or `None` to reset to
    /// Yori's default hosted relays, and apply live. Reply `Done`. Major 1's
    /// alone (capability `"home-relay-setting"`).
    #[serde(skip_serializing)]
    SetHomeRelay { id: u64, relay: Option<String> },
}

impl RelayAsk {
    /// The request's id.
    pub fn id(&self) -> u64 {
        match self {
            RelayAsk::PairOpen { id }
            | RelayAsk::Invite { id, .. }
            | RelayAsk::MachineAdd { id, .. }
            | RelayAsk::MachineRelay { id, .. }
            | RelayAsk::ReachMe { id, .. }
            | RelayAsk::SetHomeRelay { id, .. } => *id,
        }
    }
}

/// Where a join reached the machine the relay's `MachineAdd` records,
/// and so how it is dialed from then on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinedAt {
    /// At its `y1:` address: dialed through its relay from now on, which
    /// needs no address.
    #[default]
    Relay,
    /// At one of `addresses`: dialed there, its relay kept for its owner
    /// to turn on (off for now, as for a machine paired on the LAN).
    Addresses,
}

/// What changes about the relay of a machine a home dials
/// ([`RelayAsk::MachineRelay`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MachineRelayChange {
    /// The machine's home relay is this now, as it told a client of this
    /// home (`HomeRelay`), or it has none, and why. Whether it is dialed
    /// through its relay stays as it was (off for a first one).
    Home(Result<String, NoRelay>),
    /// Dial the machine through its home relay from now on, or only at
    /// its addresses: its owner's choice. Refused, to turn it on, for a
    /// machine that has told of no relay.
    Dial(bool),
    /// The addresses the machine told a client of this home last, inside
    /// a connection through its relay:
    /// dialed as well as its addresses, so it is reached while its relay
    /// is down. Kept only by a home that is an owner of the machine.
    Told(Vec<String>),
}

/// A machine's home relay as the home that dials it keeps it
/// ([`crate::MachineInfo::relay`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRelay {
    /// The relay, as it is written.
    pub relay: String,
    /// This home dials the machine through it, as well as at its
    /// addresses.
    pub on: bool,
    /// This home has no address of the machine's own (it was added by its
    /// `y1:` address): only its relay reaches it, so it stays on, and
    /// turning it off is refused (version 38, in place).
    pub relay_only: bool,
}

/// Why a machine has no home relay, as
/// its daemon tells it: a fact, so no client words a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoRelay {
    /// Its owner turned relays off (`network.relay = "off"`).
    Off,
    /// None is set: it is left at Yori's hosted relay, which has no name
    /// yet, so it is at none until one is set.
    Unnamed,
}

/// A daemon's home relay, as it tells its owners on other machines
/// ([`crate::ServerMsg::HomeRelay`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeRelay {
    /// The relay, as it is written.
    pub relay: String,
    /// This machine's `y1:` address there.
    pub address: String,
    /// True when `network.relay` is explicitly set in `config.toml`; false
    /// when using Yori's default auto-routed hosted relays. Major 1's alone:
    /// legacy never carries it.
    #[serde(skip)]
    pub custom: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CAPABILITIES, CONVERSATION_SINCE, ClientMsg, PROTOCOL_VERSION, RELAY_SINCE, ServerMsg, daemon_version,
        decode_on, encode_on,
    };

    #[test]
    fn the_relay_messages_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes() {
        // After `RemoveWorktree` (73): `Relay` (74), `ReachMe` (4), id 9, on.
        let ask = ClientMsg::Relay(RelayAsk::ReachMe { id: 9, on: true });
        assert_eq!(encode_on(0, &ask).unwrap(), [0, 74, 4, 9, 1]);
        assert_eq!(decode_on::<ClientMsg>(&[0, 74, 4, 9, 1]).unwrap(), (0, ask.clone()));
        assert_eq!((ask.id(), ask.is_request()), (Some(9), true));
        // `PairOpen` (0), id 3.
        assert_eq!(encode_on(0, &ClientMsg::Relay(RelayAsk::PairOpen { id: 3 })).unwrap(), [0, 74, 0, 3]);

        // After `WorktreeRemoved` (75): `HomeRelay` (76), none and why
        // (`Err`, 1): `Off` (0) or `Unnamed` (1).
        let off = ServerMsg::HomeRelay { relay: Err(NoRelay::Off) };
        assert_eq!(encode_on(0, &off).unwrap(), [0, 76, 1, 0]);
        let unnamed = ServerMsg::HomeRelay { relay: Err(NoRelay::Unnamed) };
        assert_eq!(encode_on(0, &unnamed).unwrap(), [0, 76, 1, 1]);
        let home = HomeRelay { relay: "r.example".into(), address: "y1:k@r.example".into(), custom: false };
        let told = ServerMsg::HomeRelay { relay: Ok(home) };
        let mut bytes = vec![0, 76, 0, 9];
        bytes.extend(b"r.example");
        bytes.push(14);
        bytes.extend(b"y1:k@r.example");
        assert_eq!(encode_on(0, &told).unwrap(), bytes);
        for msg in [off, unnamed, told] {
            assert_eq!(msg.id(), None, "{msg:?}");
            let frame = encode_on(0, &msg).unwrap();
            assert_eq!(decode_on::<ServerMsg>(&frame).unwrap(), (0, msg.clone()));
        }
    }

    #[test]
    fn direct_paths_are_told_after_every_other_message_from_this_version_as_these_bytes() {
        // After `ChatAgain` (85): `DirectPaths` (86), `OffNetworksUnreadable` (1).
        let told = ServerMsg::DirectPaths { direct_paths: crate::DirectPaths::OffNetworksUnreadable };
        assert_eq!(encode_on(0, &told).unwrap(), [0, 86, 1]);
        assert_eq!(decode_on::<ServerMsg>(&[0, 86, 1]).unwrap(), (0, told.clone()));
        assert_eq!(told.id(), None, "news, answering nothing");
    }

    #[test]
    fn every_ask_round_trips_with_its_id() {
        let home = MachineRelayChange::Home(Ok("relay.example.org".into()));
        let asks = [
            RelayAsk::PairOpen { id: 1 },
            RelayAsk::Invite { id: 2, session: "api".into(), role: Role::Viewer, expires: 600 },
            RelayAsk::MachineAdd {
                id: 3,
                key: [7; 32],
                name: "studio".into(),
                addresses: vec![],
                gives: Gives::Owner,
                relay: "relay.example.org".into(),
                let_in_by: Some([8; 32]),
                joined_at: JoinedAt::Addresses,
            },
            RelayAsk::MachineRelay { id: 4, who: "studio".into(), change: home },
            RelayAsk::MachineRelay { id: 5, who: "studio".into(), change: MachineRelayChange::Dial(true) },
            RelayAsk::ReachMe { id: 6, on: false },
            RelayAsk::MachineRelay {
                id: 7,
                who: "studio".into(),
                change: MachineRelayChange::Told(vec!["192.0.2.7:4710".into()]),
            },
        ];
        for (ask, id) in asks.into_iter().zip(1..) {
            assert_eq!(ask.id(), id);
            let msg = ClientMsg::Relay(ask);
            assert_eq!(decode_on::<ClientMsg>(&encode_on(0, &msg).unwrap()).unwrap(), (0, msg));
        }
    }

    #[test]
    fn a_daemon_without_the_capability_is_read_as_the_version_before() {
        assert!(CAPABILITIES.contains(&"relay"));
        // Chat is built on relays: a daemon without it is of their version.
        let all: Vec<String> = CAPABILITIES.iter().filter(|c| **c != "chat").map(|c| c.to_string()).collect();
        assert_eq!(daemon_version(PROTOCOL_VERSION, &all), RELAY_SINCE);
        let before: Vec<String> = all.into_iter().filter(|c| c != "relay").collect();
        assert_eq!(daemon_version(PROTOCOL_VERSION, &before), CONVERSATION_SINCE);
        assert_eq!(CONVERSATION_SINCE, RELAY_SINCE - 1);
    }
}
