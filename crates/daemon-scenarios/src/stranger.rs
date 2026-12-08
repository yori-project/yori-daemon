//! Strangers (S-084): someone no machine of the run knows,
//! holding a key of their own, who dials a machine through its home relay
//! from an address of loopback, so the relay sees them there and tells the
//! machine so. Like Mallory (`yori_scenario::Mallory`), a stranger is the
//! harness, running `crates/net`'s own dialer: its sockets are bound at the
//! stranger's address (`Dialer::binding`), and its place at a relay is
//! reached from there too, its own addresses being that one alone
//! (`Dialer::telling`, a file listing it).
//!
//! Only `127.0.0.1` is on loopback without privileges everywhere: Linux
//! routes all of `127.0.0.0/8` there, macOS configures only `127.0.0.1`.
//! So S-084's stranger is there, as the relay and the machines are; a
//! stranger at an address the machine doesn't have fails the step that
//! makes them, saying so. That a machine counts a relayed dialer's own
//! address, not the relay's, is proven where two addresses can be told
//! apart: `crates/net`'s `quic/arriving.rs` tests.

mod first_packet_only;

use crate::MachineNetworkSettings as _;
use anyhow::{Context as _, Result, anyhow, bail};
use first_packet_only::FirstPacketOnly;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, DialError, Dialer, Through, Timers};
use yori_relay_client::RelayAt;
use yori_scenario::{CHECK_TIMEOUT, Machine, Steps, World};

/// How long a stranger's connection to a relay has over UDP: as long as
/// a check, so a busy machine never sends it over TCP, where its socket
/// isn't the one bound at its address.
const UDP_PATIENCE: Duration = CHECK_TIMEOUT;

/// How soon a stranger turned away as busy dials again.
const DIAL_AGAIN: Duration = Duration::from_millis(200);

/// Someone no machine of the run knows, at an address of their own.
pub struct Stranger {
    name: String,
    at: Ipv4Addr,
    key: DeviceKey,
    /// A file listing `at` alone: the addresses its dialer has.
    addresses: PathBuf,
    steps: Arc<Steps>,
}

/// Handshakes a stranger holds open with a machine. Dropped, they end.
pub struct HeldHandshakes(Vec<tokio::task::JoinHandle<()>>);

impl Drop for HeldHandshakes {
    fn drop(&mut self) {
        self.0.iter().for_each(tokio::task::JoinHandle::abort);
    }
}

/// A world's strangers.
pub trait WithStrangers {
    /// `name`, a stranger with a key of their own, whose packets come
    /// from `at` on loopback. Fails if `at` isn't an address this
    /// machine's loopback has.
    fn stranger(&mut self, name: &str, at: Ipv4Addr) -> impl Future<Output = Result<Stranger>> + Send;
}

impl WithStrangers for World {
    async fn stranger(&mut self, name: &str, at: Ipv4Addr) -> Result<Stranger> {
        let (steps, addresses) = (self.steps(), self.root().join(format!("stranger-{name}-addresses")));
        let making = async {
            UdpSocket::bind((at, 0)).with_context(|| {
                format!("{at} isn't an address of this machine's loopback (macOS has only 127.0.0.1 there)")
            })?;
            std::fs::write(&addresses, format!("{at}:0\n"))?;
            let key = DeviceKey::generate()?;
            Ok(Stranger { name: name.to_string(), at, key, addresses, steps: steps.clone() })
        };
        steps.record(name, format!("is a stranger at {at}, with a key of their own"), making).await
    }
}

impl Stranger {
    /// Hold `n` handshakes with `machine` open through its home relay,
    /// each on a connection to the relay of its own, stopped after its
    /// first packet: once `machine` has answered each, it counts them all
    /// as handshakes in progress from this stranger's address.
    pub async fn holds_handshakes_with(&self, machine: &Machine, n: usize) -> Result<HeldHandshakes> {
        let what = format!("holds {n} handshakes with {} open, each stopped after its first packet", machine.name());
        self.steps.record(&self.name, what, self.hold_handshakes(machine, n)).await
    }

