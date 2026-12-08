//! Reaching a relay written as an IPv4 address from an IPv6-only network:
//! through the network's NAT64. macOS makes the address itself (its resolver
//! synthesizes one for an IPv4 literal on such a network). Elsewhere it is made
//! from the NAT64 prefix of the interface new IPv6 traffic leaves by, for that
//! interface's epoch ([`super::nat64`]): the one its routers advertised,
//! or else the one its DNS64 shows, looked up no longer than the caller
//! can wait (a take-over's deadline).

use super::nat64::{Prefix, Prefixes, from_ipv4only};
use super::{Source, SystemNetworks};
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use tokio::time::Instant;

/// The well-known NAT64 prefix (RFC 6052): only what finds the interface
/// new IPv6 traffic to a NAT64 leaves by.
#[cfg(not(target_os = "macos"))]
const WELL_KNOWN: Ipv6Addr = Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0);

impl SystemNetworks {
    /// `v4` as this machine reaches it now through its network's NAT64,
    /// trying no later than `by`. `None`: no NAT64 is known by then, or
    /// these networks aren't the system's (a test's).
    pub async fn synthesize(&self, v4: Ipv4Addr, by: Instant) -> Option<Ipv6Addr> {
        if !matches!(self.0.source, Source::System) {
            return None;
        }
        #[cfg(target_os = "macos")]
        return macos::synthesized(v4, by).await;
        #[cfg(not(target_os = "macos"))]
        {
            let (index, epoch) = self.ipv6_interface().await?;
            let prefix = prefix_of(&self.0.nat64, (index, epoch), ipv4only(), by).await?;
            Some(prefix.synthesize(v4))
        }
    }

    /// The interface new IPv6 traffic to a NAT64 leaves by, and its epoch,
    /// as the latest look found it.
    #[cfg(not(target_os = "macos"))]
    async fn ipv6_interface(&self) -> Option<(u32, u64)> {
        use super::routes::{Routes as _, SystemRoutes};
        let snapshot = self.looks().snapshot().borrow().clone()?;
        let toward = tokio::task::spawn_blocking(|| SystemRoutes.toward(WELL_KNOWN.into()));
        let source = toward.await.ok()??;
        let tracked = snapshot.holding(source)?;
        Some((tracked.index, tracked.epoch))
    }
}

/// The NAT64 prefix of the interface `on` (its index and epoch): learned
/// already for that epoch, or shown by the DNS64 answers `lookup` gives
/// before `by` (RFC 7050) and kept for it. A lookup past `by` is
/// abandoned, and nothing is kept of it.
// macOS synthesizes for itself and asks nothing of the prefixes.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) async fn prefix_of(
    prefixes: &Mutex<Prefixes>,
    on: (u32, u64),
    lookup: impl Future<Output = io::Result<Vec<Ipv6Addr>>>,
    by: Instant,
) -> Option<Prefix> {
    let (index, epoch) = on;
    if let Some(prefix) = prefixes.lock().unwrap().of(index, epoch, Instant::now()) {
        return Some(prefix);
    }
    let answers = tokio::time::timeout_at(by, lookup).await.ok()?.ok()?;
    let prefix = from_ipv4only(&answers)?;
    prefixes.lock().unwrap().looked_up(index, epoch, prefix, Instant::now());
    Some(prefix)
}

/// What the system's resolver gives `ipv4only.arpa` (RFC 7050): on a
/// network with DNS64, addresses that embed the well-known IPv4 ones.
#[cfg(not(target_os = "macos"))]
async fn ipv4only() -> io::Result<Vec<Ipv6Addr>> {
    let found = tokio::net::lookup_host(("ipv4only.arpa", 0)).await?;
    Ok(found
        .filter_map(|address| match address.ip() {
            std::net::IpAddr::V6(v6) => Some(v6),
            std::net::IpAddr::V4(_) => None,
        })
        .collect())
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CString;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use tokio::time::Instant;

    /// `AI_DEFAULT` (`<netdb.h>`: `AI_V4MAPPED_CFG | AI_ADDRCONFIG`): the
    /// flags under which the resolver synthesizes an IPv6 address for an
    /// IPv4 literal on a NAT64 network.
    const AI_DEFAULT: libc::c_int = 0x600;

    /// `v4` as the system synthesizes it, asked off the async threads no
    /// later than `by`: `None` where it makes none.
    pub(super) async fn synthesized(v4: Ipv4Addr, by: Instant) -> Option<Ipv6Addr> {
        let asked = tokio::task::spawn_blocking(move || synthesize(v4));
        tokio::time::timeout_at(by, asked).await.ok()?.ok()?
    }

    /// The first IPv6 address the resolver gives the literal `v4`. Blocks.
    fn synthesize(v4: Ipv4Addr) -> Option<Ipv6Addr> {
        let host = CString::new(v4.to_string()).ok()?;
        // SAFETY: `addrinfo` is plain integers and null pointers, for which
        // zero is valid.
        let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
        (hints.ai_family, hints.ai_socktype, hints.ai_flags) = (libc::PF_UNSPEC, libc::SOCK_DGRAM, AI_DEFAULT);
        let mut found: *mut libc::addrinfo = std::ptr::null_mut();
        // SAFETY: `host` is a C string and `hints` an `addrinfo`, both alive
        // for the call; `found` is written by it and freed below.
        if unsafe { libc::getaddrinfo(host.as_ptr(), std::ptr::null(), &hints, &mut found) } != 0 {
            return None;
        }
        let mut at = found;
        let mut synthesized = None;
        while !at.is_null() && synthesized.is_none() {
            // SAFETY: `at` is an entry of the list `getaddrinfo` made.
            let entry = unsafe { &*at };
            if entry.ai_family == libc::AF_INET6 && !entry.ai_addr.is_null() {
                // SAFETY: an entry of the IPv6 family holds a `sockaddr_in6`.
                let address = unsafe { &*entry.ai_addr.cast::<libc::sockaddr_in6>() };
                synthesized = Some(Ipv6Addr::from(address.sin6_addr.s6_addr));
            }
            at = entry.ai_next;
        }
        // SAFETY: `found` is the list `getaddrinfo` made, freed once.
        unsafe { libc::freeaddrinfo(found) };
        synthesized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v6(text: &str) -> Ipv6Addr {
        text.parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_prefix_is_looked_up_once_for_its_epoch_and_a_lookup_past_the_deadline_is_abandoned() {
        let prefixes = Mutex::new(Prefixes::default());
        let by = Instant::now() + std::time::Duration::from_secs(2);
        let never = std::future::pending::<io::Result<Vec<Ipv6Addr>>>();
        assert_eq!(prefix_of(&prefixes, (2, 1), never, by).await, None, "abandoned at the deadline");
        assert_eq!(Instant::now(), by);
        assert_eq!(prefixes.lock().unwrap().of(2, 1, Instant::now()), None, "nothing kept of it");
        let answered = async { Ok(vec![v6("2001:db8:aa::c000:aa")]) };
        let later = Instant::now() + std::time::Duration::from_secs(2);
        let prefix = prefix_of(&prefixes, (2, 1), answered, later).await.unwrap();
        assert_eq!(prefix.synthesize(Ipv4Addr::new(198, 51, 100, 7)), v6("2001:db8:aa::c633:6407"));
        let not_asked = async { panic!("looked up again in the same epoch") };
        assert_eq!(prefix_of(&prefixes, (2, 1), not_asked, later).await, Some(prefix));
    }
}
