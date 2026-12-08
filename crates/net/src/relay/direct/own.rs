//! This end's own addresses, which it tells the other end of a connection
//! through a relay: every address its socket can be
//! reached at, local and public.
//!
//! - **Found** (what every user's processes do): the addresses of this
//!   machine's interfaces at the socket's port (only the socket's own,
//!   when it is bound to one), as the process's looks find them
//!   ([`super::system_networks`]), and the address its relay sees it at,
//!   when it reaches the relay over UDP from that socket. Loopback and
//!   link-local addresses are left out: no other machine reaches them.
//! - **Listed** (tests only, [`TEST_ADDRESSES_VAR`]): the addresses a
//!   file lists, read at each look, and nothing else: one interface,
//!   whose line `network <n>` numbers the network it is on, so a test
//!   moves a machine to another network that gives it the same addresses,
//!   beside the loopback every machine
//!   has, which carries no default route and is never told; and a line
//!   `elsewhere <address>` says that address is reached through an
//!   interface the file doesn't list (a tunnel's), so nothing listed
//!   sends there and every flow there from a listed address fails the
//!   send rule. A file that
//!   can't be read is as networks that can't be. The scenario harness's machines are all on
//!   loopback, where every one could reach every other; the run's network
//!   decides which can.

use crate::relay::stable::canonical;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Set only by tests and the scenario harness: a file of the addresses
/// this process tells as its own, one per line (none while it doesn't
/// exist), in place of those it would find. A daemon takes it only when a
/// test started it ([`tell_found_addresses`]).
pub const TEST_ADDRESSES_VAR: &str = "YORI_TEST_ADDRESSES";

/// The port a route is asked toward when the destination has none
/// ([`OwnAddresses::source_toward`]): any but 0 would do, as connecting a
/// UDP socket sends nothing.
const ROUTE_ASKED_PORT: u16 = 9;

/// This process's own addresses, once chosen or first read.
static OF_THIS_PROCESS: OnceLock<OwnAddresses> = OnceLock::new();

/// Where this end's addresses come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnAddresses {
    /// Its interfaces' and its relay's word, as they are now.
    Found,
    /// Only those this file lists, as it is now.
    Listed(PathBuf),
}

impl OwnAddresses {
    /// This process's: those it finds, once [`tell_found_addresses`] said
    /// so, or else as its environment says ([`OwnAddresses::from_env`]),
    /// read once.
    pub(crate) fn of_this_process() -> OwnAddresses {
        OF_THIS_PROCESS.get_or_init(OwnAddresses::from_env).clone()
    }

    /// [`OwnAddresses::Listed`], at the file [`TEST_ADDRESSES_VAR`]
    /// names, when it is set; else [`OwnAddresses::Found`].
    pub fn from_env() -> OwnAddresses {
        match std::env::var_os(TEST_ADDRESSES_VAR) {
            Some(file) => OwnAddresses::Listed(file.into()),
            None => OwnAddresses::Found,
        }
    }

    /// What the log says of addresses given for tests, once.
    pub(crate) fn note(&self) -> Option<String> {
        let OwnAddresses::Listed(file) = self else { return None };
        Some(format!(
            "yori: {TEST_ADDRESSES_VAR} is set: this machine tells the machines that reach it through a relay only the \
             addresses in {} (for tests only)",
            file.display()
        ))
    }