    async fn hold_handshakes(&self, machine: &Machine, n: usize) -> Result<HeldHandshakes> {
        let relay = home_relay(machine).await?;
        let mut answers = Vec::new();
        let mut held = Vec::new();
        for _ in 0..n {
            let stalls = FirstPacketOnly::new(relay.clone());
            answers.push(stalls.answered());
            let (dialer, name) = (self.dialer(), machine.name().to_string());
            let through = Through { relay: Arc::new(stalls), key: machine.device_key()?.public() };
            held.push(tokio::spawn(async move {
                // It never finishes: the machine gives it up in time.
                let _ = dialer.dial_through(&name, &[], &through, ALPN).await;
            }));
        }
        let held = HeldHandshakes(held);
        for mut answered in answers {
            let waited = tokio::time::timeout(CHECK_TIMEOUT, answered.wait_for(|answered| *answered)).await;
            waited.map_err(|_| anyhow!("{} didn't answer a handshake's first packet", machine.name()))??;
        }
        Ok(held)
    }

    /// Dial `machine` through its home relay and be turned away: it has
    /// as many handshakes in progress from this stranger's address as it
    /// takes.
    pub async fn is_turned_away_by(&self, machine: &Machine) -> Result<()> {
        let what = format!("dials {} through its relay and is turned away", machine.name());
        let dialing = async {
            match self.dial(machine).await? {
                Err(DialError::Busy(_)) => Ok(()),
                Err(other) => bail!("{} didn't take the dial, but not for being busy: {other}", machine.name()),
                Ok(_) => bail!("{} took a handshake from {}", machine.name(), self.at),
            }
        };
        self.steps.record(&self.name, what, dialing).await
    }

    /// Dial `machine` through its home relay until it takes the
    /// handshake, whatever it then does with a key it doesn't know: once it
    /// has given up the handshakes held from this stranger's address (each
    /// within its handshake time), it has room for theirs again. Turned
    /// away as busy meanwhile, they dial again; any other answer fails.
    pub async fn gets_a_handshake_through_again(&self, machine: &Machine) -> Result<()> {
        let what = format!(
            "dials {} through its relay until it takes the handshake, once it has given up the ones held",
            machine.name()
        );
        let dialing = async {
            let deadline = tokio::time::Instant::now() + yori_net::quic::handshake_time() + CHECK_TIMEOUT;
            loop {
                match self.dial(machine).await? {
                    Ok(_) => return Ok(()),
                    Err(DialError::Busy(_)) if tokio::time::Instant::now() < deadline => {
                        tokio::time::sleep(DIAL_AGAIN).await;
                    }
                    Err(e) => bail!("{} didn't take a handshake from {}: {e}", machine.name(), self.at),
                }
            }
        };
        self.steps.record(&self.name, what, dialing).await
    }

    /// Dial `machine` through its home relay: what the dial came to.
    async fn dial(&self, machine: &Machine) -> Result<Result<yori_net::quic::Connection, DialError>> {
        let through = Through { relay: Arc::new(home_relay(machine).await?), key: machine.device_key()?.public() };
        Ok(self.dialer().dial_through(machine.name(), &[], &through, ALPN).await)
    }

    /// A dialer with this stranger's key, a place of its own at each
    /// relay, reached from this stranger's address, and every other socket
    /// bound there too.
    fn dialer(&self) -> Dialer {
        let at = self.at;
        let bind = Arc::new(move |_: SocketAddr| UdpSocket::bind((at, 0)));
        let own = yori_net::relay::OwnAddresses::Listed(self.addresses.clone());
        Dialer::new(self.key.clone(), Timers::default()).binding(bind).telling(own)
    }
}

/// `machine`'s home relay, as its daemon reads its `config.toml`.
async fn home_relay(machine: &Machine) -> Result<RelayAt> {
    let settings = machine.network_settings().await?;
    let Some(address) = settings.relay.address() else { bail!("{} has no home relay", machine.name()) };
    Ok(RelayAt { udp_patience: UDP_PATIENCE, ..RelayAt::of(address) })
}
