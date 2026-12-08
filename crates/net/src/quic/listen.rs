//! Starting a listener (M8a for the relay beside it): its
//! UDP socket, its TLS and QUIC server settings, and the accept loop and
//! place at a relay that go with it.

use super::arriving::Arriving;
use super::{
    ALPN, ALPN_MOVABLE, ALPN_MOVE, ALPN_PAIR, ARRIVING, HANDSHAKES, Listener, Said, Timers, accept, canonical,
    transport, udp,
};
use crate::key::DeviceKey;
use crate::relay::SystemNetworks;
use crate::tls;
use anyhow::{Context as _, Result};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use tokio::sync::mpsc;

impl Listener {
    /// Listen on `addr` as the holder of `key`, refusals logged through
    /// `log`, hearing what the system says of its networks through
    /// `networks`, the process's own:
    /// without, its place at a relay looks every `direct_addresses_every`.
    pub fn bind(
        addr: SocketAddr,
        key: &DeviceKey,
        timers: Timers,
        log: Arc<dyn Fn(String) + Send + Sync>,
        networks: Option<SystemNetworks>,
    ) -> Result<Listener> {
        let socket = udp(addr).map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => anyhow::anyhow!("UDP port {} on {} is in use", addr.port(), addr.ip()),
            _ => anyhow::anyhow!("listening on {addr} failed: {e}"),
        })?;
        Listener::on(socket, key, timers, log, networks)
    }

    /// Listen on a socket given from outside (the harness, tests).
    pub fn on(
        socket: UdpSocket,
        key: &DeviceKey,
        timers: Timers,
        log: Arc<dyn Fn(String) + Send + Sync>,
        networks: Option<SystemNetworks>,
    ) -> Result<Listener> {
        let runtime = quinn::default_runtime().context("no async runtime")?;
        let udp = runtime.wrap_udp_socket(socket).context("starting the QUIC endpoint")?;
        Listener::on_udp(udp, key, timers, log, networks)
    }

    /// Tests: listen on a socket given whole (a test network's, whose
    /// addresses come and go).
    #[cfg(feature = "test-hooks")]
    pub fn on_socket(
        udp: Arc<dyn quinn::AsyncUdpSocket>,
        key: &DeviceKey,
        timers: Timers,
        log: Arc<dyn Fn(String) + Send + Sync>,
        networks: Option<SystemNetworks>,
    ) -> Result<Listener> {
        Listener::on_udp(udp, key, timers, log, networks)
    }

    fn on_udp(
        udp: Arc<dyn quinn::AsyncUdpSocket>,
        key: &DeviceKey,
        timers: Timers,
        log: Arc<dyn Fn(String) + Send + Sync>,
        networks: Option<SystemNetworks>,
    ) -> Result<Listener> {
        let tls = tls::server(key, &[ALPN_MOVABLE, ALPN, ALPN_PAIR, ALPN_MOVE]).context("setting up TLS")?;
        let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).context("setting up QUIC's TLS")?;
        let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        server.transport_config(Arc::new(transport(timers, true, None)?));
        // Nothing kept for a later connection to present.
        server.validation_token_config({
            let mut v = quinn::ValidationTokenConfig::default();
            v.sent(0);
            v
        });
        // Beyond what the accept loop counts, quinn itself holds no more.
        server.max_incoming(HANDSHAKES * 2);
        let said = Arc::new(Said::new(log));
        let serving = super::arriving::Serving { server, timers, networks };
        let (arrives, beside) = Arriving::on(udp, key, serving, said.clone())?;
        let endpoint = arrives.endpoint.clone();
        let local = canonical(endpoint.local_addr()?);
        let relay = arrives.at_relay(beside, key, &said);
        let (tx, arriving) = mpsc::channel(ARRIVING);
        let accepting = tokio::spawn(accept(arrives, tx, said));
        Ok(Listener { endpoint, local, arriving, accepting, relay })
    }
}
