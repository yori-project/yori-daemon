//! The NAT64 prefix of each interface, for its epoch: how a relay written as an
//! IPv4 address is reached from an IPv6-only network. Taken from the network's
//! router advertisements once one is heard (PREF64, RFC 8781; on Linux heard
//! only as a routing netlink event, whose prefix and lifetime are taken from
//! the kernel's message itself), and until then from the network's DNS64
//! (RFC 7050: the addresses `ipv4only.arpa` is given, which embed the
//! well-known IPv4 addresses). A prefix belongs to the epoch it was learned
//! in, so a new epoch learns its own, and one heard with a lifetime is
//! dropped once that ends. The addresses are made as RFC 6052 says.
//! (macOS synthesizes for itself, and asks nothing of this.)

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;
use tokio::time::Instant;

/// The most interfaces a prefix is kept for.
const INTERFACES: usize = 64;

/// The IPv4 addresses `ipv4only.arpa` has (RFC 7050).
const IPV4ONLY: [Ipv4Addr; 2] = [Ipv4Addr::new(192, 0, 0, 170), Ipv4Addr::new(192, 0, 0, 171)];

/// The ND option a PREF64 is (RFC 8781), and its length in 8-byte units.
// Only Linux's routing netlink passes a router advertisement's options
// on; macOS synthesizes for itself.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PREF64_TYPE: u8 = 38;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PREF64_UNITS: u8 = 2;

/// A NAT64 prefix: its first `len` bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Prefix {
    bits: Ipv6Addr,
    len: u8,
}

/// Where each prefix length puts an IPv4 address's four bytes in an IPv6
/// one (RFC 6052, 2.2): byte 8 is always left zero.
fn places(len: u8) -> Option<[usize; 4]> {
    match len {
        32 => Some([4, 5, 6, 7]),
        40 => Some([5, 6, 7, 9]),
        48 => Some([6, 7, 9, 10]),
        56 => Some([7, 9, 10, 11]),
        64 => Some([9, 10, 11, 12]),
        96 => Some([12, 13, 14, 15]),
        _ => None,
    }
}

impl Prefix {
    /// The first `len` bits of `bits`, for a length RFC 6052 allows.
    pub(crate) fn new(bits: Ipv6Addr, len: u8) -> Option<Prefix> {
        places(len)?;
        let mut octets = bits.octets();
        octets[usize::from(len / 8)..].fill(0);
        Some(Prefix { bits: octets.into(), len })
    }

    /// `v4` reached through this prefix.
    // macOS synthesizes for itself and asks nothing of the prefixes.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn synthesize(self, v4: Ipv4Addr) -> Ipv6Addr {
        let mut octets = self.bits.octets();
        let places = places(self.len).expect("a prefix's length is one RFC 6052 allows");
        for (at, byte) in places.into_iter().zip(v4.octets()) {
            octets[at] = byte;
        }
        octets.into()
    }

    /// The IPv4 address `address` embeds at this prefix's length.
    fn embedded(self, address: Ipv6Addr) -> Ipv4Addr {
        let octets = address.octets();
        let places = places(self.len).expect("a prefix's length is one RFC 6052 allows");
        Ipv4Addr::from(places.map(|at| octets[at]))
    }
}

/// The prefix the answers to `ipv4only.arpa` show (RFC 7050, 3): the
/// longest length at which one of them embeds a well-known address, the
/// byte RFC 6052 leaves zero being zero.
// macOS synthesizes for itself and asks nothing of the prefixes.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn from_ipv4only(answers: &[Ipv6Addr]) -> Option<Prefix> {
    let lengths = [96, 64, 56, 48, 40, 32];
    answers.iter().find_map(|answer| {
        lengths.into_iter().find_map(|len| {
            let prefix = Prefix::new(*answer, len)?;
            let embeds = IPV4ONLY.contains(&prefix.embedded(*answer));
            (embeds && (len == 96 || answer.octets()[8] == 0)).then_some(prefix)
        })
    })
}

/// A PREF64 a router on the interface `index` advertised, as the system
/// heard it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Advertised {
    pub index: u32,
    pub pref64: Pref64,
}

/// A PREF64 option a router advertised: its prefix and lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pref64 {
    pub prefix: Prefix,
    pub lifetime: Duration,
}

/// The PREF64 among the ND options `options` (RFC 8781, 4): a scaled
/// lifetime of 8-second units and a prefix length code in two bytes, then
/// the prefix's first 96 bits. A lifetime of zero withdraws it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn pref64(mut options: &[u8]) -> Option<Pref64> {
    while let [kind, units, ..] = *options {
        let len = usize::from(units) * 8;
        if len == 0 || options.len() < len {
            return None;
        }
        if kind == PREF64_TYPE && units == PREF64_UNITS {
            return pref64_option(&options[..len]);
        }
        options = &options[len..];
    }
    None
}

