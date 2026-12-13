//! A machine's end of the relay protocol: connect to a
//! relay, prove this home's device key, then listen for dials to that key
//! or dial others by theirs, and pass packets on the dials that open.
//! What is passed is opaque here as it is at the relay: the QUIC between
//! two device keys, which `crates/net` puts over this.
//!
//! A connection can be taken over from a new network ([`take_over`]): its
//! holders keep the same [`Connection`] and [`Events`], and what they send and
//! hear goes over the new transport connection from then on.

mod answering;
mod checked;
mod cut;
mod dialed;
mod dials;
mod events;
mod first;
mod net;
mod open;
mod probe;
mod prove;
mod take_over;
mod task;
mod tcp;
mod udp;

pub use dialed::Dialed;
pub use events::{Event, Events};
pub use open::{RelayAt, Transport, UDP_PATIENCE};
pub use probe::{ProbeResult, probe_rtt};
pub use take_over::NotTakenOver;

/// Tests only (the `by-hand` feature): a connection to a relay opened as
/// a machine opens it, over UDP or TCP, and proved by nothing yet, for
/// this crate's integration tests to see what opening came to.
#[cfg(feature = "by-hand")]
pub mod by_hand {
    pub use super::open::{Opened, Outward, open, open_to};
}

use answering::Answering;
use dials::AskedDial;
use open::Outward;
use open::race::Cached;

use prove::reach;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use task::{Incoming, Request};
use tokio::sync::{mpsc, oneshot};
use yori_net::relay::ConnectFailed;
use yori_net::{DeviceKey, PublicKey};
use yori_relay_protocol::frame::{DialId, DialRefused, ListenRefused, ToRelay};
use yori_relay_protocol::link::Sender;
use yori_relay_protocol::take_over::Secret;

/// What a connection keeps for its holder to read; past it packets are
/// dropped, as a network drops them.
const EVENTS: usize = 1024;

/// Connect to the relay at `at` and prove `key` to it. What comes back is
/// the connection, for as many holders as need it, and its events, for
/// one: dropping the events ends the connection.
pub async fn connect(at: &RelayAt, key: &DeviceKey) -> Result<(Connection, Events), ConnectFailed> {
    connect_from(at, key, Outward::Own, Cached::default()).await
}

/// [`connect`], with the connection's QUIC going out from `from`: on an
/// endpoint it is given, it shares that endpoint's UDP socket, and the
/// address the relay sees is that socket's. Over TCP, where the relay's UDP
/// gives no answer, nothing is shared. The relay's addresses are kept in `kept`
/// ([`Cached::on`]).
async fn connect_from(
    at: &RelayAt,
    key: &DeviceKey,
    from: Outward<'_>,
    kept: Cached,
) -> Result<(Connection, Events), ConnectFailed> {
    let (incoming, now) = reach(at, key, from, &kept).await.map_err(|failed| at.failed(failed.why))?;
    let again = Again { at: at.clone(), key: key.clone(), outgoing: Mutex::new(from.outgoing()), cached: kept };
    Ok(start(incoming, now, again))
}

/// A connection that reaches its relay through `now`, reading
/// `incoming`, and reaches it again as `again` says once it is taken
/// over.
fn start(incoming: Incoming, now: Now, again: Again) -> (Connection, Events) {
    let taking_over = tokio::sync::Mutex::new(());
    let shared = Arc::new(Shared {
        now: Mutex::new(now),
        dials_asked: AtomicU32::new(0),
        take_overs: AtomicU32::new(0),
        dials: Mutex::default(),
        again,
        taking_over,
        answering: Mutex::new(Answering::new(yori_proto::timers::get())),
        sent_first: tokio::sync::Notify::new(),
        cut: AtomicBool::new(false),
    });
    let (requests, asked) = mpsc::channel(1);
    let (events, queued) = mpsc::channel(EVENTS);
    let connection = Connection { requests, shared: shared.clone() };
    let task = tokio::spawn(task::run(incoming, asked, events, shared));
    (connection, Events { queued, task })
}

/// What a connection's holders share.
pub(crate) struct Shared {
    /// What reaches the relay now, which a take-over changes.
    now: Mutex<Now>,
    /// How many dials were asked for: the next one's `ask`.
    dials_asked: AtomicU32,
    /// How many take-overs were made: the next one's number, less one.
    take_overs: AtomicU32,
    /// What was asked and isn't answered, and the dials this end has.
    dials: Mutex<dials::Dials>,
    /// What a take-over reaches the relay again with.
    again: Again,
    /// Held while the connection is taken over: one at a time, each with
    /// the secret the last one was given. Whoever holds it tells the
    /// connection's reader how it went before letting go.
    taking_over: tokio::sync::Mutex<()>,
    /// What the connection has sent and heard, as the relay's answering
    /// goes.
    answering: Mutex<Answering>,
    /// Told when a holder sends the first thing since the relay was last
    /// heard, so the reader asks the relay in time.
    sent_first: tokio::sync::Notify,
    /// The transport connection read now was cut by this machine
    /// ([`Connection::cut_from`]): a take-over follows, and the reader
    /// waits for it as for one under way.
    pub(crate) cut: AtomicBool,
}

