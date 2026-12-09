//! A release's relay: `yori relay` of that release, in a process of its own
//! on loopback, keeping its own key in a scratch home. This build's machine
//! end reaches it by its pin.

use super::{Released, next_event};
use anyhow::{Context as _, Result, bail};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use yori_net::DeviceKey;
use yori_relay_client::{Connection, Event, Events, RelayAt, UDP_PATIENCE};
use yori_relay_protocol::frame::DialId;
use yori_relay_protocol::handshake::check::Check;
use yori_relay_protocol::pin::Pin;
use yori_scenario::{CHECK_TIMEOUT, PROCESS_TIMEOUT, World, poll};

/// Who is recorded as acting, in the story.
const WHO: &str = "the released relay";

/// What each end sends the other through it.
const PACKET: &[u8] = b"through a relay of another release";

/// A release's relay, running. It stops when dropped.
pub struct ReleasedRelay {
    at: RelayAt,
    _running: tokio::process::Child,
}

impl Released {
    /// This release's relay, started for `w`'s run.
    pub async fn relay(&self, w: &World) -> Result<ReleasedRelay> {
        let home = w.root().join("released-relay");
        let what = format!("starts `yori relay` of release {} on loopback", self.version());
        w.steps().record(WHO, what, self.starts_relay(&home)).await
    }

    async fn starts_relay(&self, home: &Path) -> Result<ReleasedRelay> {
        tokio::fs::create_dir_all(home).await?;
        let printed = self.yori_in(home).args(["relay", "--pin"]).output();
        let printed =
            tokio::time::timeout(PROCESS_TIMEOUT, printed).await.context("`yori relay --pin` didn't end")??;
        if !printed.status.success() {
            bail!("`yori relay --pin` failed: {}", String::from_utf8_lossy(&printed.stderr));
        }
        let pin = Pin::parse(String::from_utf8_lossy(&printed.stdout).trim())?;
        let at = SocketAddr::from((Ipv4Addr::LOCALHOST, free_port()?));
        let running = self
            .yori_in(home)
            .args(["relay", "--listen", &at.to_string()])
            .stdout(std::fs::File::create(home.join("relay.log"))?)
            .stderr(std::fs::File::create(home.join("relay.err"))?)
            .kill_on_drop(true)
            .spawn()
            .context("starting `yori relay`")?;
        let at = RelayAt {
            host: at.ip().to_string(),
            port: at.port(),
            check: Check::Pinned(pin),
            udp_patience: UDP_PATIENCE,
        };
        Ok(ReleasedRelay { at, _running: running })
    }
}

impl ReleasedRelay {
    /// Two machines of this build connect to it and prove their keys, one
    /// listens, the other dials it, and a packet passes each way.
    pub async fn passes_packets_between_machines_of_this_build(&self, w: &World) -> Result<()> {
        let what = "passes packets both ways between two machines of this build".to_string();
        w.steps().record(WHO, what, self.passes_packets()).await
    }

    async fn passes_packets(&self) -> Result<()> {
        let (listener_key, dialer_key) = (DeviceKey::generate()?, DeviceKey::generate()?);
        let (listener, mut heard) = self.connected(&listener_key).await?;
        listener.listen().await.map_err(|e| anyhow::anyhow!("listening was refused: {e}"))?;
        let (dialer, mut answered) = self.connected(&dialer_key).await?;
        let dial = dialer.dial(listener_key.public()).await.map_err(|e| anyhow::anyhow!("the dial failed: {e}"))?;
        let arrived = arrived(&mut heard).await?;
        if !dialer.send(dial, PACKET) || !listener.send(arrived, PACKET) {
            bail!("a packet couldn't be sent");
        }
        heard_the_packet(&mut heard).await?;
        heard_the_packet(&mut answered).await
    }

    /// A connection of `key`'s to it, proved, once it answers.
    async fn connected(&self, key: &DeviceKey) -> Result<(Connection, Events)> {
        let connecting = || async { yori_relay_client::connect(&self.at, key).await };
        poll(CHECK_TIMEOUT, connecting).await.map_err(|failed| anyhow::anyhow!("it wasn't reached: {failed}"))
    }
}

/// The dial that arrives next on `events`.
async fn arrived(events: &mut Events) -> Result<DialId> {
    match next_event(events).await? {
        Event::Arrived { dial, .. } => Ok(dial),
        other => bail!("the listener heard {other:?}, not the dial"),
    }
}

/// The next of `events` is [`PACKET`].
async fn heard_the_packet(events: &mut Events) -> Result<()> {
    match next_event(events).await? {
        Event::Packet { packet, .. } if packet.as_ref() == PACKET => Ok(()),
        other => bail!("heard {other:?}, not the packet"),
    }
}

/// A port free on loopback for UDP and TCP alike, as a relay listens on
/// both.
fn free_port() -> Result<u16> {
    for _ in 0..16 {
        let tcp = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = tcp.local_addr()?.port();
        if std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return Ok(port);
        }
    }
    bail!("no port on loopback was free for both UDP and TCP")
}
