//! A listener's accept loop: each attempt counted against the limits, and
//! each handshake within its time.

use super::alpn::{Alpn, alpn_of};
use super::arriving::{Accepting, Arriving, Controllers};
use super::majors;
use super::{
    Connection, HANDSHAKES, HANDSHAKES_PER_ADDRESS, RETRY_PAST, Remote, Said, Source, handshake_time, peer_key,
};
use crate::key::PublicKey;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// What a listener counts, for its limits.
#[derive(Default)]
pub(super) struct Counts {
    pub(super) handshakes: usize,
    pub(super) by_address: BTreeMap<Source, usize>,
    pub(super) connections: usize,
    pub(super) by_key: BTreeMap<PublicKey, usize>,
    /// Connections on `yori-pair`, counted apart.
    pub(super) pair_connections: usize,
    /// Connections on `yori-majors`, counted apart, and by address.
    pub(super) majors: usize,
    pub(super) majors_by_address: BTreeMap<Source, usize>,
    /// Connections on `yori-move` that haven't taken another's place.
    pub(super) moves: usize,
    pub(super) moves_by_key: BTreeMap<PublicKey, usize>,
    /// Connections on `yori-mic/1`, counted in their own small pool.
    pub(super) mic_connections: usize,
    pub(super) mic_by_key: BTreeMap<PublicKey, usize>,
}

/// What becomes of a connection attempt, by the limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arrival {
    /// Its handshake goes ahead, counted.
    Take,
    /// It must first prove its address.
    Retry,
    /// Too many handshakes are in progress.
    Busy,
    /// Too many are in progress from its address.
    FromThere,
}

impl Counts {
    /// An attempt from `from` (`validated`: its address is proved, or it
    /// can't be asked to prove it again): counted if it is taken.
    /// An address not proved yet is asked to prove it rather than
    /// refused, so Initials spoofed from someone's address can't hold its
    /// slots: they never answer the Retry.
    pub(super) fn arrive(&mut self, from: Source, validated: bool) -> Arrival {
        let here = self.by_address.get(&from).copied().unwrap_or(0);
        if !validated && (self.handshakes >= RETRY_PAST || here >= HANDSHAKES_PER_ADDRESS) {
            return Arrival::Retry;
        }
        if self.handshakes >= HANDSHAKES {
            return Arrival::Busy;
        }
        if here >= HANDSHAKES_PER_ADDRESS {
            return Arrival::FromThere;
        }
        self.handshakes += 1;
        *self.by_address.entry(from).or_insert(0) += 1;
        Arrival::Take
    }
}

/// A handshake in progress: counted until it is dropped.
struct Handshake {
    counts: Arc<Mutex<Counts>>,
    from: Remote,
}

impl Drop for Handshake {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap();
        c.handshakes -= 1;
        if let Some(n) = c.by_address.get_mut(&self.from.source()) {
            *n -= 1;
            if *n == 0 {
                c.by_address.remove(&self.from.source());
            }
        }
    }
}

/// Take what arrives, within the limits, and hand each connection that
/// completes its handshake to `tx`.
pub(super) async fn accept(arriving: Arriving, tx: mpsc::Sender<Connection>, said: Arc<Said>) {
    let counts = Arc::new(Mutex::new(Counts::default()));
    while let Some(incoming) = arriving.endpoint.accept().await {
        let came = arriving.came(&incoming);
        let from = came.remote().source();
        let arrival = counts.lock().unwrap().arrive(from, incoming.remote_address_validated() || !incoming.may_retry());
        match arrival {
            Arrival::Take => {}
            Arrival::Retry => {
                let _ = incoming.retry();
                continue;
            }
            Arrival::Busy | Arrival::FromThere => {
                incoming.refuse();
                let (kind, what) = refusal(arrival);
                said.note(kind, || format!("yori: refused a connection from {from}: {what}"));
                continue;
            }
        }
        let guard = Handshake { counts: counts.clone(), from: came.remote() };
        let (tx, said, counts) = (tx.clone(), said.clone(), counts.clone());
        let controllers = Controllers::default();
        let config = arriving.config_for(came, &controllers);
        let accepting = arriving.accepting(came, controllers);
        tokio::spawn(async move {
            let Some(conn) = handshake(incoming, config, guard, &said).await else { return };
            hand_over(conn, accepting, &counts, &tx, &said).await;
        });
    }
}

/// What a refusal by the limits is logged as: its kind, and why.
fn refusal(arrival: Arrival) -> (&'static str, String) {
    match arrival {
        Arrival::FromThere => {
            ("from", format!("{HANDSHAKES_PER_ADDRESS} handshakes from there are already in progress"))
        }
        _ => ("busy", format!("{HANDSHAKES} handshakes are in progress")),
    }
}

/// Hand a connection whose handshake completed to `tx`, if its key and
/// protocol are known and it has a place; otherwise close it, saying why
/// when it had no place.
async fn hand_over(
    conn: quinn::Connection,
    accepting: Accepting,
    counts: &Arc<Mutex<Counts>>,
    tx: &mpsc::Sender<Connection>,
    said: &Said,
) {
    let Some(peer) = peer_key(&conn) else { return conn.close(quinn::VarInt::from_u32(0), b"") };
    let Some(alpn) = alpn_of(&conn) else { return conn.close(quinn::VarInt::from_u32(0), b"") };
    let slot = accepting.place(counts, peer, alpn);
    if alpn == Alpn::Majors {
        // Answered here, holding its place meanwhile: it is for nobody.
        return match slot {
            Ok(_slot) => majors::answer(conn).await,
            Err(_) => conn.close(quinn::VarInt::from_u32(0), b""),
        };
    }
    let conn = accepting.connection(conn, peer, alpn);
    match slot {
        Ok(slot) => {
            let conn = conn.with_slot(slot);
            // A daemon that takes nothing more is closing: so is this.
            if let Err(mpsc::error::SendError(conn)) = tx.send(conn).await {
                conn.close();
            }
        }
        Err(turned) => {
            said.note("connections", || {
                format!("yori: refused {} from {}: {}", peer.fingerprint().short(), conn.remote(), turned.why())
            });
            turned.close(&conn);
        }
    }
}

/// Complete one handshake within [`handshake_time`].
async fn handshake(
    incoming: quinn::Incoming,
    config: Option<Arc<quinn::ServerConfig>>,
    counted: Handshake,
    said: &Said,
) -> Option<quinn::Connection> {
    let from = counted.from;
    let accepted = match config {
        Some(config) => incoming.accept_with(config),
        None => incoming.accept(),
    };
    let connecting = match accepted {
        Ok(c) => c,
        Err(_) => return None,
    };
    match tokio::time::timeout(handshake_time(), connecting).await {
        Ok(Ok(conn)) => Some(conn),
        Ok(Err(e)) => {
            said.note("handshake", || format!("yori: a handshake from {from} failed: {e}"));
            None
        }
        Err(_) => {
            said.note("slow", || {
                format!("yori: a handshake from {from} took longer than {} s", handshake_time().as_secs())
            });
            None
        }
    }
}
