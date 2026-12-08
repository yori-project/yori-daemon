//! What this client tells this home's own daemon of the machine it
//! dials: a refusal's words, or that it reached it ([`Core::tell`]).

use super::{Core, Way, home_socket};
use crate::Error;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use yori_proto as proto;

/// The longest telling this home's daemon what another machine said may
/// take: it is kept for next time, so nothing here waits long on it.
pub(super) const TELL_WAIT: Duration = Duration::from_secs(2);

/// What is told to this home's daemon of a machine ([`Core::tell`]): a
/// refusal's words or a reach of its kind, and who waits on it.
pub(super) type Tell = (crate::reach::Told, Option<oneshot::Sender<()>>);

/// Tell this home's daemon what `tells` say of the machine with `key`,
/// one at a time and in order, each within [`TELL_WAIT`]: two on
/// connections of their own at once could land in either order, and a
/// reach after a refusal would forget it. Ends with the client.
async fn tell_in_order(core: std::sync::Weak<Core>, key: [u8; 32], mut tells: mpsc::UnboundedReceiver<Tell>) {
    while let Some((told, done)) = tells.recv().await {
        if let Some(core) = core.upgrade() {
            let _ = tokio::time::timeout(TELL_WAIT, core.tell_home(key, told)).await;
        }
        if let Some(done) = done {
            let _ = done.send(());
        }
    }
}

impl Core {
    /// Tell this home's own daemon what `told` says of the machine with
    /// `key`, on a connection of its own that ends here: never one that
    /// starts the daemon, nor one this client keeps ([`home_socket::tell_home_at`]).
    /// Notes whether it keeps when a machine was reached.
    async fn tell_home(&self, key: [u8; 32], told: crate::reach::Told) -> Result<(), Error> {
        let keeps = home_socket::tell_home_at(&self.daemon.socket(), &self.name, key, told).await?;
        self.home_keeps_seen.store(keeps, Ordering::Relaxed);
        Ok(())
    }

    /// Tell this home's own daemon, in the background, that the machine
    /// this client dials answered just now, so it keeps when it was last
    /// reached, across restarts, for every client of the home, saying the kind
    /// of reach it is (`kind`): only one that got in forgets a refusal. Said as
    /// it gets in (to any daemon, whose meaning is unchanged), and as it goes
    /// on answering or its connection ends only to a daemon that keeps it. Its
    /// daemon writes it at most once every [`proto::MACHINE_SEEN_EVERY`]
    /// seconds.
    pub(super) fn tell_reached(self: &Arc<Self>, kind: proto::ReachKind) {
        if kind != proto::ReachKind::GotIn && !self.home_keeps_seen.load(Ordering::Relaxed) {
            return;
        }
        self.tell(crate::reach::Told::Reached(kind), None);
    }

    /// Tell this home's daemon `told` of the machine this client dials,
    /// after everything told before it ([`tell_in_order`]); `done` is
    /// answered once it has been (or given up on).
    pub(super) fn tell(self: &Arc<Self>, told: crate::reach::Told, done: Option<oneshot::Sender<()>>) {
        let Way::Remote(remote) = &self.way else { return };
        let mut telling = self.telling.lock().unwrap();
        let sender = telling.get_or_insert_with(|| {
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(tell_in_order(Arc::downgrade(self), *remote.key.as_bytes(), rx));
            tx
        });
        let _ = sender.send((told, done));
    }
}
