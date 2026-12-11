//! The forward connections this machine serves, each by its dialer's
//! key, so a change to the trust store that leaves a key no owner closes
//! its forward connections at once, before the change is answered, as it
//! closes the key's other connections.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use yori_net::quic::Connection;

/// Every forward connection served, while it is.
#[derive(Default)]
pub(crate) struct ServedForwards {
    connections: Mutex<BTreeMap<u64, Arc<Connection>>>,
    next: AtomicU64,
}

/// One forward connection served: forgotten as this is dropped.
pub(super) struct Serving<'a> {
    served: &'a ServedForwards,
    id: u64,
}

impl ServedForwards {
    /// `connection`, served from now until the [`Serving`] is dropped.
    pub(super) fn serving(&self, connection: Arc<Connection>) -> Serving<'_> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.connections.lock().unwrap().insert(id, connection);
        Serving { served: self, id }
    }

    /// Every forward connection served now.
    pub(super) fn all(&self) -> Vec<Arc<Connection>> {
        self.connections.lock().unwrap().values().cloned().collect()
    }
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        self.served.connections.lock().unwrap().remove(&self.id);
    }
}
