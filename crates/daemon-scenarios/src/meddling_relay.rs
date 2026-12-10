//! A relay that meddles (S-081): what a compromised relay
//! could do to the packets it carries, done to a run's machines.
//!
//! The run's relay (`crate::Relay`) is the real one, which never
//! meddles, and what it carries is inside its TLS, where nothing outside
//! it can reach. So this is a second relay, the harness's own: the
//! relay's side of the relay protocol (over QUIC) built from
//! `yori-relay-protocol`'s pieces, on
//! loopback, with a certificate made for the run and known to the
//! machines made after it by its pin. Its control frames are honest: it
//! challenges each connection, takes only a proof that names it, lets
//! one connection listen for a key, and makes, opens and ends dials as a
//! relay does. What it does to packets is the scenario's to say, while
//! it runs ([`meddling::Meddling`]): pass them as they came, change
//! them, replay them, or inject packets and handshakes of its own.

mod meddling;
mod serve;
mod table;

use anyhow::{Context as _, Result, bail};
use meddling::Meddling;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serve::Shared;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;
use table::{Seen, Table};
use yori_relay_protocol::Pin;
use yori_relay_protocol::major::{SPOKEN, quic_names};
use yori_relay_protocol::proof::KnownAs;
use yori_scenario::{Machine, Steps, World, poll};

/// Who is recorded as acting, in the story.
const WHO: &str = "the meddling relay";

/// How long a machine's handshakes through it are waited for: each that
/// fails is given up after the handshake time and tried again after a
/// moment, a few seconds each on a run's timers.
const TRIES_WITHIN: Duration = Duration::from_secs(30);

/// A relay that meddles with what it carries. It stops when dropped.
pub struct MeddlingRelay {
    at: SocketAddr,
    pin: Pin,
    shared: Arc<Shared>,
    endpoint: quinn::Endpoint,
    task: tokio::task::JoinHandle<()>,
    steps: Arc<Steps>,
}

impl Drop for MeddlingRelay {
    fn drop(&mut self) {
        self.task.abort();
        self.endpoint.close(quinn::VarInt::from_u32(0), b"");
    }
}

/// A world's relay that meddles.
pub trait WithMeddlingRelay {
    /// A relay that meddles, honest until told otherwise: every machine
    /// made from now on has it as its home relay.
    fn meddling_relay(&mut self) -> impl Future<Output = Result<MeddlingRelay>> + Send;
}

impl WithMeddlingRelay for World {
    async fn meddling_relay(&mut self) -> Result<MeddlingRelay> {
        let steps = self.steps();
        let what = "starts on loopback, passing packets as they came for now".to_string();
        let relay = steps.record(WHO, what, start(steps.clone())).await?;
        self.machines_know_the_relay_as(relay.written());
        Ok(relay)
    }
}

async fn start(steps: Arc<Steps>) -> Result<MeddlingRelay> {
    let made = rcgen::generate_simple_self_signed(vec!["relay.invalid".to_string()])?;
    let certificate: CertificateDer<'static> = made.cert.der().clone();
    let pin = yori_relay_protocol::pin::of(&certificate)?;
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let endpoint = endpoint(certificate, key)?;
    let shared = Arc::new(Shared {
        table: std::sync::Mutex::new(Table::default()),
        known_as: KnownAs::Pin(pin.digest()),
        connections_made: AtomicU64::new(0),
    });
    let task = tokio::spawn(serve::accept(endpoint.clone(), shared.clone()));
    Ok(MeddlingRelay { at: endpoint.local_addr()?, pin, shared, endpoint, task, steps })
}

/// Its QUIC endpoint on loopback, at a port the OS picks: TLS 1.3 with
/// `certificate`, the names of every protocol major the relay protocol
/// crate speaks, newest first, as a relay of it lists them, and a relay's
/// transport.
fn endpoint(certificate: CertificateDer<'static>, key: PrivateKeyDer<'static>) -> Result<quinn::Endpoint> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)?;
    tls.alpn_protocols = quic_names(&SPOKEN);
    tls.max_early_data_size = 0;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).context("setting up QUIC's TLS")?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    server.transport_config(Arc::new(yori_relay_protocol::transport::transport(true)?));
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").context("a socket for the meddling relay")?;
    let runtime = quinn::default_runtime().context("no async runtime")?;
    quinn::Endpoint::new(quinn::EndpointConfig::default(), Some(server), socket, runtime)
        .context("starting the meddling relay's QUIC")
}

