//! What a dial that reached nothing ends with: what a person can do about it,
//! which depends on the paths that were tried.

use super::{DialError, How, PORT};
use crate::relay::ConnectFailed;
use std::net::SocketAddr;

/// The UDP port of the machine's own addresses, when one was tried (or
/// one couldn't be looked up): the router in front of it is something a
/// person can do something about. None when only its relay was tried.
pub(super) fn directly(targets: &[(String, SocketAddr)], unresolved: bool) -> Option<u16> {
    let port = targets.first().map_or(PORT, |(_, address)| address.port());
    (!targets.is_empty() || unresolved).then_some(port)
}

/// What a person can do about a dial to `name` that reached nothing,
/// after what each attempt said: for an address of the machine's own
/// (`directly`, its port), the router in front of it; through its relay alone,
/// nothing about a router is true, and a machine nothing answers for is
/// at its relay only while it runs and lets this device in through it. A relay
/// that can't be reached, or a machine that is busy, has said so already.
pub(super) fn hint(name: &str, directly: Option<u16>, hows: &[How]) -> String {
    if let Some(port) = directly {
        return format!("; if it's behind a router, its UDP port {port} must be reachable");
    }
    if hows.contains(&How::Silent) {
        return format!("; {name} is at its relay only while it runs and lets this device in through it");
    }
    String::new()
}

/// What a dial was, none of whose paths gave a connection or answered
/// with another key, each failing as `hows` says, in words `why`. A dial
/// that went through a relay alone, which wasn't reached, carries why as
/// a case (`relay`).
pub(super) fn ended(hows: &[How], why: String, relay: Option<Box<ConnectFailed>>) -> DialError {
    match relay {
        Some(failed) if hows.len() == 1 => DialError::RelayUnreached { why, failed: *failed },
        _ => How::all(hows, why),
    }
}

impl How {
    /// What a dial was, none of whose addresses gave a connection or
    /// answered with another key, each failing so (`name` has `none`).
    pub(super) fn all(hows: &[How], why: String) -> DialError {
        let only = |allowed: &[How]| hows.iter().all(|how| allowed.contains(how));
        if only(&[How::NotListening]) {
            DialError::NotListening(why)
        } else if only(&[How::Silent, How::NotListening]) {
            DialError::NoAnswer(why)
        } else if only(&[How::Silent, How::NotListening, How::Busy]) {
            DialError::Busy(why)
        } else if only(&[How::Other]) {
            DialError::Unreachable(why)
        } else {
            DialError::Partly(why)
        }
    }
}
