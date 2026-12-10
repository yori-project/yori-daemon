//! Keeping one connection that came through a relay on the best path it
//! has, for as long
//! as it lasts: telling the other end this end's addresses and hearing
//! its ([`super::exchange`]), sending the pings [`Going`] decides on, and,
//! at the end that dialed, moving the connection to the path decided on
//! ([`super::moves`]): a new connection there takes its place.
//!
//! Nothing of this starts before the daemon lets the other end in (D27:
//! the daemon decides): the end that accepted the connection starts when
//! its daemon says so ([`crate::quic::Connection::go_direct`]: a trusted
//! key, on the client protocol, never a pairing), and the end that dialed
//! starts when it first hears the other end's addresses, which it tells
//! only then. A stranger who dials through the relay learns no address,
//! and makes nothing be pinged.

use super::beneath::Beneath;
use super::exchange::{self, Said, Telling, ToldSocket};
use super::going::Going;
use super::going::timing::Timing;
use super::moves::Mover;
use super::on_networks::OnNetworks;
use super::probe::{End, Exported};
use super::probed::dialable;
use super::prober::{Heard, Prober};
use crate::quic::Via;
use crate::quic::moving::handover::Redial;
use crate::quic::moving::session::Session;
use crate::quic::moving::sessions::Sessions;
use crate::relay::dialed::DialHeard;
use bytes::Bytes;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// How many proofs wait for the upkeep: more than a try brings back.
const HEARD: usize = 64;

/// What a connection holds of going direct, for as long as it is kept.
pub(crate) enum Placed {
    /// It can move (it came through the relay on the client protocol, or
    /// was dialed straight as one that can): the task that keeps it on its
    /// best path.
    Kept { _upkeep: Upkeeping },
    /// It takes another's place on another path: where that other is.
    Move(Arc<Sessions>),
}

/// The task keeping one connection on its best path, which ends when this
/// is dropped or the connection is over.
pub(crate) struct Upkeeping(tokio::task::JoinHandle<()>);

