//! Going direct (D30): a connection that came through a relay finds a direct path to
//! the other machine when there is one, and moves to it on a new
//! connection there; and back to the relay, on another, when that path
//! goes quiet or stops carrying the connection.
//!
//! Nothing starts until the daemon at the end that accepted the
//! connection lets the other end in ([`crate::quic::Connection::go_direct`];
//! never a pairing); the end that dialed follows once it hears from it.
//! Then both ends tell each other every address they have (their
//! interfaces' and the one their relay sees them at, as the process's
//! looks find them, [`on_networks`]) inside the encrypted connection ([`exchange`]),
//! and ping the other's addresses at once; the first address whose pong
//! comes back is the path ([`going`]). Pings and pongs go straight over
//! UDP, beside the QUIC packets, tagged with a key both ends export from
//! the connection's TLS session ([`probe`]); a pong carries back a random
//! challenge from the address its ping went to, so only the two ends can
//! make one count, and only from where the ping was got ([`prober`]):
//! nobody else, the relay included, can make a connection take a path.
//! The end that dialed moves the connection ([`moves`]): a new
//! connection straight to the address, out of the socket whose probes
//! found it ([`straight`]), or back through the relay, carries the old
//! one's stream on from where it left off ([`crate::quic::moving`]).
//! [`upkeep`] runs it all for one connection, for as long as the
//! connection lasts.
//!
//! Each of those connections keeps to one path: one through the relay to
//! packets a relay carries (1200 bytes, no path MTU discovery), one
//! straight to the other machine finding how big its path lets them be.

pub(crate) mod beneath;
pub(crate) mod exchange;
pub(crate) mod going;
pub(crate) mod landed;
mod moves;
pub(crate) mod on_networks;
pub(crate) mod own;
pub(crate) mod pair_filter;
pub(crate) mod paths;
pub(crate) mod probe;
pub(crate) mod probed;
pub(crate) mod prober;
mod replay;
pub(crate) mod resume;
pub(crate) mod send_rule;
pub(crate) mod straight;
pub(crate) mod system_networks;
pub(crate) mod tag;
pub(crate) mod upkeep;

#[cfg(feature = "test-hooks")]
pub use own::OwnAddresses;
#[cfg(not(feature = "test-hooks"))]
pub(crate) use own::OwnAddresses;
pub use own::{TEST_ADDRESSES_VAR, tell_found_addresses};
