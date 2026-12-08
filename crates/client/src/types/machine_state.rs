//! How the machine a client is connected to is doing, and how it is
//! reached.

/// How the machine a client is connected to is doing:
/// [`crate::Client::state`]. A machine is checked only while a client of it
/// is kept; nothing polls an idle one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineState {
    /// This machine's own daemon, through its socket.
    Local,
    /// Another machine, being dialed (at first, or again after its
    /// connection ended).
    Connecting,
    /// Another machine, connected: its round trip now, and how it is
    /// reached.
    Online {
        /// The round trip, as the transport measures it.
        rtt: std::time::Duration,
        /// How it is reached.
        path: Path,
    },
    /// Connected, but nothing has come from it for 10 s (not even a
    /// keepalive), before its idle timeout ends the connection. Keys typed
    /// meanwhile are bounded ([`crate::Attachment::input`]).
    NotAnswering,
    /// Dialing it failed, and why; when it was last connected, if it was.
    /// It is dialed again with a growing wait.
    Offline {
        /// Why the last dial failed.
        why: String,
        /// Nothing answered at all ([`crate::Error::NoAnswer`]): it is just
        /// off or out of reach, and `why` says nothing that needs you.
        silent: bool,
        /// When it was last connected.
        last_seen: Option<std::time::SystemTime>,
    },
    /// It refused this home's key, saying why: it no longer trusts it (or
    /// never did). It isn't dialed again ([`crate::Error::NotTrusted`]).
    NotTrusted {
        /// Its words.
        why: String,
    },
}

/// Whether this machine goes direct to the machines it reaches through a
/// relay, as its daemon says ([`crate::Client::direct_paths`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DirectPaths {
    /// On: a connection through a relay goes direct where a path answers.
    #[default]
    On,
    /// Off, because this machine's networks can't be read: every machine
    /// is reached through its relay, and a move to another network is
    /// noticed only when the relay stops answering.
    OffNetworksUnreadable,
}

/// How another machine is reached, as this client's own connection has
/// it: its transport's fact, not the daemon's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Path {
    /// Straight to it.
    Direct {
        /// Where its packets go.
        at: std::net::SocketAddr,
        /// `at` is on one of this machine's local networks: a private
        /// address on the subnet of one of its interfaces' (said "LAN",
        /// not the address). Never for a VPN's address, nor when this
        /// machine's networks can't be read.
        lan: bool,
    },
    /// Through its relay.
    Relayed {
        /// The relay, as a person reads it (`relay.example.org`).
        relay: String,
    },
    /// Through its relay, while a move to a direct path is under way:
    /// direct once it is over, or through the relay still if it failed.
    MovingToDirect {
        /// The relay it goes through until then.
        relay: String,
    },
}
