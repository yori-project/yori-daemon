//! The forwards a daemon holds, each listening here for one port of one
//! machine, the one forward connection each machine is reached on, and
//! the forward connections it serves as a machine.

use super::served::ServedForwards;
use super::to_machine::ToMachine;
use crate::TaskGuard;
use crate::state::SavedForward;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_net::PublicKey;

/// Where a forward is held: a machine, by its key, and its port.
pub(super) type At = (PublicKey, u16);

/// Every forward this daemon holds, and every forward connection it
/// serves.
pub(crate) struct Forwards {
    /// Where each listens here: this device's loopback.
    addresses: Vec<IpAddr>,
    held: Mutex<BTreeMap<At, Held>>,
    machines: Mutex<BTreeMap<PublicKey, Arc<ToMachine>>>,
    /// Those let go for a restart in place, until its exec fails.
    let_go: Mutex<Vec<SavedForward>>,
    /// Bumped at every change to what [`Forwards::held`] gives.
    changed: watch::Sender<u64>,
    served: ServedForwards,
}

/// One forward held: where it listens here, whether its port listened on
/// the machine when last tried, and what serves it, which ends with it.
pub(super) struct Held {
    pub(super) local: u16,
    pub(super) listening: Arc<Listening>,
    pub(super) _serving: TaskGuard,
}

/// What a forward's port on its machine did when a TCP connection last
/// tried it.
pub(super) struct Listening(AtomicBool);

impl Listening {
    pub(super) fn new() -> Arc<Listening> {
        Arc::new(Listening(AtomicBool::new(true)))
    }

    pub(super) fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Whether it did now: true if that changed it.
    pub(super) fn set(&self, listening: bool) -> bool {
        self.0.swap(listening, Ordering::SeqCst) != listening
    }
}

/// A forward as [`Forwards::held`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Holding {
    pub(super) key: PublicKey,
    pub(super) port: u16,
    pub(super) local: u16,
    pub(super) listening: bool,
}

impl Forwards {
    /// Holding none, each to listen at `addresses`.
    pub(crate) fn new(addresses: Vec<IpAddr>) -> Forwards {
        Forwards {
            addresses,
            held: Mutex::default(),
            machines: Mutex::default(),
            let_go: Mutex::default(),
            changed: watch::channel(0).0,
            served: ServedForwards::default(),
        }
    }

    pub(super) fn served(&self) -> &ServedForwards {
        &self.served
    }

    pub(super) fn addresses(&self) -> &[IpAddr] {
        &self.addresses
    }

    /// Every forward held, by machine and port.
    pub(super) fn held(&self) -> Vec<Holding> {
        let held = self.held.lock().unwrap();
        held.iter().map(|(at, h)| holding(at, h)).collect()
    }

    /// The forward held at `at`, if one is.
    pub(super) fn find(&self, at: At) -> Option<Holding> {
        self.held.lock().unwrap().get(&at).map(|h| holding(&at, h))
    }

    /// Hold `new` at `at`: it, held; or, where one is held there already
    /// (another request opened it meanwhile), that one as an error, and
    /// `new` is dropped (it stops listening).
    pub(super) fn hold(&self, at: At, new: Held) -> Result<Holding, Holding> {
        let mut held = self.held.lock().unwrap();
        if let Some(already) = held.get(&at) {
            return Err(holding(&at, already));
        }
        let now = holding(&at, &new);
        held.insert(at, new);
        self.changed.send_modify(|n| *n += 1);
        Ok(now)
    }

    /// Stop the forward at `at`: whether one was held. The last of a
    /// machine's closes its forward connection.
    pub(super) fn stop(&self, at: At) -> bool {
        let stopped = self.held.lock().unwrap().remove(&at);
        self.close_if_unused(at.0);
        if stopped.is_some() {
            self.changed.send_modify(|n| *n += 1);
        }
        stopped.is_some()
    }

    /// Close the forward connection to `key`'s machine unless a forward
    /// held needs it: one dialed to try a port that then isn't forwarded
    /// isn't kept.
    pub(super) fn close_if_unused(&self, key: PublicKey) {
        let held = self.held.lock().unwrap();
        if !held.keys().any(|(held_key, _)| *held_key == key) {
            self.machines.lock().unwrap().remove(&key);
        }
    }

    /// A forward's port listened, or not, as a TCP connection found.
    pub(super) fn found(&self, listening: &Listening, now: bool) {
        if listening.set(now) {
            self.changed.send_modify(|n| *n += 1);
        }
    }

    /// The forward connection `key`'s machine is reached on, shared by its
    /// forwards.
    pub(super) fn to_machine(&self, key: PublicKey) -> Arc<ToMachine> {
        self.machines.lock().unwrap().entry(key).or_insert_with(|| Arc::new(ToMachine::new())).clone()
    }

    pub(super) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Tell watchers that what forwards show may have changed (such as a
    /// machine's name).
    pub(super) fn notify_changed(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Every forward held, as a hand-over saves them.
    pub(crate) fn saved(&self) -> Vec<SavedForward> {
        let held = self.held();
        held.iter().map(|h| SavedForward { key: *h.key.as_bytes(), port: h.port, local: h.local }).collect()
    }

    /// Stop every forward and close every forward connection, for the
    /// next daemon to listen at their ports; kept for
    /// [`Forwards::taken_back`].
    pub(crate) fn let_go(&self) {
        *self.let_go.lock().unwrap() = self.saved();
        let stopped = std::mem::take(&mut *self.held.lock().unwrap());
        self.machines.lock().unwrap().clear();
        drop(stopped);
        self.changed.send_modify(|n| *n += 1);
    }

    /// The forwards let go for a restart in place whose exec failed, to
    /// hold again.
    pub(crate) fn taken_back(&self) -> Vec<SavedForward> {
        std::mem::take(&mut *self.let_go.lock().unwrap())
    }
}

fn holding(at: &At, held: &Held) -> Holding {
    Holding { key: at.0, port: at.1, local: held.local, listening: held.listening.get() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held_at(local: u16) -> Held {
        Held { local, listening: Listening::new(), _serving: TaskGuard::spawn(std::future::pending()) }
    }

    #[tokio::test]
    async fn a_forward_opened_meanwhile_by_another_request_is_the_one_held() {
        let forwards = Forwards::new(Vec::new());
        let at = (yori_net::DeviceKey::generate().unwrap().public(), 3000);
        let first = forwards.hold(at, held_at(3000)).unwrap();
        let Err(already) = forwards.hold(at, held_at(49152)) else { panic!("held twice") };
        assert_eq!(already, first);
        assert_eq!(forwards.held(), vec![first]);
    }
}