    /// The local address a datagram to `to` goes from now, as the
    /// system's routes say (asked of a socket connected there, which sends
    /// nothing), when found; for a test's addresses, the first its file
    /// lists of `to`'s family, as a machine with only those would send,
    /// and with none of that family listed, the machine's own loopback
    /// toward a loopback address, as every machine reaches its loopback;
    /// none toward an address it says is reached elsewhere. Port 0 asks
    /// of the address alone.
    pub(crate) fn source_toward(&self, to: SocketAddr) -> Option<IpAddr> {
        let to = canonical(to);
        if let OwnAddresses::Listed(file) = self {
            let listed = listed(file).ok()?;
            if listed.elsewhere.contains(&to.ip()) {
                return None;
            }
            let mut of_family = listed.addresses.into_iter().map(|address| canonical(address).ip());
            let first = of_family.find(|ip| ip.is_ipv4() == to.is_ipv4());
            return first.or_else(|| to.ip().is_loopback().then(|| loopback_of(to.ip())));
        }
        let anywhere: SocketAddr =
            if to.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
        let socket = std::net::UdpSocket::bind(anywhere).ok()?;
        socket.connect(route_asked_toward(to)).ok()?;
        Some(socket.local_addr().ok()?.ip().to_canonical())
    }

    /// What this end tells as its addresses, `here` being its own and
    /// `public` where its relay sees it: found ones with the public
    /// address first (across the internet it is the one that works), a
    /// test's file's as it lists them; each once.
    pub(crate) fn told(&self, here: Vec<SocketAddr>, public: Option<SocketAddr>) -> Vec<SocketAddr> {
        let public = match self {
            OwnAddresses::Found => public.map(canonical).filter(|address| reachable(address.ip())),
            OwnAddresses::Listed(_) => None,
        };
        let mut seen = std::collections::HashSet::new();
        public.into_iter().chain(here).filter(|address| seen.insert(*address)).collect()
    }
}

/// This process tells the addresses it finds, whatever its environment
/// says ([`TEST_ADDRESSES_VAR`]): a daemon a person started, said before
/// anything reads them (testing.md, "Settings for tests"). Once they have
/// been read otherwise this panics, saying so.
pub fn tell_found_addresses() {
    let told = OF_THIS_PROCESS.get_or_init(|| OwnAddresses::Found);
    assert_eq!(*told, OwnAddresses::Found, "this process read its own addresses before it was told to find them");
}

/// What a test's file lists ([`OwnAddresses::Listed`]). No file lists
/// nothing.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    pub addresses: Vec<SocketAddr>,
    /// The number its line `network <n>` gives the network they are on (0
    /// without one).
    pub network: u64,
    /// The addresses its lines `elsewhere <address>` say are reached
    /// through an interface it doesn't list.
    pub elsewhere: Vec<IpAddr>,
}

/// What the test's file `file` lists now.
pub(crate) fn listed(file: &Path) -> std::io::Result<Listed> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let after = |prefix: &'static str| text.lines().filter_map(move |line| line.trim().strip_prefix(prefix));
    Ok(Listed {
        addresses: text.lines().filter_map(|line| line.trim().parse().ok()).collect(),
        network: after("network ").find_map(|n| n.parse().ok()).unwrap_or(0),
        elsewhere: after("elsewhere ").filter_map(|ip| ip.parse::<IpAddr>().ok()).map(|ip| ip.to_canonical()).collect(),
    })
}

/// The loopback address of `ip`'s family.
pub(crate) fn loopback_of(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
    }
}

/// Whether another machine could reach this one at `ip`.
pub(crate) fn reachable(ip: IpAddr) -> bool {
    let link_local = match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    };
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() && !link_local
}

