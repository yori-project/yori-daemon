//! What a socket's paths send of their own: probes, out of the socket the place
//! or the listener gives for where they go, or for the path they keep
//! alive; and pongs, from where their ping landed.
//!
//! A send that fails as a network loses a datagram (no route, an address
//! gone, a buffer full) is lost as the network would lose it. One that
//! fails for any other reason is said in the machine's log, once.

use super::{Paths, canonical};
use crate::relay::direct::landed::Landed;
use crate::relay::direct::probe::SIZE;
use crate::relay::direct::send_rule::Pair;
use crate::relay::gate::Gated;
use quinn::AsyncUdpSocket;
use quinn::udp::Transmit;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// A socket a probe goes out of: a listener's one socket, or one of a
/// place's, each bound to one address; behind its gate and pair filter,
/// which a probe goes by as anything the socket sends does.
pub(crate) struct Pinging {
    pub udp: Arc<Gated>,
    /// Its number, which the probes from it go by.
    pub socket: crate::relay::direct::landed::SocketId,
    /// Where it is bound.
    pub local: SocketAddr,
    /// The local address its probes go from, where the socket is bound to
    /// every address (a listener's): pinned, so a pong counts only where
    /// it lands there. `None` for a socket bound to one address,
    /// whose number says it.
    pub source: Option<IpAddr>,
}

impl Pinging {
    /// Where a probe sent by it left from, as a pong to it must land.
    pub(crate) fn landed(&self) -> Landed {
        Landed { socket: self.socket, on: self.source }
    }
}

/// A socket a probe goes out of, and where it is bound, whose family the
/// probe's destination is written in.
#[derive(Clone, Copy)]
struct Out<'a> {
    udp: &'a Gated,
    local: SocketAddr,
}

impl Paths {
    /// Send a probe to `to` out of `pinging`'s socket: it goes
    /// only where the send rule holds for its pair.
    pub(crate) fn send_probe(&self, pinging: &Pinging, to: SocketAddr, probe: &[u8; SIZE]) {
        self.send_pinned(Out { udp: pinging.udp.as_ref(), local: pinging.local }, to, pinging.source, probe);
    }

    /// Answer a ping from `to` that landed as `landed` with `pong`, out of
    /// `udp`, from the address it came to, when the socket says: only
    /// where the send rule holds for that pair. The pair is kept for the
    /// straight connection that follows.
    pub(super) fn answer(&self, udp: &Gated, to: SocketAddr, landed: Landed, pong: &[u8; SIZE]) {
        let Some(on) = landed.on else { return };
        udp.filter().pong_on(Pair::new(on, to.ip()));
        self.send_pinned(Out { udp, local: self.local() }, to, Some(on), pong);
    }

    /// Send `probe` to `to` out of `out`, from the local address `from`,
    /// or from where the socket sends it.
    fn send_pinned(&self, out: Out<'_>, to: SocketAddr, from: Option<IpAddr>, probe: &[u8; SIZE]) {
        let destination = in_family_of(out.local, to);
        let transmit = Transmit { destination, ecn: None, contents: probe, segment_size: None, src_ip: from };
        if let Err(failed) = out.udp.try_send(&transmit) {
            self.unsent(to, from, &failed);
        }
    }

    /// A probe to `to` from `from` couldn't be sent: lost, if a network
    /// would have lost it; said once, if not.
    fn unsent(&self, to: SocketAddr, from: Option<IpAddr>, failed: &io::Error) {
        if is_lost_by_a_network(failed) || self.said_unsent.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(log) = &self.log else { return };
        let from = from.map_or_else(|| "wherever the system sends it".to_string(), |from| from.to_string());
        log(format!("yori: a probe to {to} from {from} couldn't be sent ({failed}): this is said once"));
    }
}

/// Whether a send failed as a network loses a datagram: no route there,
/// the address it was to go from gone, or the socket's buffer full.
fn is_lost_by_a_network(failed: &io::Error) -> bool {
    if failed.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    let lost = [libc::ENETUNREACH, libc::EHOSTUNREACH, libc::ENETDOWN, libc::EHOSTDOWN, libc::EADDRNOTAVAIL];
    #[cfg(windows)]
    let lost = [
        10051, // WSAENETUNREACH
        10065, // WSAEHOSTUNREACH
        10050, // WSAENETDOWN
        10064, // WSAEHOSTDOWN
        10049, // WSAEADDRNOTAVAIL
    ];
    failed.raw_os_error().is_some_and(|code| lost.contains(&code))
}

/// `to` as a socket at `local` sends to it: an IPv4 address mapped into
/// IPv6 on an IPv6 socket bound to every address.
pub(super) fn in_family_of(local: SocketAddr, to: SocketAddr) -> SocketAddr {
    match (local.ip(), canonical(to).ip()) {
        (IpAddr::V6(v6), IpAddr::V4(v4)) if v6.is_unspecified() => {
            SocketAddr::new(v4.to_ipv6_mapped().into(), to.port())
        }
        _ => to,
    }
}
