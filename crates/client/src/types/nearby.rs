//! The machines announcing themselves on the LAN, and what a watch of
//! them tells.

use super::Fingerprint;

/// A machine announcing itself on the LAN:
/// [`crate::Client::nearby`], [`crate::Client::watch_nearby`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nearby {
    /// What it calls itself: a label.
    pub name: String,
    /// Its device key's fingerprint, as it announces it.
    pub fingerprint: Fingerprint,
    /// Where to dial it (`ip:port`), to pair with it.
    pub addresses: Vec<String>,
}

/// What a watch of the machines nearby tells ([`crate::NearbyWatch::next`]):
/// each as this machine's daemon says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NearbyEvent {
    /// The daemon looks now (at first, and again after its connection
    /// ended and came back): no machine is known yet, and each it finds
    /// follows.
    Watching,
    /// A machine was found, or what one found earlier announces changed:
    /// it replaces the one with its fingerprint.
    Found(Nearby),
    /// The machine with this fingerprint announces no longer.
    Gone(Fingerprint),
    /// The connection to the daemon ended: it looks no longer, and none
    /// of the machines it found is known any more. The watch goes on by
    /// itself once the daemon answers again (`Watching`).
    Away,
    /// The watch is over, and why: the daemon refused it (it doesn't look
    /// on the network: `lan = false`; or it is now an older build), or
    /// its looking ended by itself (what looks on the network for it
    /// stopped). Nothing it found is known any more, and nothing follows:
    /// a fresh watch has the daemon look afresh.
    Ended(String),
}