/// Where a socket is connected to ask the route toward `to`: `to` itself,
/// or with port 0 the same address at [`ROUTE_ASKED_PORT`]. macOS refuses
/// to connect a socket to port 0, where Linux allows it; the port never
/// changes the route, so any other asks the same.
fn route_asked_toward(to: SocketAddr) -> SocketAddr {
    if to.port() == 0 { SocketAddr::new(to.ip(), ROUTE_ASKED_PORT) } else { to }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_tells_the_public_address_first_and_nothing_no_other_machine_reaches() {
        let public: SocketAddr = "203.0.113.7:61000".parse().unwrap();
        let bound: SocketAddr = "192.0.2.4:4710".parse().unwrap();
        assert_eq!(OwnAddresses::Found.told(vec![bound], Some(public)), [public, bound]);
        // A relay on loopback, as every test's is.
        let loopback: SocketAddr = "127.0.0.1:4710".parse().unwrap();
        assert!(OwnAddresses::Found.told(Vec::new(), Some(loopback)).is_empty());
        assert_eq!(OwnAddresses::Found.told(vec![bound, bound], None), [bound], "each once");
    }

    #[test]
    fn listed_tells_only_what_its_file_says_never_a_public_address() {
        let listed = OwnAddresses::Listed("/nonexistent/yori-own".into());
        let (here, public): (SocketAddr, SocketAddr) =
            ("127.0.0.1:40001".parse().unwrap(), "203.0.113.7:61000".parse().unwrap());
        assert_eq!(listed.told(vec![here], Some(public)), [here]);
    }

    #[test]
    fn a_test_s_file_lists_its_addresses_and_numbers_its_network() {
        let dir = std::env::temp_dir().join(format!("yori-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("addresses");
        assert_eq!(listed(&file).unwrap(), Listed::default(), "no file: no address");
        std::fs::write(&file, "127.0.0.1:40001\nnot an address\nnetwork 3\nelsewhere 192.0.2.9\n").unwrap();
        let addresses = vec!["127.0.0.1:40001".parse().unwrap()];
        let elsewhere = vec!["192.0.2.9".parse().unwrap()];
        assert_eq!(listed(&file).unwrap(), Listed { addresses, network: 3, elsewhere });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_route_is_never_asked_of_port_0_which_macos_refuses_to_connect_to() {
        let to = |text: &str| text.parse::<SocketAddr>().unwrap();
        assert_eq!(route_asked_toward(to("192.0.2.7:0")), to("192.0.2.7:9"));
        assert_eq!(route_asked_toward(to("[2001:db8::7]:0")), to("[2001:db8::7]:9"));
        assert_eq!(route_asked_toward(to("192.0.2.7:4433")), to("192.0.2.7:4433"), "a port given is kept");
    }

    #[test]
    fn found_finds_a_source_toward_a_destination_given_no_port() {
        let to = |text: &str| text.parse::<SocketAddr>().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(OwnAddresses::Found.source_toward(to("127.0.0.1:4000")), Some(loopback));
        // The send rule asks of an address alone (`SystemRoutes::toward`).
        assert_eq!(OwnAddresses::Found.source_toward(to("127.0.0.1:0")), Some(loopback), "port 0");
    }

    #[test]
    fn listed_sends_from_its_first_address_of_where_it_goes_s_family() {
        let dir = std::env::temp_dir().join(format!("yori-own-source-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("addresses");
        std::fs::write(&file, "[2001:db8::7]:40001\n192.0.2.7:40001\n192.0.2.8:40001\n").unwrap();
        let listed = OwnAddresses::Listed(file.clone());
        let to = |text: &str| text.parse::<SocketAddr>().unwrap();
        assert_eq!(listed.source_toward(to("198.51.100.1:4000")), Some("192.0.2.7".parse().unwrap()));
        assert_eq!(listed.source_toward(to("[2001:db8::1]:4000")), Some("2001:db8::7".parse().unwrap()));
        std::fs::write(&file, "192.0.2.7:40001\n").unwrap();
        assert_eq!(listed.source_toward(to("[2001:db8::1]:4000")), None, "none of that family");
        assert_eq!(listed.source_toward(to("[::1]:4000")), Some("::1".parse().unwrap()), "loopback, from loopback");
        assert_eq!(listed.source_toward(to("127.0.0.1:4000")), Some("192.0.2.7".parse().unwrap()));
        std::fs::write(&file, "192.0.2.7:40001\nelsewhere 198.51.100.1\n").unwrap();
        assert_eq!(listed.source_toward(to("198.51.100.1:4000")), None, "reached elsewhere");
        assert_eq!(listed.source_toward(to("198.51.100.2:4000")), Some("192.0.2.7".parse().unwrap()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