impl Drop for Upkeeping {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Keep `session`, whose packets go out on `beneath`, on its best path,
/// as `end` of it, once it may go direct; the end that dialed moves it
/// with `redial`. `None`: the other end takes no datagrams (it can't go
/// direct), or nothing could be exported to probe with.
pub(crate) fn keep(
    session: Arc<Session>,
    beneath: Arc<dyn Beneath>,
    end: End,
    redial: Option<Redial>,
) -> Option<Upkeeping> {
    let (prober, hearing) = prober_for(&session, end)?;
    let mover = redial.map(|redial| Mover::new(session.clone(), redial));
    let parts = Parts { session, beneath, prober, end, mover };
    Some(Upkeeping(tokio::spawn(run(parts, hearing))))
}

/// Keep `session`, which this end dialed straight first, as [`keep`] does, once
/// `placed` has reached the place at its relay that its probes go out of and
/// its moves go through: what moves it, with that place. `None`: as [`keep`].
pub(crate) fn keep_once_placed(
    session: Arc<Session>,
    placed: impl Future<Output = Redial> + Send + 'static,
) -> Option<Upkeeping> {
    let (prober, hearing) = prober_for(&session, End::Dialer)?;
    Some(Upkeeping(tokio::spawn(async move {
        let redial = tokio::select! {
            redial = placed => redial,
            _ = session.ended() => return,
        };
        let beneath: Arc<dyn Beneath> = redial.place.clone();
        let mover = Some(Mover::new(session.clone(), redial));
        run(Parts { session, beneath, prober, end: End::Dialer, mover }, hearing).await
    })))
}

/// What probes for `session` as `end` of it, and what it proves. `None`:
/// the other end of one through the relay takes no datagrams (it can't go
/// direct), or nothing could be exported to probe with. One dialed
/// straight first takes none on that first connection (a direct dial's
/// transport), and tells addresses once another carries it.
fn prober_for(session: &Session, end: End) -> Option<(Arc<Prober>, mpsc::Receiver<Heard>)> {
    let first = session.conn();
    if session.via() == Via::Relayed {
        first.max_datagram_size()?;
    }
    let exported = Exported::of(&first)?;
    let (heard, hearing) = mpsc::channel(HEARD);
    Some((Arc::new(Prober::new(exported, end, heard, yori_proto::timers::get().direct_quiet)), hearing))
}

/// What an upkeep is made of, before it starts.
struct Parts {
    session: Arc<Session>,
    beneath: Arc<dyn Beneath>,
    prober: Arc<Prober>,
    end: End,
    mover: Option<Mover>,
}

async fn run(parts: Parts, hearing: mpsc::Receiver<Heard>) {
    let first = tokio::select! {
        first = starts(&parts.session, parts.end) => first,
        _ = parts.session.ended() => None,
    };
    let Some(first) = first else { return };
    let watch = OnNetworks::of(&parts.beneath);
    let mut own = watch.told();
    let Ok(sockets) = own.wait_for(Option::is_some).await.map(|looked| looked.clone().unwrap_or_default()) else {
        return;
    };
    let mut upkeep = Upkeep::new(parts, watch, sockets, Instant::now());
    if let Some(said) = first {
        upkeep.said(&said, Instant::now());
    }
    upkeep.run(hearing, own).await
}

/// Once `dial` has ended; never, while there is none to watch.
async fn dial_ended(dial: &Option<DialHeard>) {
    match dial {
        Some(dial) => dial.ended().await,
        None => std::future::pending().await,
    }
}

/// Until going direct starts: the other end's first word, at the end that
/// waits for it. `None`: the session is over first. The end that dialed
/// one straight first starts at once: no word can come on that first
/// connection, and nothing it tells reaches the other end before a move
/// its daemon let in carries the session (D27).
async fn starts(session: &Session, end: End) -> Option<Option<Bytes>> {
    match end {
        End::Listener => session.admitted().await.then_some(None),
        End::Dialer if session.via() == Via::Direct => Some(None),
        End::Dialer => loop {
            let said = session.conn().read_datagram().await.ok()?;
            if matches!(Said::decode(session.major, &said), Some(Said::Addresses { .. })) {
                return Some(Some(said));
            }
        },
    }
}

struct Upkeep {
    session: Arc<Session>,
    beneath: Arc<dyn Beneath>,
    prober: Arc<Prober>,
    end: End,
    going: Going,
    telling: Telling,
    /// The newest of the other end's addresses heard, and its sockets
    /// then.
    theirs: exchange::NewestHeard,
    their_sockets: Vec<ToldSocket>,
    quiet: Duration,
    mover: Option<Mover>,
    on_networks: Arc<OnNetworks>,
    /// Pings to send once this end's addresses have been looked at again.
    waiting: Option<pinging::Waiting>,
}

impl Drop for Upkeep {
    fn drop(&mut self) {
        self.beneath.paths().unregister(&self.prober);
    }
}

impl Upkeep {
    fn new(parts: Parts, own: Arc<OnNetworks>, sockets: Vec<ToldSocket>, now: Instant) -> Upkeep {
        let Parts { session, beneath, prober, end, mover } = parts;
        let timing = Timing::of(yori_proto::timers::get());
        let telling = Telling::new(sockets, timing.probe_every, now);
        let relay = beneath.paths().relay();
        // It moves only once its upkeep runs: one that goes direct now is
        // on the connection it was dialed straight on.
        let going = match session.via() {
            Via::Direct => Going::on_first(timing, now, relay),
            Via::Relayed => Going::through(timing, now, relay),
        };
        let (theirs, quiet) = (exchange::NewestHeard::default(), timing.quiet);
        let (on_networks, waiting, their_sockets) = (own, None, Vec::new());
        let upkeep = Upkeep {
            session,
            beneath,
            prober,
            end,
            going,
            telling,
            theirs,
            their_sockets,
            quiet,
            mover,
            on_networks,
            waiting,
        };
        upkeep.prober.sockets(upkeep.telling.sockets(), Vec::new());
        upkeep.beneath.paths().register(&upkeep.prober);
        upkeep
    }

    /// Until the session is over.
    async fn run(mut self, mut hearing: mpsc::Receiver<Heard>, mut own: watch::Receiver<Option<Vec<ToldSocket>>>) {
        let mut changes = self.session.subscribe();
        let mut acted = self.on_networks.acted();
        // Which underlying connection is read, and whether it may still
        // bring a datagram: each that carries the session is read in turn.
        // Held while read, so no later connection can take its id.
        let (mut reading, mut readable): (Option<quinn::Connection>, bool) = (None, true);
        loop {
            let conn = changes.borrow_and_update().clone();
            if !is_read(&reading, &conn) {
                self.carries_anew(&mut reading, &conn);
                readable = true;
            }
            let dial = self.dial_to_watch();
            let wake = self.telling.next().map_or(self.going.next(), |send| send.min(self.going.next()));
            tokio::select! {
                said = conn.read_datagram(), if readable => match said {
                    Ok(said) => self.said(&said, Instant::now()),
                    Err(_) => readable = false,
                },
                _ = changes.changed() => {}
                Some(heard) = hearing.recv() => self.heard(heard, Instant::now()),
                changed = own.changed() => {
                    let Ok(()) = changed else { return };
                    let sockets = own.borrow_and_update().clone().unwrap_or_default();
                    let pings = self.own_changed(sockets, Instant::now());
                    self.act(&pings);
                    self.leave_a_dead_path(Instant::now());
                }
                Ok(()) = acted.changed() => self.leave_a_dead_path(Instant::now()),
                () = pinging::looked(&mut self.waiting) => self.ping_now(&mut own, Instant::now()),
                failed = Mover::moved(&mut self.mover) => self.moved(failed, Instant::now()),
                () = dial_ended(&dial) => self.dial_ended(dial),
                _ = tokio::time::sleep_until(wake.into()) => self.tick(Instant::now()),
                _ = self.session.ended() => return,
            }
        }
    }

