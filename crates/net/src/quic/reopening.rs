//! The congestion controller every connection has: quinn's own, wrapped
//! so that once the other end is heard again after an outage what waits
//! goes at once, and the task that sends a probe when it asks for one.

use super::{Path, Reopen, Told, Watching};
use quinn::congestion::ControllerFactory as _;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Builds each connection's congestion controller: quinn's default
/// (CUBIC), or the forward connection's ([`super::forward::congestion`]),
/// wrapped in [`Reopening`].
///
/// One for each connection an end accepts, with what its controllers ask
/// for a probe through ([`Asks`]): quinn builds a connection a new
/// controller whenever the other end's address changes (it keeps the old
/// one only for an IPv4 address whose port alone changed, and a daemon
/// listening on `[::]` sees none of those), and each must reach the task
/// that watches the connection ([`probes_when_asked`]).
#[derive(Default)]
pub(super) struct Reopens {
    pub(super) asks: Option<Asks>,
    /// What builds the controller each [`Reopening`] wraps.
    pub(super) inner: Arc<Inner>,
}

impl Reopens {
    /// A dialed forward connection's: the forward connection's controller
    /// from the first packet.
    pub(super) fn forward() -> Reopens {
        let inner = Inner::default();
        inner.choose(super::forward::congestion());
        Reopens { asks: None, inner: Arc::new(inner) }
    }
}

/// Which controller a connection's [`Reopening`] wraps: quinn's CUBIC
/// until another is chosen for it. An accepting end learns that a
/// connection is a forward connection only once its handshake names the
/// protocol, after quinn built its first controller, so the choice is
/// made then ([`Inner::choose`]) and the controller follows it at its next
/// event, before the handshake's first packet of data.
#[derive(Default)]
pub(super) struct Inner(OnceLock<Arc<dyn quinn::congestion::ControllerFactory + Send + Sync>>);

impl Inner {
    /// From now on, `factory` builds the controller: chosen once.
    pub(super) fn choose(&self, factory: Arc<dyn quinn::congestion::ControllerFactory + Send + Sync>) {
        let _ = self.0.set(factory);
    }

    fn build(&self, now: Instant, mtu: u16) -> Box<dyn quinn::congestion::Controller> {
        match self.0.get() {
            Some(chosen) => chosen.clone().build(now, mtu),
            None => Arc::new(quinn::congestion::CubicConfig::default()).build(now, mtu),
        }
    }

    fn is_chosen(&self) -> bool {
        self.0.get().is_some()
    }
}

/// How a connection's controllers, one after another as its path changes,
/// ask the task that watches it for a probe
/// ([`Reopen::only_acknowledged`], [`probes_when_asked`]).
pub(super) type Asks = Arc<tokio::sync::Notify>;

impl quinn::congestion::ControllerFactory for Reopens {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn quinn::congestion::Controller> {
        let inner = self.inner.build(now, current_mtu);
        let following = (!self.inner.is_chosen()).then(|| self.inner.clone());
        let reopen = Arc::new(Reopen::asking(now, self.asks.clone()));
        Box::new(Reopening { inner, reopen, following, mtu: current_mtu })
    }
}