/// The PREF64 option `option`, whole: its lifetime and length code, then
/// its prefix's first 96 bits.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pref64_option(option: &[u8]) -> Option<Pref64> {
    let word = u16::from_be_bytes([option[2], option[3]]);
    let mut bits = [0u8; 16];
    bits[..12].copy_from_slice(&option[4..16]);
    let lifetime = Duration::from_secs(u64::from(word >> 3) * 8);
    Some(Pref64 { prefix: Prefix::new(bits.into(), prefix_length(word & 0x7)?)?, lifetime })
}

/// The prefix length a PREF64's length code names (RFC 8781, 4).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn prefix_length(code: u16) -> Option<u8> {
    match code {
        0 => Some(96),
        1 => Some(64),
        2 => Some(56),
        3 => Some(48),
        4 => Some(40),
        5 => Some(32),
        _ => None,
    }
}

/// Each interface's NAT64 prefix, for the epoch it was learned in.
#[derive(Debug, Default)]
pub(crate) struct Prefixes {
    by_interface: HashMap<u32, Learned>,
    /// When the newest advertisement taken was heard.
    taken: Option<Instant>,
}

#[derive(Clone, Copy, Debug)]
struct Learned {
    epoch: u64,
    prefix: Prefix,
    how: How,
}

/// How a prefix was learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// From the network's router, until this.
    Advertised { until: Instant },
    /// From the network's DNS64.
    LookedUp,
}

impl Prefixes {
    /// The prefix of the interface `index` in its epoch `epoch` at `now`,
    /// if one was learned there and hasn't run out.
    // macOS synthesizes for itself and asks nothing of the prefixes.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn of(&self, index: u32, epoch: u64, now: Instant) -> Option<Prefix> {
        let learned = self.by_interface.get(&index).filter(|learned| learned.epoch == epoch)?;
        match learned.how {
            How::Advertised { until } if until <= now => None,
            How::Advertised { .. } | How::LookedUp => Some(learned.prefix),
        }
    }

    /// The interface `index`, in its epoch `epoch`, was advertised `heard`
    /// at `at`: it is that epoch's prefix until its lifetime ends, whatever
    /// was looked up; a lifetime of zero withdraws it.
    pub(crate) fn advertised(&mut self, index: u32, epoch: u64, heard: Pref64, at: Instant) {
        if heard.lifetime.is_zero() {
            self.by_interface.remove(&index);
            return;
        }
        let how = How::Advertised { until: at + heard.lifetime };
        self.learn(index, Learned { epoch, prefix: heard.prefix, how });
    }

    /// The interface `index`'s DNS64, in its epoch `epoch`, showed
    /// `prefix` at `now`: it is that epoch's, unless a router advertised
    /// one that hasn't run out.
    // macOS synthesizes for itself and asks nothing of the prefixes.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn looked_up(&mut self, index: u32, epoch: u64, prefix: Prefix, now: Instant) {
        let advertised = self.by_interface.get(&index).is_some_and(|learned| {
            learned.epoch == epoch && matches!(learned.how, How::Advertised { until } if until > now)
        });
        if !advertised {
            self.learn(index, Learned { epoch, prefix, how: How::LookedUp });
        }
    }

    /// At a look whose interfaces' epochs `current` gives (none for one
    /// gone): each advertisement in `heard` not taken yet is its
    /// interface's in the epoch it has now, the look being the first after
    /// it was heard; then what an epoch no longer current had is forgotten.
    pub(crate) fn looked(&mut self, heard: &[(Advertised, Instant)], current: impl Fn(u32) -> Option<u64>) {
        let fresh = heard.iter().filter(|(_, at)| self.taken.is_none_or(|taken| *at > taken));
        for (advertised, at) in fresh.copied().collect::<Vec<_>>() {
            if let Some(epoch) = current(advertised.index) {
                self.advertised(advertised.index, epoch, advertised.pref64, at);
            }
        }
        self.taken = heard.iter().map(|(_, at)| *at).max().max(self.taken);
        self.keep_current(current);
    }

    /// Forget every prefix of an epoch `current` no longer has (its
    /// interface's current epoch, or none for one gone).
    pub(crate) fn keep_current(&mut self, current: impl Fn(u32) -> Option<u64>) {
        self.by_interface.retain(|index, learned| current(*index) == Some(learned.epoch));
    }

    fn learn(&mut self, index: u32, learned: Learned) {
        if self.by_interface.len() >= INTERFACES && !self.by_interface.contains_key(&index) {
            return;
        }
        self.by_interface.insert(index, learned);
    }
}

#[cfg(test)]
mod tests;
