//! What only macOS itself can answer: its interfaces' list, an IPv6
//! address's flags, and dumps of its routing table.

use super::{defaults, neighbours};
use crate::relay::direct::system_networks::reading::{Address, AddressState, Link, LinkKind, Reading};
use std::ffi::CStr;
use std::io;
use std::net::IpAddr;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// An IPv6 address's flags (`<netinet6/in6_var.h>`).
const IN6_IFF_TENTATIVE: libc::c_int = 0x02;
const IN6_IFF_DUPLICATED: libc::c_int = 0x04;
const IN6_IFF_DEPRECATED: libc::c_int = 0x10;

/// `SIOCGIFAFLAG_IN6`: `_IOWR('i', 73, struct in6_ifreq)`.
const SIOCGIFAFLAG_IN6: libc::c_ulong = 0xc000_0000
    | ((std::mem::size_of::<libc::in6_ifreq>() as libc::c_ulong & 0x1fff) << 16)
    | (b'i' as libc::c_ulong) << 8
    | 73;

/// How many times the routing table is asked for before giving up.
const DUMP_TRIES: usize = 8;

/// The machine's networks now.
pub(in crate::platform::network_state) fn read() -> io::Result<Reading> {
    let (links, addresses) = interfaces()?;
    let routes = dump(libc::NET_RT_DUMP, 0)?;
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
    // Without the link-layer entries no router's hardware address is
    // known, and an unknown one is never compared: the look goes on.
    let entries = dump(libc::NET_RT_FLAGS, libc::RTF_LLINFO).unwrap_or_default();
    let neighbours = neighbours(&entries, now, max_age().unwrap_or(1200));
    Ok(Reading { links, addresses, defaults: defaults(&routes), neighbours })
}

/// Every interface, by its link-layer entry, and every address.
fn interfaces() -> io::Result<(Vec<Link>, Vec<Address>)> {
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `first` is valid for the pointer `getifaddrs` writes.
    if unsafe { libc::getifaddrs(&mut first) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let flags_socket = inet6_socket().ok();
    let (mut links, mut addresses) = (Vec::new(), Vec::new());
    let mut at = first;
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list `getifaddrs` made, freed
        // only below.
        let entry = unsafe { &*at };
        at = entry.ifa_next;
        // SAFETY: every entry has a name, a C string.
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned();
        // SAFETY: an entry's address, where there is one, is a socket
        // address of its family's length.
        match unsafe { entry.ifa_addr.as_ref() }.map(|address| address.sa_family as libc::c_int) {
            Some(libc::AF_LINK) => links.extend(link(entry, &name)),
            Some(libc::AF_INET | libc::AF_INET6) => addresses.extend(address(entry, &name, flags_socket.as_ref())),
            _ => {}
        }
    }
    // SAFETY: `first` is the list `getifaddrs` made, freed once.
    unsafe { libc::freeifaddrs(first) };
    Ok((links, addresses))
}

/// The link an interface's link-layer entry is.
fn link(entry: &libc::ifaddrs, name: &str) -> Option<Link> {
    // SAFETY: a link-layer entry's address is a `sockaddr_dl`.
    let address = unsafe { &*entry.ifa_addr.cast::<libc::sockaddr_dl>() };
    // SAFETY: a link-layer entry's data, where there is one, is its
    // `if_data`.
    let data = unsafe { entry.ifa_data.cast::<libc::if_data>().as_ref() }?;
    let changed = &data.ifi_lastchange;
    let carrier = (changed.tv_sec as i64 as u64).wrapping_mul(1_000_000).wrapping_add(changed.tv_usec as i64 as u64);
    let index = u32::from(address.sdl_index);
    Some(Link { index, name: name.into(), carrier, kind: LinkKind::Physical, master: None, lower: None })
}

