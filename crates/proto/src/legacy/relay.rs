//! What a client and a daemon say about relays.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::{Gives, Role};
use serde::{Deserialize, Serialize};

/// What a daemon is asked about relays (`ClientMsg::Relay`),
/// each on channel 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelayAsk {
    PairOpen {
        id: u64,
    },
    Invite {
        id: u64,
        session: String,
        role: Role,
        expires: u32,
    },
    MachineAdd {
        id: u64,
        key: [u8; 32],
        name: String,
        addresses: Vec<String>,
        gives: Gives,
        relay: String,
        let_in_by: Option<[u8; 32]>,
        joined_at: JoinedAt,
    },
    MachineRelay {
        id: u64,
        who: String,
        change: MachineRelayChange,
    },
    ReachMe {
        id: u64,
        on: bool,
    },
}

/// Where a join reached the machine the relay's `MachineAdd` records,
/// and so how it is dialed from then on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinedAt {
    #[default]
    Relay,
    Addresses,
}

/// What changes about the relay of a machine a home dials
/// (`RelayAsk::MachineRelay`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MachineRelayChange {
    Home(Result<String, NoRelay>),
    Dial(bool),
    Told(Vec<String>),
}

/// A machine's home relay as the home that dials it keeps it
/// (`MachineInfo::relay`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRelay {
    pub relay: String,
    pub on: bool,
    pub relay_only: bool,
}

/// Why a machine has no home relay, as
/// its daemon tells it: a fact, so no client words a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoRelay {
    Off,
    Unnamed,
}

/// A daemon's home relay, as it tells its owners on other machines
/// (`ServerMsg::HomeRelay`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeRelay {
    pub relay: String,
    pub address: String,
}
