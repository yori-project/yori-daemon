//! What the tests of the relay path share: where a real relay is (the
//! relay program on loopback, started for the test with a certificate
//! made for it and known by its pin: `yori_test_relay`), and a relay that
//! is watched or made to misbehave, to show what a relay can and can't
//! do.

use futures_util::future::BoxFuture;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use yori_net::relay::{Checked, DialId, Event, Events, Link, NotDialed, Over, Reached, Relay, TakeOver};
use yori_net::{DeviceKey, PublicKey};
use yori_relay_client::RelayAt;
use yori_relay_protocol::handshake::check::Check;
use yori_test_relay::TestRelay;

/// How long anything here is waited for before the test fails.
pub const WAIT: Duration = Duration::from_secs(10);

/// Wait until `holds` does, looking every few milliseconds for at most
/// [`WAIT`]: for what a relay knows, which nothing here is told of.
/// The addresses a test's dialer tells when it is on loopback alone: none
/// (a file that is never written), its sockets bound on loopback, so
/// nothing of the machine's own interfaces goes into a test (a place
/// binds its sockets on every address of an interface with a default
/// route).
pub fn on_loopback() -> yori_net::relay::OwnAddresses {
    yori_net::relay::OwnAddresses::Listed("/nonexistent/yori-test-on-loopback".into())
}

pub async fn until(what: &str, holds: impl FnMut() -> bool) {
    until_within(what, WAIT, holds).await
}

/// [`until`], for what takes as long as `within`.
pub async fn until_within(what: &str, within: Duration, mut holds: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + within;
    while !holds() {
        assert!(tokio::time::Instant::now() < deadline, "{what}: not within {} s", within.as_secs());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// [`until`], for what is only known by waiting on it.
pub async fn until_it(what: &str, mut holds: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !holds().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}: not within {} s", WAIT.as_secs());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Where a test relay is, as this crate's machines are given it.
pub trait TestRelayExt {
    /// Where it is, for a machine that reaches it over UDP however busy
    /// the test machine is.
    fn at(&self) -> RelayAt;

    /// Where it is, for a machine whose network gives its UDP no time at
    /// all: reached over TCP, on the same port.
    fn at_over_tcp(&self) -> RelayAt;

    /// How many keys are listened for there now: a moment read, from a
    /// synchronous closure too.
    fn listening(&self) -> u64;
}

impl TestRelayExt for TestRelay {
    fn at(&self) -> RelayAt {
        RelayAt {
            host: self.udp_addr().ip().to_string(),
            port: self.udp_addr().port(),
            check: Check::Pinned(self.pin()),
            udp_patience: WAIT,
        }
    }

    fn at_over_tcp(&self) -> RelayAt {
        RelayAt { udp_patience: Duration::ZERO, ..self.at() }
    }

    fn listening(&self) -> u64 {
        self.counts_blocking().listening
    }
}

/// A relay as a test wants it: `inner`, watched, and misbehaving in the
/// ways [`Meddling`] is told to.
pub struct Meddled {
    inner: Arc<dyn Relay>,
    pub meddling: Arc<Meddling>,
}

/// What a meddled relay does to what passes, and what it saw.
pub struct Meddling {
    /// The biggest packet the machine gave it to send.
    pub biggest_sent: AtomicUsize,
    /// How many packets the relay brought the machine.
    heard: watch::Sender<usize>,
    /// When each of the machine's tries to connect to it was over.
    connects: watch::Sender<Vec<Instant>>,
    /// How many dials the machine has asked it for.
    asked: watch::Sender<usize>,
    /// Whether a dial asked for is passed on to the relay: while not, it
    /// waits here unanswered.
    pub dials: watch::Sender<bool>,
    /// Lose every connection the moment it listens.
    pub loses_listeners: AtomicBool,
    /// Whether the packets the relay passes reach the machine: while not,
    /// they are lost on the way.
    pub hears: AtomicBool,
    /// Change a byte of every packet sent.
    pub corrupts: AtomicBool,
    /// How many packets it still sends: the rest are dropped.
    pub sends: AtomicUsize,
    /// Dial this key whatever key is asked for.
    pub dials_instead: Mutex<Option<PublicKey>>,
    /// Where it says the next dials to arrive came from, each once.
    pub arrive_from: Mutex<VecDeque<SocketAddr>>,
    /// How it says its certificate is checked, in place of the relay's.
    pub checked: Mutex<Option<Checked>>,
    /// What the machine said through it, in order: the packets it sent
    /// and its leaving.
    pub said: Mutex<Vec<Said>>,
}

/// What a machine said through a meddled relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Sent(DialId),
    Leaving,
}

impl Meddled {
    /// `inner`, doing nothing to what passes until told to.
    pub fn new(inner: impl Relay + 'static) -> Meddled {
        let meddling = Meddling {
            biggest_sent: AtomicUsize::new(0),
            heard: watch::channel(0).0,
            connects: watch::channel(Vec::new()).0,
            asked: watch::channel(0).0,
            dials: watch::channel(true).0,
            loses_listeners: AtomicBool::new(false),
            hears: AtomicBool::new(true),
            corrupts: AtomicBool::new(false),
            sends: AtomicUsize::new(usize::MAX),
            dials_instead: Mutex::new(None),
            arrive_from: Mutex::default(),
            checked: Mutex::default(),
            said: Mutex::default(),
        };
        Meddled { inner: Arc::new(inner), meddling: Arc::new(meddling) }
    }
}

impl Meddling {
    /// Resolves once the relay has brought the machine a packet.
    pub async fn heard_a_packet(&self) {
        let mut heard = self.heard.subscribe();
        tokio::time::timeout(WAIT, heard.wait_for(|packets| *packets > 0)).await.expect("no packet came").unwrap();
    }
}

impl Meddling {
    /// Resolves once the machine has tried to connect `times` times, and
    /// each try is over: when each was.
    pub async fn connected_times(&self, times: usize) -> Vec<Instant> {
        let mut connects = self.connects.subscribe();
        let tried = tokio::time::timeout(WAIT, connects.wait_for(|tried| tried.len() >= times)).await;
        tried.expect("too few tries").unwrap().clone()
    }

    /// How many times the machine has tried to connect, so far.
    pub fn connects(&self) -> usize {
        self.connects.borrow().len()
    }

    /// Resolves once the machine has asked for a dial.
    pub async fn asked_for_a_dial(&self) {
        let mut asked = self.asked.subscribe();
        tokio::time::timeout(WAIT, asked.wait_for(|asked| *asked > 0)).await.expect("no dial was asked for").unwrap();
    }
}

impl Relay for Meddled {
    fn host(&self) -> &str {
        self.inner.host()
    }

    fn port(&self) -> u16 {
        self.inner.port()
    }

    fn checked(&self) -> Checked {
        self.meddling.checked.lock().unwrap().unwrap_or_else(|| self.inner.checked())
    }

    fn connect<'a>(
        &'a self,
        from: &'a yori_net::relay::Outgoing,
        key: &'a DeviceKey,
        networks: &'a yori_net::relay::SystemNetworks,
    ) -> BoxFuture<'a, Result<Reached, yori_net::relay::ConnectFailed>> {
        Box::pin(async move {
            let reached = self.inner.connect(from, key, networks).await;
            self.meddling.connects.send_modify(|tried| tried.push(Instant::now()));
            let Reached { link, events } = reached?;
            let meddling = self.meddling.clone();
            Ok(Reached {
                link: Arc::new(MeddledLink { inner: link, meddling: meddling.clone() }),
                events: Box::new(MeddledEvents { inner: events, meddling }),
            })
        })
    }
}