    /// `conn` carries the session in place of the connection `reading`
    /// holds: it is held from now on, and what the other end hasn't said
    /// it has is told again on it.
    fn carries_anew(&mut self, reading: &mut Option<quinn::Connection>, conn: &quinn::Connection) {
        if reading.replace(conn.clone()).is_some() {
            let now = Instant::now();
            self.telling.carried_anew(now);
            let pings = self.going.first_left(now);
            self.act(&pings);
        }
    }

    /// The other end said `said`. Its latest sockets are the ones pinged,
    /// and a socket of this end's it newly has may be pinged from: a try
    /// goes from there soon.
    fn said(&mut self, said: &[u8], now: Instant) {
        match Said::decode(self.session.major, said) {
            Some(Said::Addresses { generation, sockets }) => {
                if self.theirs.newer(generation) {
                    let addresses = ToldSocket::addresses(&sockets);
                    self.their_sockets = sockets;
                    self.ids_changed();
                    self.session.told(addresses.iter().copied().filter(|a| dialable(*a)).collect());
                    let pings = self.going.told(&addresses, now);
                    self.act(&pings);
                }
                self.say(&Said::Have { generation });
            }
            Some(Said::Have { generation }) if self.telling.had(generation) => {
                let pings = self.going.acknowledged(now);
                self.act(&pings);
            }
            Some(Said::Have { .. }) | None => {}
        }
    }

    /// A proof `heard` came.
    fn heard(&mut self, heard: Heard, now: Instant) {
        let pings = self.going.heard(heard, now);
        self.act(&pings);
    }

    /// This end's addresses are `sockets` now: the pings that follows
    /// with, if they changed.
    fn own_changed(&mut self, sockets: Vec<ToldSocket>, now: Instant) -> Vec<SocketAddr> {
        if !self.telling.change(sockets, now) {
            return Vec::new();
        }
        self.ids_changed();
        self.going.own_changed(now)
    }

    fn tick(&mut self, now: Instant) {
        if let Some(said) = self.telling.tick(now) {
            self.say(&said);
        }
        self.leave_a_dead_path(now);
        let pings = self.going.tick(now);
        self.act(&pings);
    }

    /// Ping each of `pings` once this end's addresses have been looked at
    /// again, and, at the end that dialed, move to the path decided on.
    /// The probes of a direct path go by the ids it was found by, for as
    /// long as it is the path.
    fn act(&mut self, pings: &[SocketAddr]) {
        let ids_changed = match self.going.path() {
            Some(proof) => self.prober.goes_direct(&proof),
            None => self.prober.leaves_path(),
        };
        if ids_changed {
            self.beneath.paths().reindex(&self.prober);
        }
        if !pings.is_empty() {
            self.beneath.queue_pings(pings);
            let waiting = self
                .waiting
                .get_or_insert_with(|| pinging::Waiting { pings: Vec::new(), looked: self.on_networks.look_now() });
            waiting.pings.extend(pings);
        }
        // The first connection stays until it is left, whatever a try finds.
        let on_first = self.going.is_on_first();
        if let (Some(mover), false) = (&mut self.mover, on_first) {
            mover.steer(self.going.path());
        }
        if self.end == End::Listener {
            let quiet = self.session.via() == Via::Direct && self.going.path().is_none() && !on_first;
            self.session.path_is_quiet(quiet);
        }
    }

    /// Either end's sockets changed: so do the probes' ids.
    fn ids_changed(&self) {
        self.prober.sockets(self.telling.sockets(), self.their_sockets.clone());
        self.beneath.paths().reindex(&self.prober);
    }

    /// Lost like any datagram when it can't go.
    fn say(&self, said: &Said) {
        let _ = self.session.conn().send_datagram(said.encode(self.session.major));
    }
}

mod leaving;
mod pinging;

/// Whether `conn` is the connection `reading` holds.
fn is_read(reading: &Option<quinn::Connection>, conn: &quinn::Connection) -> bool {
    reading.as_ref().is_some_and(|read| read.stable_id() == conn.stable_id())
}