thread_local! {
    /// This thread is reading a connection's counts ([`looking`]).
    pub(super) static LOOKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A connection's counts, read without its controller taking the window
/// they show for one quinn asks for to send ([`Reopening::window`]): no
/// probe is spent on a look, and nothing sent after it counts as needing
/// an acknowledgement for it.
pub(super) fn looking(conn: &quinn::Connection) -> quinn::ConnectionStats {
    let was = LOOKING.replace(true);
    let stats = conn.stats();
    LOOKING.set(was);
    stats
}

/// The frames quinn took from a connection's peer: in packets that
/// decrypted and weren't duplicates, so only what the peer itself sent.
pub(super) fn frames_in(stats: &quinn::ConnectionStats) -> u64 {
    let f = &stats.frame_rx;
    [
        f.acks,
        f.ack_frequency,
        f.crypto,
        f.connection_close,
        f.data_blocked,
        f.datagram,
        u64::from(f.handshake_done),
        f.immediate_ack,
        f.max_data,
        f.max_stream_data,
        f.max_streams_bidi,
        f.max_streams_uni,
        f.new_connection_id,
        f.new_token,
        f.path_challenge,
        f.path_response,
        f.ping,
        f.reset_stream,
        f.retire_connection_id,
        f.stream_data_blocked,
        f.streams_blocked_bidi,
        f.streams_blocked_uni,
        f.stop_sending,
        f.stream,
    ]
    .iter()
    .sum()
}

/// For as long as the connection is kept, send a packet the other end
/// must acknowledge, past the window, whenever a controller of it asks
/// for one ([`Reopen::only_acknowledged`]): the end that accepted has
/// nobody polling whether it hears the other ([`Hearing`](super::Hearing)). The probe goes
/// through whichever controller the connection has by then
/// ([`Path::probe`]). No timer of its own.
pub(super) fn probes_when_asked(conn: &quinn::Connection, told: &Arc<Told>, asks: Asks) -> Watching {
    let path = Path(conn.clone(), told.clone());
    Watching(tokio::spawn(async move {
        loop {
            asks.notified().await;
            path.probe();
        }
    }))
}

/// A congestion controller that, once told the other end is heard again
/// after an outage, lets [`REOPEN_BYTES`](super::REOPEN_BYTES) more go than its window would.
/// Everything sent into the outage is still counted in flight, filling the
/// window, and none of it is declared lost until something sent later is
/// acknowledged; quinn sends nothing past a full window except a loss probe,
/// whose timer backs off twofold with each one lost during the outage (and is
/// stretched by any round trip the outage's late acknowledgements measure). So
/// without this nothing more goes, keys and keepalives alike, for as long again
/// as the outage lasted or longer. The grant shrinks by each byte acked
/// and ends after [`REOPEN_FOR`](super::REOPEN_FOR). It is made by the end that polls
/// ([`Hearing`](super::Hearing), through [`Path::send_again`]), and by the controller
/// itself on the first acknowledgement after [`not_answering`](super::not_answering) without
/// one, when something in it waited for it or what was sent meanwhile is
/// found lost ([`Reopen::acknowledged`]).
/// While the other end isn't answering, a poll may also let one packet
/// past the window ([`Path::probe`]), and so does the accepting end of
/// itself when all it has to send is acknowledgements
/// ([`Reopen::only_acknowledged`]).
/// The grant is for quinn's CUBIC alone ([`Reopening::allowance`]); a probe
/// goes past any controller's window.
pub(super) struct Reopening {
    inner: Box<dyn quinn::congestion::Controller>,
    pub(super) reopen: Arc<Reopen>,
    /// While `inner` is quinn's CUBIC and another may still be chosen for
    /// the connection: where that choice is made ([`Inner::choose`]).
    following: Option<Arc<Inner>>,
    /// The packet size now, for a controller built in `inner`'s place.
    mtu: u16,
}

impl Reopening {
    /// Tests: whether the controller it wraps yields.
    #[cfg(feature = "test-hooks")]
    pub(super) fn yields(&self) -> bool {
        super::yielding::is_yielding(self.inner.clone_box())
    }

    /// What may go past `inner`'s window as granted ([`Reopen::bytes`]):
    /// nothing once `inner` is the controller chosen for the connection,
    /// the forward connection's. That one yields: after an outage a burst
    /// past its window would fill the path's bottleneck just as the
    /// terminals' keys go again, and typing comes first (gate M8f, Q4).
    /// Its probes still go: two datagrams, as quinn's own loss probe sends
    /// past the window when its backed-off timer fires, only sooner, so
    /// the forward goes on within a round trip of the heal rather than as
    /// long again as the outage lasted.
    fn allowance(&self) -> u64 {
        if self.following.is_some() { self.reopen.bytes() } else { 0 }
    }

    /// Once another controller is chosen for the connection, it takes
    /// `inner`'s place, starting afresh: only the handshake went before it.
    fn follow(&mut self, now: Instant) {
        let Some(following) = self.following.as_ref().filter(|inner| inner.is_chosen()) else { return };
        self.inner = following.build(now, self.mtu);
        self.following = None;
    }
}

impl quinn::congestion::Controller for Reopening {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        self.follow(now);
        self.reopen.left(now);
        let eliciting = self.reopen.asked_since(now);
        if !eliciting {
            self.reopen.only_acknowledged(now);
        }
        self.reopen.sent(now, eliciting);
        self.reopen.passing.store(0, Ordering::Relaxed);
        self.inner.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, app_limited: bool, rtt: &quinn_proto::RttEstimator) {
        self.follow(now);
        self.reopen.acked(now, bytes);
        // Not called while quinn validates a new path: then only what is
        // found lost can reopen ([`Reopen::lost`]).
        self.reopen.acknowledges(sent, rtt.conservative());
        self.inner.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(&mut self, now: Instant, in_flight: u64, app_limited: bool, largest: Option<u64>) {
        self.reopen.acknowledged(now);
        self.inner.on_end_acks(now, in_flight, app_limited, largest);
    }

    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, lost_bytes: u64) {
        self.inner.on_congestion_event(now, sent, persistent, lost_bytes);
        self.reopen.lost(now, persistent);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.mtu = new_mtu;
        self.inner.on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        // quinn asks to make a datagram the other end must acknowledge;
        // its counts are only looked at ([`looking`]).
        if !LOOKING.get() {
            self.reopen.asked();
            if self.reopen.passes(Instant::now()) {
                return u64::MAX;
            }
        }
        self.inner.window().saturating_add(self.allowance())
    }

    fn metrics(&self) -> quinn::congestion::ControllerMetrics {
        self.inner.metrics()
    }

    fn clone_box(&self) -> Box<dyn quinn::congestion::Controller> {
        let (following, mtu) = (self.following.clone(), self.mtu);
        Box::new(Reopening { inner: self.inner.clone_box(), reopen: self.reopen.clone(), following, mtu })
    }

    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}
