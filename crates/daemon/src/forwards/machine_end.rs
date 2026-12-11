//! The machine's end of a forward connection: let in only for a key the
//! trust store makes an Owner of this machine, as `Exec` is, since a
//! forward reaches what a command run here reaches; every other key is
//! refused before a stream is read. Each stream it opens is taken to its
//! port on this machine's loopback and carried on a task of its own, so
//! nothing a terminal waits on waits on it. A change to the trust store
//! that leaves its key no owner closes it, saying why.

use crate::access::Closing;
use crate::{Daemon, log};
use std::sync::Arc;
use yori_net::quic::forward::{Carried, carry};
use yori_net::quic::{Connection, Said};

/// What a key that isn't an Owner of this machine is told.
pub(crate) const ONLY_OWNERS: &str = "only an owner of this machine can open its ports";

impl Daemon {
    /// A forward connection that completed its handshake: let in by its
    /// key, then served until it ends or its key is an owner no more.
    pub(crate) async fn forward_arrived(self: Arc<Self>, conn: Connection, refusals: Arc<Said>) {
        let peer = conn.peer();
        if let Err(why) = self.owner_key(&peer) {
            refusals.note("forward", || {
                format!("yori: refused a forward connection from {}: {why}", peer.fingerprint().short())
            });
            return conn.refuse(&why);
        }
        let _listening = Closing::serving(&self);
        conn.let_forwards_in();
        let carried = self.serve_forwards(&conn).await;
        log!(
            self.config.log,
            "yori: a forward connection from {} ended after {} TCP connections, {} bytes in and {} out",
            peer.fingerprint().short(),
            carried.connections,
            carried.bytes.received,
            carried.bytes.sent
        );
    }

    /// Whether `key` is an Owner of this machine now, or why not.
    fn owner_key(&self, key: &yori_net::PublicKey) -> Result<(), String> {
        match self.admit(key) {
            Ok(admission) if admission.grant.owns_machine() => Ok(()),
            Ok(_) => Err(ONLY_OWNERS.into()),
            Err(e) => Err(format!("{e:#}")),
        }
    }

    /// Take each stream `conn`'s dialer opens to its port, until the
    /// connection ends, or a change to the trust store leaves its key no
    /// owner, which closes it saying why.
    async fn serve_forwards(&self, conn: &Connection) -> CarriedAll {
        let mut trust = self.trust_changed.subscribe();
        let (counted, mut counts) = tokio::sync::mpsc::unbounded_channel();
        let mut all = CarriedAll::default();
        loop {
            tokio::select! {
                opening = conn.accept_forward() => {
                    let Ok(opening) = opening else { break };
                    let counted = counted.clone();
                    tokio::spawn(async move {
                        if let Ok((tcp, stream)) = opening.connect().await
                            && let Ok(carried) = carry(tcp, stream).await
                        {
                            let _ = counted.send(carried);
                        }
                    });
                }
                Ok(()) = trust.changed() => {
                    if let Err(why) = self.owner_key(&conn.peer()) {
                        conn.refuse(&why);
                        break;
                    }
                }
            }
            all.take(&mut counts);
        }
        // What is still carried ends with the connection.
        drop(counted);
        while let Some(one) = counts.recv().await {
            all.add(one);
        }
        all
    }
}

/// What a forward connection carried, all told, for the log: never an
/// address or a port.
#[derive(Default)]
struct CarriedAll {
    connections: u64,
    bytes: Carried,
}

impl CarriedAll {
    /// Count what the TCP connections that ended since carried.
    fn take(&mut self, ended: &mut tokio::sync::mpsc::UnboundedReceiver<Carried>) {
        while let Ok(one) = ended.try_recv() {
            self.add(one);
        }
    }

    fn add(&mut self, one: Carried) {
        self.connections += 1;
        self.bytes.sent += one.sent;
        self.bytes.received += one.received;
    }
}
