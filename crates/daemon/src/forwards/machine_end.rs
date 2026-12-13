//! The machine's end of a forward connection: let in only for a key the
//! trust store makes an Owner of this machine, as `Exec` is, since a
//! forward reaches what a command run here reaches; every other key is
//! refused before a stream is read. Each stream it opens is taken to its
//! port on this machine's loopback and carried on a task of its own, so
//! nothing a terminal waits on waits on it, and ends with it. A change to
//! the trust store that leaves its key no owner closes it at once, saying
//! why.

use crate::access::Closing;
use crate::{Daemon, log};
use std::sync::Arc;
use tokio::task::JoinSet;
use yori_net::quic::forward::{Carried, Opening, carry};
use yori_net::quic::{Connection, Said};

/// What a key that isn't an Owner of this machine is told.
pub(crate) const ONLY_OWNERS: &str = "only an owner of this machine can open its ports";

impl Daemon {
    /// A forward connection that completed its handshake: let in by its
    /// key, then served until it ends or its key is an owner no more.
    pub(crate) async fn forward_arrived(self: Arc<Self>, conn: Connection, refusals: Arc<Said>) {
        let conn = Arc::new(conn);
        let peer = conn.peer();
        // Served before its key is looked up, so a change to the trust
        // store between the two still finds it.
        let _served = self.forwards.served().serving(conn.clone());
        if let Err(why) = self.owner_key(&peer) {
            refusals.note("forward", || {
                format!("yori: refused a forward connection from {}: {why}", peer.fingerprint().short())
            });
            return conn.refuse(&why);
        }
        let _listening = Closing::serving(&self);
        conn.let_forwards_in();
        let carried = serve_forwards(&conn).await;
        log!(
            self.config.log,
            "yori: a forward connection from {} ended after {} TCP connections, {} bytes in and {} out",
            peer.fingerprint().short(),
            carried.connections,
            carried.bytes.received,
            carried.bytes.sent
        );
    }

    /// Close each forward connection served whose key the trust store
    /// leaves no owner, saying why: called at every change to it, before
    /// the change is answered.
    pub(super) fn close_forwards_no_longer_owned(&self) {
        for conn in self.forwards.served().all() {
            if let Err(why) = self.owner_key(&conn.peer()) {
                conn.refuse(&why);
            }
        }
    }

    /// Whether `key` is an Owner of this machine now, or why not.
    fn owner_key(&self, key: &yori_net::PublicKey) -> Result<(), String> {
        match self.admit(key) {
            Ok(admission) if admission.grant.owns_machine() => Ok(()),
            Ok(_) => Err(ONLY_OWNERS.into()),
            Err(e) => Err(format!("{e:#}")),
        }
    }
}

/// Take each stream `conn`'s dialer opens to its port, until the
/// connection ends. Each TCP connection is carried on a task this owns:
/// every one ends as the connection does, and is counted.
async fn serve_forwards(conn: &Connection) -> CarriedAll {
    let mut carrying = JoinSet::new();
    let mut all = CarriedAll::default();
    loop {
        tokio::select! {
            opening = conn.accept_forward() => {
                let Ok(opening) = opening else { break };
                carrying.spawn(carried(opening));
            }
            Some(Ok(Some(one))) = carrying.join_next() => all.add(one),
        }
    }
    // The connection ended: so do the TCP connections it carried.
    while let Some(ended) = carrying.join_next().await {
        if let Ok(Some(one)) = ended {
            all.add(one);
        }
    }
    all
}

/// One stream taken to its port and carried: what it carried, if it was.
async fn carried(opening: Opening) -> Option<Carried> {
    let (tcp, stream) = opening.connect().await.ok()?;
    carry(tcp, stream).await.ok()
}

/// What a forward connection carried, all told, for the log: never an
/// address or a port.
#[derive(Default)]
struct CarriedAll {
    connections: u64,
    bytes: Carried,
}

impl CarriedAll {
    fn add(&mut self, one: Carried) {
        self.connections += 1;
        self.bytes.sent += one.sent;
        self.bytes.received += one.received;
    }
}