/// The transport connection that reaches the relay now.
pub(crate) struct Now {
    sender: Sender<ToRelay>,
    transport: Transport,
    /// Where the relay last said it sees this machine.
    address: SocketAddr,
    /// What a later connection takes this one's place over with.
    secret: Secret,
    /// How long the relay keeps the place once its holder went quiet, as its
    /// `Proved` said within the bounds a machine takes.
    keeps_place: std::time::Duration,
    /// The number of the take-over it was made by: 0 for none.
    number: u32,
    /// What ends it at once.
    cut: Option<cut::Cut>,
    /// Where the endpoint it went out from is bound, if it went out from
    /// one.
    from: Option<SocketAddr>,
}

impl Now {
    /// End it at once ([`cut::Cut`]).
    fn cut(&self) {
        if let Some(cut) = &self.cut {
            cut.now();
        }
    }
}

/// Where a connection reached its relay from, and as whom: what a
/// take-over reaches it again with.
struct Again {
    at: RelayAt,
    key: DeviceKey,
    /// The endpoint it went out on last, and its send rule, or none for
    /// one of its own: a take-over from another
    /// ([`Connection::take_over_from`]) leaves this one, so it is never
    /// kept past its use.
    outgoing: Mutex<Option<yori_net::relay::Outgoing>>,
    /// The relay's addresses as last looked up: what a take-over races, a fresh
    /// lookup joining as it answers.
    cached: Cached,
}

impl Shared {
    /// What sends to the relay now.
    pub(crate) fn sender(&self) -> Sender<ToRelay> {
        self.now.lock().unwrap().sender.clone()
    }

    /// What sends to the relay now, and the number of the take-over its
    /// transport connection was made by: read together, as a take-over
    /// changes both at once.
    pub(crate) fn sending(&self) -> (Sender<ToRelay>, u32) {
        let now = self.now.lock().unwrap();
        (now.sender.clone(), now.number)
    }

    /// This end is done with `dial`: it is let go of here and at the
    /// relay, whose other end is told.
    pub(crate) fn hang_up(&self, dial: DialId) {
        self.dials.lock().unwrap().ended(dial);
        self.sender().control(ToRelay::HangUp { dial });
    }

    /// The relay says it sees this machine at `address` now.
    pub(crate) fn seen_at(&self, address: SocketAddr) {
        self.now.lock().unwrap().address = address;
    }

    /// A holder sent something to the relay.
    pub(crate) fn holder_sent(&self) {
        if self.answering.lock().unwrap().sent(tokio::time::Instant::now()) {
            self.sent_first.notify_one();
        }
    }

    /// Until when the relay keeps the place once it last heard this
    /// machine: when it was last heard here, and the grace its `Proved`
    /// said (the place's deadline).
    pub(crate) fn kept_until(&self) -> tokio::time::Instant {
        let heard = self.answering.lock().unwrap().last_heard();
        heard + self.now.lock().unwrap().keeps_place
    }

    /// Whether a take-over is under way, or the place is being left.
    pub(crate) fn taking_over(&self) -> bool {
        self.taking_over.try_lock().is_err()
    }
}

/// A connection to a relay that proved this home's key.
#[derive(Clone)]
pub struct Connection {
    requests: mpsc::Sender<Request>,
    shared: Arc<Shared>,
}

/// Why a relay didn't do what it was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed<Why> {
    /// It said no, and why.
    Refused(Why),
    /// The connection to it is over.
    Gone,
}

impl<Why: std::fmt::Display> std::fmt::Display for Failed<Why> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Refused(why) => why.fmt(f),
            Failed::Gone => f.write_str("the connection to the relay is over"),
        }
    }
}

impl<Why: std::fmt::Debug + std::fmt::Display> std::error::Error for Failed<Why> {}

impl Connection {
    /// Until when the relay keeps the connection's place should this
    /// machine say nothing more: what a take-over has to be proved by.
    pub fn kept_until(&self) -> tokio::time::Instant {
        self.shared.kept_until()
    }

    /// The relay's address the transport connection that reaches it now
    /// goes to, as an address of its own family: over UDP the one its
    /// connection was proved to, over TCP its stream's other end.
    pub fn relay_address(&self) -> Option<SocketAddr> {
        let now = self.shared.now.lock().unwrap();
        let remote = now.sender.remote().or_else(|| now.cut.as_ref().and_then(cut::Cut::tcp_peer))?;
        // From a socket of both families an IPv4 relay is seen mapped.
        Some(SocketAddr::new(remote.ip().to_canonical(), remote.port()))
    }

    /// Whether it goes over UDP or TCP.
    pub fn transport(&self) -> Transport {
        self.shared.now.lock().unwrap().transport
    }

