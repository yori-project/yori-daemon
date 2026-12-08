//! A relay as a stranger stalling a handshake reaches it (S-084): reached and
//! dialed as it is, passing only the first packet the stranger sends on it. The
//! machine dialed counts a handshake started from the stranger's address and
//! hears no more of it until it gives it up. Its answer to that first packet,
//! which comes back, says it has counted it.

use futures_util::future::BoxFuture;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use tokio::sync::watch;
use yori_net::relay::{
    Checked, ConnectFailed, DialId, Event, Events, Link, NotDialed, Outgoing, Over, Reached, Relay, SystemNetworks,
    TakeOver,
};
use yori_net::{DeviceKey, PublicKey};
use yori_relay_client::RelayAt;

/// `inner`, passing only the first packet sent through it.
pub(super) struct FirstPacketOnly {
    inner: RelayAt,
    /// Set once a packet came back.
    answered: watch::Sender<bool>,
}

impl FirstPacketOnly {
    pub fn new(inner: RelayAt) -> FirstPacketOnly {
        FirstPacketOnly { inner, answered: watch::channel(false).0 }
    }

    /// What says when a packet came back.
    pub fn answered(&self) -> watch::Receiver<bool> {
        self.answered.subscribe()
    }
}

impl Relay for FirstPacketOnly {
    fn host(&self) -> &str {
        &self.inner.host
    }

    fn port(&self) -> u16 {
        self.inner.port
    }

    fn checked(&self) -> Checked {
        self.inner.checked()
    }

    fn connect<'a>(
        &'a self,
        from: &'a Outgoing,
        key: &'a DeviceKey,
        networks: &'a SystemNetworks,
    ) -> BoxFuture<'a, Result<Reached, ConnectFailed>> {
        Box::pin(async move {
            let Reached { link, events } = self.inner.connect(from, key, networks).await?;
            Ok(Reached {
                link: Arc::new(OnePacket { inner: link, sent: AtomicBool::new(false) }),
                events: Box::new(Answers { inner: events, answered: self.answered.clone() }),
            })
        })
    }
}

/// A connection to the relay that sends one packet, and drops the rest
/// as a network drops them.
struct OnePacket {
    inner: Arc<dyn Link>,
    sent: AtomicBool,
}

impl Link for OnePacket {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        self.inner.listen()
    }

    fn dial(&self, to: PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>> {
        self.inner.dial(to)
    }

    fn send(&self, dial: DialId, packet: &[u8]) -> bool {
        !self.sent.swap(true, Ordering::Relaxed) && self.inner.send(dial, packet)
    }

    fn send_in_order(&self, dial: DialId, packet: &[u8]) -> bool {
        !self.sent.swap(true, Ordering::Relaxed) && self.inner.send_in_order(dial, packet)
    }

    fn hang_up(&self, dial: DialId) {
        self.inner.hang_up(dial);
    }

    fn cut_from(&self, from: SocketAddr) -> bool {
        self.inner.cut_from(from)
    }

    fn public_address(&self) -> Option<SocketAddr> {
        self.inner.public_address()
    }

    fn over(&self) -> Over {
        self.inner.over()
    }

    fn local_address(&self) -> Option<SocketAddr> {
        self.inner.local_address()
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        self.inner.relay_address()
    }

    fn kept_until(&self) -> tokio::time::Instant {
        self.inner.kept_until()
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.inner.take_over()
    }

    fn take_over_from<'a>(&'a self, from: &'a Outgoing) -> BoxFuture<'a, Result<(), TakeOver>> {
        self.inner.take_over_from(from)
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        self.inner.leave()
    }
}

/// What the relay brings, noting when a packet came back.
struct Answers {
    inner: Box<dyn Events>,
    answered: watch::Sender<bool>,
}

impl Events for Answers {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let next = self.inner.poll_next(cx);
        if let Poll::Ready(Some(Event::Packet { .. })) = &next {
            self.answered.send_replace(true);
        }
        next
    }
}
