//! One handshake on a socket of the relay path's, as the dialer: through
//! a relay's dial, or straight out of a place's UDP socket. The same TLS
//! between the two device keys as any dial: the key the other end proves
//! decides.

use super::answered::{Answered, Unanswered, answered};
use crate::key::DeviceKey;
use crate::tls::{self, Expect};
use quinn::AsyncUdpSocket;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::time::Instant;

/// How a handshake goes.
pub(super) struct Handshake<'a> {
    pub key: &'a DeviceKey,
    pub expect: Expect,
    /// The protocols it offers, the one it prefers first.
    pub alpns: &'a [&'a [u8]],
    pub transport: quinn::TransportConfig,
    /// Its endpoint's configuration.
    pub endpoint: quinn::EndpointConfig,
    /// When it is given up on.
    pub by: Instant,
}

/// A handshake with `to` on an endpoint of its own over `socket`: the
/// endpoint, which must live as long as the connection, and what the
/// other end proved.
pub(super) async fn dial_on(
    socket: Arc<dyn AsyncUdpSocket>,
    to: SocketAddr,
    how: Handshake<'_>,
) -> Result<(quinn::Endpoint, Answered), Unanswered> {
    let failed = |why: String| (None, why);
    let runtime = quinn::default_runtime().ok_or_else(|| failed("no async runtime".into()))?;
    let endpoint = quinn::Endpoint::new_with_abstract_socket(how.endpoint, None, socket, runtime)
        .map_err(|e| failed(e.to_string()))?;
    let (tls, seen) = tls::client(how.key, how.expect, how.alpns).map_err(|e| failed(format!("TLS: {e}")))?;
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).map_err(|e| failed(e.to_string()))?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(Arc::new(how.transport));
    let connecting = endpoint.connect_with(config, to, tls::SERVER_NAME).map_err(|e| failed(e.to_string()))?;
    let answered = answered(tokio::time::timeout_at(how.by, connecting).await, how.expect, &seen)?;
    Ok((endpoint, answered))
}