    /// Where the transport connection that reaches the relay now goes out
    /// from, over TCP: its socket's own address. `None` over UDP.
    pub fn local_address(&self) -> Option<SocketAddr> {
        self.shared.now.lock().unwrap().cut.as_ref().and_then(cut::Cut::tcp_local)
    }

    /// The room left, in bytes, for datagrams waiting to go out on the
    /// transport connection that reaches the relay now: over QUIC;
    /// `None` over TCP.
    pub fn datagram_room(&self) -> Option<usize> {
        match &self.shared.now.lock().unwrap().cut {
            Some(cut::Cut::Quic(connection)) => Some(connection.datagram_send_buffer_space()),
            _ => None,
        }
    }

    /// This machine's address as the relay sees it: the
    /// source of this connection's own packets, kept current while it
    /// lasts.
    pub fn public_address(&self) -> SocketAddr {
        self.shared.now.lock().unwrap().address
    }

    /// Receive the dials made to this key: each comes as
    /// [`Event::Arrived`]. Refused while another connection listens for
    /// the key.
    pub async fn listen(&self) -> Result<(), Failed<ListenRefused>> {
        let (answer, answered) = oneshot::channel();
        self.ask(Request::Listen(answer), answered).await
    }

    /// Reach whoever listens at this relay for the key `to`. Packets then
    /// pass on the dial that comes back, until [`Event::Ended`] names it.
    /// A dial given up before its answer was read (this future dropped)
    /// is taken back at the relay, or hung up if the relay had opened it.
    pub async fn dial(&self, to: PublicKey) -> Result<DialId, Failed<DialRefused>> {
        let ask = self.shared.dials_asked.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        let mut asked = AskedDial::new(&self.shared, ask, answered);
        self.requests.send(Request::Dial { ask, to, answer }).await.map_err(|_| Failed::Gone)?;
        asked.answer().await
    }

    async fn ask<Done, Why>(
        &self,
        request: Request,
        answered: oneshot::Receiver<Result<Done, Why>>,
    ) -> Result<Done, Failed<Why>> {
        self.requests.send(request).await.map_err(|_| Failed::Gone)?;
        answered.await.map_err(|_| Failed::Gone)?.map_err(Failed::Refused)
    }

    /// Send one packet on `dial`, without waiting. `false`: it was
    /// dropped (the connection is over, or more is queued than it keeps),
    /// as a network drops a packet.
    pub fn send(&self, dial: DialId, packet: &[u8]) -> bool {
        let sent = self.shared.now.lock().unwrap().sender.packet(dial, packet);
        self.shared.holder_sent();
        sent
    }

    /// Send one packet on `dial` on the stream, without waiting: never lost
    /// while the connection lasts, and read by the relay before a
    /// `Leaving` said after it. `false`: it was dropped (the connection is
    /// over, or more is queued than it keeps).
    pub fn send_on_stream(&self, dial: DialId, packet: &[u8]) -> bool {
        let sent = self.shared.now.lock().unwrap().sender.packet_on_stream(dial, packet);
        self.shared.holder_sent();
        sent
    }

    /// This end is done with `dial`: the other end is told.
    pub fn hang_up(&self, dial: DialId) {
        self.shared.hang_up(dial);
    }

    /// End the transport connection that reaches the relay now at once,
    /// if it went out from the endpoint bound at `from`: the network it
    /// went out on is gone, or no longer routes to the relay. Nothing more of
    /// it leaves (over TCP, but one reset). The connection goes on,
    /// waiting for a take-over from elsewhere for as long as the relay keeps
    /// its place. `false`: it went out from elsewhere, and goes on.
    pub fn cut_from(&self, from: SocketAddr) -> bool {
        let now = self.shared.now.lock().unwrap();
        if now.from != Some(from) {
            return false;
        }
        self.shared.cut.store(true, Ordering::Release);
        now.cut();
        true
    }

    /// This machine gives the connection's place at the relay up: the relay is
    /// told `Leaving` on the transport connection that holds the place, and
    /// forgets it at once; once it has read it the connection is over and its
    /// events end. A take-over under way is waited for first, never given up,
    /// so the place isn't left waiting with a transport connection this machine
    /// dropped; none starts after. While no transport connection holds
    /// the place (its own ended, and a take-over is awaited) nothing is
    /// said, and the relay keeps the place for its grace. Bounded: a
    /// take-over is waited for at most as long as one takes, and the rest
    /// at most `relay_leave_wait`. Its events must be read meanwhile, as
    /// always: a reader they hold up hears nothing.
    pub async fn leave(&self) {
        let one = tokio::time::timeout(take_over::most(&self.shared.again.at), self.shared.taking_over.lock()).await;
        let leaving = async {
            if self.requests.send(Request::Leave).await.is_ok() {
                self.requests.closed().await;
            }
        };
        tokio::time::timeout(yori_proto::timers::get().relay_leave_wait, leaving).await.unwrap_or(());
        drop(one);
    }
}

#[cfg(test)]
mod tests;
