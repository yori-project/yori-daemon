//! The meddling relay's connections, over QUIC: each is challenged and
//! its proof checked as a relay checks one: by the key it
//! names, over this connection's challenge and TLS session, for this
//! relay as the machine knows it, by its pin, in the protocol major the
//! connection settled.
//! Then each frame it sends is acted on through the table, and one of a
//! kind it doesn't know answered `NotUnderstood`, as a relay does, until
//! it is over. It keeps no place once a connection is over, so it takes
//! no take-over.

use super::table::{ConnectionId, Say, Table};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinSet;
use yori_net::PublicKey;
use yori_relay_protocol::capabilities::Capabilities;
use yori_relay_protocol::frame::{FromRelay, Refused, ToRelay};
use yori_relay_protocol::handshake::quic::{self, Settled};
use yori_relay_protocol::link::{self, Link, Received};
use yori_relay_protocol::proof::Exported;
use yori_relay_protocol::proof::{self, Challenged, EXPORT_LABEL, EXPORTED, KnownAs};
use yori_relay_protocol::take_over;

/// How long a connection has to finish its handshake and prove a key.
const PROVED_WITHIN: Duration = Duration::from_secs(10);

/// What every connection's task shares.
pub(super) struct Shared {
    pub table: Mutex<Table>,
    /// How a proof must name this relay: by its pin.
    pub known_as: KnownAs,
    pub connections_made: AtomicU64,
}

/// Take connections until the endpoint closes. Their tasks end with this.
pub(super) async fn accept(endpoint: quinn::Endpoint, shared: Arc<Shared>) {
    let mut serving = JoinSet::new();
    loop {
        tokio::select! {
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { return };
                serving.spawn(serve(shared.clone(), incoming));
            }
            Some(_) = serving.join_next() => {}
        }
    }
}

/// Serve one connection, from its handshake to its end.
async fn serve(shared: Arc<Shared>, incoming: quinn::Incoming) {
    let address = incoming.remote_address();
    let admitted = tokio::time::timeout(PROVED_WITHIN, admit(incoming, &shared.known_as)).await;
    let Ok(Some((Link { sender, mut receiver }, key))) = admitted else { return };
    let Ok(secret) = take_over::Secret::new() else { return };
    let id: ConnectionId = shared.connections_made.fetch_add(1, Ordering::Relaxed);
    shared.table.lock().unwrap().add(id, key, sender.clone(), address);
    // It keeps no place: the least a machine takes, and a take-over within
    // it is refused.
    sender.control(FromRelay::Proved { address, secret, keeps_place: 0 });
    while let Ok(received) = receiver.next().await {
        let says = match received {
            // Passed in a datagram however it came, unlike a relay: what is
            // meddled with here is packets, never a listener's leave.
            Received::Packet(dial, packet, _) => shared.table.lock().unwrap().pass(id, dial, packet),
            Received::Control(ToRelay::Ping) => {
                vec![Say::Control(sender.clone(), FromRelay::Pong { address: sender.remote().unwrap_or(address) })]
            }
            // A proof again is what a machine never sends: it is hung up
            // on. One leaving is done.
            Received::Control(ToRelay::Prove { .. } | ToRelay::Leaving) => break,
            Received::Control(frame) => shared.table.lock().unwrap().hear(id, frame),
            Received::Unknown { kind, .. } => vec![Say::Control(sender.clone(), FromRelay::NotUnderstood { kind })],
        };
        say(says);
    }
    let gone = shared.table.lock().unwrap().remove(id);
    say(gone);
}

/// Finish the QUIC handshake and take the proof that answers its
/// challenge: the connection and the key it proved, or nothing.
async fn admit(incoming: quinn::Incoming, known_as: &KnownAs) -> Option<(Link<FromRelay, ToRelay>, PublicKey)> {
    let (link, exported) = handshake(incoming).await?;
    take_proof(link, &exported, known_as).await
}

/// Finish the QUIC handshake and open the connection's one stream: the
/// link over it, in the protocol major the handshake settled, and the TLS
/// session a proof is bound to. It speaks every major the machine may
/// settle, so no connection settles none in common.
async fn handshake(incoming: quinn::Incoming) -> Option<(Link<FromRelay, ToRelay>, Exported)> {
    let connection = incoming.accept().ok()?.await.ok()?;
    let Some(Settled::Major(major)) = quic::settled(&connection) else { return None };
    let (send, receive) = connection.open_bi().await.ok()?;
    let mut exported = [0u8; EXPORTED];
    connection.export_keying_material(&mut exported, EXPORT_LABEL, b"").ok()?;
    Some((link::over(receive, send, Some(connection), major), Exported::new(exported)))
}

/// Challenge the connection and take its proof, for its key, this
/// challenge and its session's `exported` bytes, of this relay as `known_as`; one that isn't
/// is told why and hung up on.
async fn take_proof(
    link: Link<FromRelay, ToRelay>,
    exported: &Exported,
    known_as: &KnownAs,
) -> Option<(Link<FromRelay, ToRelay>, PublicKey)> {
    let Link { sender, mut receiver } = link;
    let nonce = proof::challenge().ok()?;
    sender.control(FromRelay::Challenge { nonce, capabilities: Capabilities::default() });
    let Ok(Received::Control(ToRelay::Prove { key, relay, signature, takes_over, .. })) = receiver.next().await else {
        return None;
    };
    let challenged = Challenged { nonce: &nonce, relay: &relay, exported };
    let refused = match proof::proved(key, &signature, &challenged) {
        Some(_) if relay == *known_as && takes_over.is_some() => Refused::NotTakenOver,
        Some(key) if relay == *known_as => return Some((Link { sender, receiver }, PublicKey::from(key))),
        _ => Refused::NotProved,
    };
    sender.control(FromRelay::Refused(refused));
    // Its last word is written before it is hung up on.
    drop(sender);
    receiver.close().await;
    None
}

/// Send what the table said to send.
pub(super) fn say(says: Vec<Say>) {
    for say in says {
        match say {
            Say::Control(sender, frame) => sender.control(frame),
            Say::Packet(sender, dial, packet) => {
                // One that can't be queued is dropped, as a network drops it.
                sender.packet(dial, &packet);
            }
        }
    }
}