impl MeddlingRelay {
    /// It, as `network.relay` and a `y1:` address write it: its address
    /// and its pin.
    pub fn written(&self) -> String {
        format!("{}#{}", self.at, self.pin)
    }

    /// From now on it changes a byte of every packet it passes.
    pub async fn changes_packets(&self) -> Result<()> {
        self.meddles(Meddling::Changes, "changes a byte of every packet it passes, from now on").await
    }

    /// From now on it passes each packet and then the one before it
    /// again, and plays each dialer's packets to its listener on a dial
    /// of its own too, as someone replaying a recorded handshake would.
    pub async fn replays_packets(&self) -> Result<()> {
        let what = "replays, from now on: passes each packet, then the one before it again, and plays each \
                    dialer's packets to its listener on a dial of its own";
        self.meddles(Meddling::Replays, what).await
    }

    /// From now on it sends a packet of its own after each it passes, and
    /// it dials every machine that listens there itself, with forged
    /// handshakes.
    pub async fn injects_packets(&self) -> Result<()> {
        let what = "injects, from now on: a packet of its own after each it passes, and a dial of its own to \
                    every machine listening there, carrying handshakes it forged";
        self.meddles(Meddling::Injects, what).await
    }

    async fn meddles(&self, meddling: Meddling, what: &str) -> Result<()> {
        let meddles = async {
            let says = self.shared.table.lock().unwrap().meddle(meddling);
            serve::say(says);
            Ok(())
        };
        self.steps.record(WHO, what.to_string(), meddles).await
    }

    /// It changed `tries` more handshakes that `dialer` started, from
    /// now: `dialer` tried again, and was changed again.
    pub async fn changed_handshakes_from(&self, dialer: &Machine, tries: usize) -> Result<()> {
        let key = dialer.device_key()?.public();
        let changed = |seen: &Seen| seen.changed.get(&key).map_or(0, |started| started.len());
        let before = self.looking(changed);
        let what = format!("changed {tries} more handshakes {} started", dialer.name());
        let waiting = self.until(TRIES_WITHIN, move |seen| changed(seen) >= before + tries, "too few were changed");
        self.steps.record(WHO, what, waiting).await
    }

    /// It replayed packets, and played a dialer's packets to `listener`
    /// again on a dial of its own that `listener` took. (While the
    /// connection they started lasts, `listener` takes a handshake played
    /// again for that connection's own, and drops it.)
    pub async fn replayed_a_handshake_to(&self, listener: &Machine) -> Result<()> {
        let key = listener.device_key()?.public();
        let what =
            format!("replayed packets, and played a handshake to {} again on a dial of its own", listener.name());
        let played = move |seen: &Seen| seen.replayed > 0 && seen.played.get(&key).is_some_and(|n| *n > 0);
        let waiting = self.until(TRIES_WITHIN, played, "nothing was replayed, or played on a dial of its own");
        self.steps.record(WHO, what, waiting).await
    }

    /// It injected packets of its own between machines, and forged
    /// handshakes on a dial of its own that `listener` took.
    pub async fn injected_packets_into(&self, listener: &Machine) -> Result<()> {
        let key = listener.device_key()?.public();
        let what = format!("injected packets of its own, and forged handshakes on a dial {} took", listener.name());
        let injected = move |seen: &Seen| seen.injected > 0 && seen.forged.get(&key).is_some_and(|n| *n > 0);
        let waiting = self.until(TRIES_WITHIN, injected, "nothing was injected");
        self.steps.record(WHO, what, waiting).await
    }

    fn looking<T>(&self, at: impl FnOnce(&Seen) -> T) -> T {
        at(&self.shared.table.lock().unwrap().seen)
    }

    /// Wait until what it saw `holds`, or fail saying `otherwise`.
    async fn until(&self, within: Duration, holds: impl Fn(&Seen) -> bool, otherwise: &str) -> Result<()> {
        let held = || async { self.looking(&holds).then_some(()).ok_or(()) };
        if poll(within, held).await.is_err() {
            bail!("{otherwise} within {} s", within.as_secs());
        }
        Ok(())
    }
}