struct MeddledLink {
    inner: Arc<dyn Link>,
    meddling: Arc<Meddling>,
}

impl MeddledLink {
    /// Send `packet` by `send`, as the test meddles: counted, refused past
    /// the sends it allows, and corrupted while it corrupts.
    fn meddle(&self, dial: DialId, packet: &[u8], send: impl Fn(&dyn Link, DialId, &[u8]) -> bool) -> bool {
        self.meddling.said.lock().unwrap().push(Said::Sent(dial));
        self.meddling.biggest_sent.fetch_max(packet.len(), Ordering::Relaxed);
        let left = |sends: usize| sends.checked_sub(1);
        if self.meddling.sends.try_update(Ordering::Relaxed, Ordering::Relaxed, left).is_err() {
            return false;
        }
        if !self.meddling.corrupts.load(Ordering::Relaxed) {
            return send(&*self.inner, dial, packet);
        }
        let mut changed = packet.to_vec();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        send(&*self.inner, dial, &changed)
    }
}

impl Link for MeddledLink {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        self.inner.listen()
    }

    fn dial(&self, to: PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>> {
        let to = self.meddling.dials_instead.lock().unwrap().unwrap_or(to);
        self.meddling.asked.send_modify(|asked| *asked += 1);
        let mut passed_on = self.meddling.dials.subscribe();
        Box::pin(async move {
            passed_on.wait_for(|passed_on| *passed_on).await.expect("the test's relay is gone");
            self.inner.dial(to).await
        })
    }

    fn send(&self, dial: DialId, packet: &[u8]) -> bool {
        self.meddle(dial, packet, |inner, dial, packet| inner.send(dial, packet))
    }

    fn send_in_order(&self, dial: DialId, packet: &[u8]) -> bool {
        self.meddle(dial, packet, |inner, dial, packet| inner.send_in_order(dial, packet))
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

    fn kept_until(&self) -> tokio::time::Instant {
        self.inner.kept_until()
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        self.inner.relay_address()
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.inner.take_over()
    }

    fn take_over_from<'a>(&'a self, from: &'a yori_net::relay::Outgoing) -> BoxFuture<'a, Result<(), TakeOver>> {
        self.inner.take_over_from(from)
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        self.meddling.said.lock().unwrap().push(Said::Leaving);
        self.inner.leave()
    }
}

struct MeddledEvents {
    inner: Box<dyn Events>,
    meddling: Arc<Meddling>,
}

impl Events for MeddledEvents {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        if self.meddling.loses_listeners.load(Ordering::Relaxed) {
            return Poll::Ready(None);
        }
        loop {
            let event = match std::task::ready!(self.inner.poll_next(cx)) {
                Some(Event::Packet { .. }) if !self.meddling.hears.load(Ordering::Relaxed) => continue,
                Some(Event::Arrived { dial, address }) => {
                    let said = self.meddling.arrive_from.lock().unwrap().pop_front();
                    Some(Event::Arrived { dial, address: said.unwrap_or(address) })
                }
                Some(packet @ Event::Packet { .. }) => {
                    self.meddling.heard.send_modify(|packets| *packets += 1);
                    Some(packet)
                }
                other => other,
            };
            return Poll::Ready(event);
        }
    }
}