/// The address an interface's IP entry is, with its state.
fn address(entry: &libc::ifaddrs, name: &str, flags_socket: Option<&OwnedFd>) -> Option<Address> {
    let c_name = std::ffi::CString::new(name).ok()?;
    // SAFETY: `c_name` is a C string, alive for the call.
    let index = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
    // SAFETY: an IP entry's address is a `sockaddr_in` or `sockaddr_in6`.
    let (ip, state) = unsafe {
        match (*entry.ifa_addr).sa_family as libc::c_int {
            libc::AF_INET => {
                let v4 = &*entry.ifa_addr.cast::<libc::sockaddr_in>();
                (IpAddr::from(v4.sin_addr.s_addr.to_ne_bytes()), AddressState::Preferred)
            }
            _ => {
                let v6 = &*entry.ifa_addr.cast::<libc::sockaddr_in6>();
                let state =
                    flags_socket.and_then(|socket| state(socket, &c_name, v6)).unwrap_or(AddressState::Preferred);
                (IpAddr::from(v6.sin6_addr.s6_addr), state)
            }
        }
    };
    // SAFETY: an entry's netmask, where there is one, is a socket
    // address `sa_len` bytes long.
    let mask = unsafe {
        entry
            .ifa_netmask
            .as_ref()
            .map(|mask| std::slice::from_raw_parts(entry.ifa_netmask.cast::<u8>(), mask.sa_len.into()))
    };
    let prefix = super::prefix_of(mask.unwrap_or_default(), ip.is_ipv6());
    (index != 0).then_some(Address { index, ip, prefix, state, port: None })
}

/// A socket of the IPv6 family to ask an address's flags on.
fn inet6_socket() -> io::Result<OwnedFd> {
    // SAFETY: `socket` takes no pointers; a negative result is an error.
    let raw = unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a descriptor just opened, owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// The state of the IPv6 address `v6` of the interface `name`, from its
/// flags.
fn state(socket: &OwnedFd, name: &CStr, v6: &libc::sockaddr_in6) -> Option<AddressState> {
    // SAFETY: `in6_ifreq` is plain data, for which zero is valid.
    let mut asked: libc::in6_ifreq = unsafe { std::mem::zeroed() };
    for (slot, byte) in asked.ifr_name.iter_mut().zip(name.to_bytes()) {
        *slot = *byte as libc::c_char;
    }
    asked.ifr_ifru.ifru_addr = *v6;
    // SAFETY: `asked` is the `in6_ifreq` the request takes, alive for the call.
    if unsafe { libc::ioctl(socket.as_raw_fd(), SIOCGIFAFLAG_IN6, &mut asked) } < 0 {
        return None;
    }
    // SAFETY: the answer's flags are what the request writes.
    let flags = unsafe { asked.ifr_ifru.ifru_flags6 };
    Some(if flags & (IN6_IFF_TENTATIVE | IN6_IFF_DUPLICATED) != 0 {
        AddressState::Tentative
    } else if flags & IN6_IFF_DEPRECATED != 0 {
        AddressState::Deprecated
    } else {
        AddressState::Preferred
    })
}

/// A dump of the routing table (`how`, with `flags` for those it takes),
/// of every family.
fn dump(how: libc::c_int, flags: libc::c_int) -> io::Result<Vec<u8>> {
    // The table may grow between asking its size and reading it: asked
    // again, with more room, until it fits.
    for _ in 0..DUMP_TRIES {
        match dump_once(how, flags) {
            Err(e) if e.raw_os_error() == Some(libc::ENOMEM) => continue,
            dumped => return dumped,
        }
    }
    Err(io::Error::other("the routing table kept growing as it was read"))
}

fn dump_once(how: libc::c_int, flags: libc::c_int) -> io::Result<Vec<u8>> {
    let mut asked = [libc::CTL_NET, libc::PF_ROUTE, 0, libc::AF_UNSPEC, how, flags];
    let mut ask = |into: *mut libc::c_void, size: &mut usize| {
        // SAFETY: `asked` is valid for its length, and `into` for `size`
        // bytes (or null, which asks the size alone), alive for the call.
        let done = unsafe { libc::sysctl(asked.as_mut_ptr(), asked.len() as u32, into, size, std::ptr::null_mut(), 0) };
        if done < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    };
    let mut size = 0;
    ask(std::ptr::null_mut(), &mut size)?;
    let mut table = vec![0u8; size + size / 2];
    let mut size = table.len();
    ask(table.as_mut_ptr().cast(), &mut size)?;
    table.truncate(size);
    Ok(table)
}

/// How long the system keeps an IPv4 link-layer entry after it was last
/// refreshed, in seconds.
fn max_age() -> Option<i64> {
    let mut age: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let name = c"net.link.ether.inet.max_age";
    // SAFETY: `age` is valid for `size` bytes, alive for the call.
    let done = unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut age).cast(), &mut size, std::ptr::null_mut(), 0) };
    (done == 0).then_some(i64::from(age))
}
