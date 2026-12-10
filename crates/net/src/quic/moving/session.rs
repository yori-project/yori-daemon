//! A connection that came through a relay on the client protocol, as its
//! holder sees it: one connection, whichever underlying connection
//! carries it now.
//!
//! Each underlying connection keeps to one path for its life, with its
//! own handshake and connection ids. The end that dialed moves to a new
//! one once the other end has answered on it ([`Session::replace`]), and
//! keeps the old one open: the end that accepted switches when the end
//! that dialed says it carries on there, and then closes the old one
//! ([`Session::switch`]). Closing it at the end that dialed instead could
//! reach the other end before that word did, on a faster path, and end
//! the connection there. The session ends when the underlying connection
//! that carries it does, or when its stream breaks.

use super::super::{Slot, Via};
use super::frame::Token;
pub(in crate::quic) use held::{Held, Underlying};
use watching::{end_when_broken, let_go_once_closed, watch_over};

mod held;
#[cfg(feature = "test-hooks")]
mod hooks;
#[cfg(feature = "test-hooks")]
pub use hooks::SwitchHold;
mod to_direct;
mod watching;
use super::pump::Pump;
use crate::key::PublicKey;
use crate::relay::dialed::DialHeard;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::watch;
use yori_proto::major::Major;

/// The most addresses of the other end's told on.
const MOST_TOLD: usize = 8;

pub(crate) struct Session {
    pub token: Token,
    /// The key the other end proved, on every underlying connection.
    pub peer: PublicKey,
    /// The client protocol's major its stream began in, whichever
    /// connection carries it now: what its direct-path messages are said in.
    pub major: Major,
    current: Mutex<Underlying>,
    /// At the end that dialed: the underlying connections moved away
    /// from, until they close (the other end closes each as it switches
    /// away from it).
    leaving: Mutex<Vec<Underlying>>,
    /// At the end that dialed: the number of the last move begun.
    begun: AtomicU64,
    /// The number of the move whose underlying connection carries it now
    /// (0: the one it began on). Never the same for two of them, so it
    /// names one for the session's whole life, as quinn's `stable_id`
    /// can't once that one is gone: it is where the connection was in
    /// memory, which a later one may take.
    carrying: AtomicU64,
    /// What tests count of it, and where they hold it.
    #[cfg(feature = "test-hooks")]
    hooks: hooks::Hooks,
    /// At the end that accepted: the number of the last move switched to.
    switched: AtomicU64,
    /// At the end that accepted: one switch at a time.
    switching: tokio::sync::Mutex<()>,
    /// Told the underlying connection each time it changes.
    changes: watch::Sender<quinn::Connection>,
    /// What carries the one stream, once it is opened.
    pump: OnceLock<Pump>,
    ended: watch::Sender<Option<quinn::ConnectionError>>,
    /// The daemon let the other end in: it may go direct (the end that
    /// accepted it; the end that dialed goes when the other end does).
    admitted: watch::Sender<bool>,
    /// Where the other end may be dialed straight: where it was reached
    /// straight last, then those it told last that another machine
    /// anywhere could reach.
    told: watch::Sender<Vec<std::net::SocketAddr>>,
    reached: Mutex<Option<std::net::SocketAddr>>,
    heard_told: Mutex<Vec<std::net::SocketAddr>>,
    watching: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// At the end that accepted: its direct path has gone quiet past
    /// `direct_quiet`, so it waits for the end that dialed to come back
    /// through the relay.
    path_quiet: std::sync::atomic::AtomicBool,
    /// Told when that changes: its listener's sessions' word to the
    /// listener's keeper ([`Sessions::waiting_changes`]).
    tells_waiting: OnceLock<Arc<watch::Sender<u64>>>,
    /// At the end that dialed: a move from the relay to a direct path is
    /// under way (what its holder shows as "moving to
    /// direct"), from when its mover begins one until that move is over.
    moving_to_direct: watch::Sender<bool>,
}

impl std::fmt::Debug for Session {
    /// Never its token, which only its two ends know.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Session({:?}, move {})", self.via(), self.carrying())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.watching.lock().unwrap().iter().for_each(tokio::task::JoinHandle::abort);
    }
}

impl Session {
    pub(in crate::quic) fn new(token: Token, peer: PublicKey, major: Major, first: Underlying) -> Arc<Session> {
        let changes = watch::channel(first.conn.clone()).0;
        let (ended, admitted, told) = (watch::channel(None).0, watch::channel(false).0, watch::channel(Vec::new()).0);
        let session = Arc::new(Session {
            token,
            peer,
            major,
            current: Mutex::new(first),
            leaving: Mutex::default(),
            begun: AtomicU64::new(0),
            carrying: AtomicU64::new(0),
            #[cfg(feature = "test-hooks")]
            hooks: hooks::Hooks::default(),
            switched: AtomicU64::new(0),
            switching: tokio::sync::Mutex::new(()),
            changes,
            pump: OnceLock::new(),
            ended,
            admitted,
            told,
            reached: Mutex::default(),
            heard_told: Mutex::default(),
            watching: Mutex::default(),
            path_quiet: std::sync::atomic::AtomicBool::new(false),
            tells_waiting: OnceLock::new(),
            moving_to_direct: watch::channel(false).0,
        });
        let watcher = tokio::spawn(watch_over(Arc::downgrade(&session)));
        session.watching.lock().unwrap().push(watcher);
        session
    }

    /// The underlying connection now.
    pub(crate) fn conn(&self) -> quinn::Connection {
        self.current.lock().unwrap().conn.clone()
    }

    /// The dial beneath the underlying connection now, at the end that
    /// dialed it through a relay.
    pub(crate) fn dial(&self) -> Option<DialHeard> {
        match &self.current.lock().unwrap().held {
            Held::Dialed { dial, .. } => dial.clone(),
            Held::Accepted { .. } => None,
        }
    }

    /// Which way it goes now.
    pub(crate) fn via(&self) -> Via {
        self.current.lock().unwrap().via
    }

    /// The underlying connection now, and each time it changes.
    pub(crate) fn subscribe(&self) -> watch::Receiver<quinn::Connection> {
        self.changes.subscribe()
    }

    /// The number of the next move, at the end that dialed.
    pub(crate) fn next_move(&self) -> u64 {
        self.begun.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The number of the move whose underlying connection carries it now.
    pub(crate) fn carrying(&self) -> u64 {
        self.carrying.load(Ordering::Acquire)
    }

    /// The underlying connection now and the number of the move that made it, read as one.
    pub(crate) fn carried(&self) -> (quinn::Connection, u64) {
        let current = self.current.lock().unwrap();
        (current.conn.clone(), self.carrying())
    }

    /// `next`, made by move `number`, carries the session from now on, at
    /// the end that dialed it, which has heard the other end answer there.
    /// The one before is kept open until the other end closes it, and let
    /// go of then, with what it holds (its endpoint, and the socket that
    /// sends from where it was heard).
    pub(in crate::quic) fn replace(self: &Arc<Self>, next: Underlying, number: u64) {
        if next.via == Via::Direct {
            *self.reached.lock().unwrap() = Some(next.conn.remote_address());
            self.publish_told();
        }
        #[cfg(feature = "test-hooks")]
        if next.via == Via::Relayed {
            self.back_through_the_relay();
        }
        let old = self.swap(next, number);
        let left = old.conn.clone();
        self.leaving.lock().unwrap().push(old);
        let letting_go = tokio::spawn(let_go_once_closed(Arc::downgrade(self), left));
        self.watching.lock().unwrap().push(letting_go);
    }

    /// At the end that accepted it: move `number` of the end that dialed
    /// is the one it carries on in, so `next` carries the session from
    /// now on, holding the place among this end's connections the one
    /// before held; that one is closed. `None`: a later move was switched
    /// to already, or the session is over, and nothing changed.
    pub(in crate::quic) fn switch(&self, mut next: Underlying, number: u64) -> Option<()> {
        if self.ended_now().is_some() || self.switched.fetch_max(number, Ordering::AcqRel) >= number {
            return None;
        }
        let mut current = self.current.lock().unwrap();
        if let (Some(old), Some(new)) = (current.held.slot(), next.held.slot()) {
            *new = old.take().or(new.take());
        }
        let old = std::mem::replace(&mut *current, next);
        self.carrying.store(number, Ordering::Release);
        self.changes.send_replace(current.conn.clone());
        drop(current);
        old.conn.close(quinn::VarInt::from_u32(0), b"");
        Some(())
    }

    /// One switch at a time, at the end that accepted: held from before
    /// it stops reading the old stream until it reads the new one.
    pub(in crate::quic) async fn switching(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.switching.lock().await
    }

    /// Put `next`, made by move `number`, in the current one's place: the
    /// one it replaced.
    fn swap(&self, next: Underlying, number: u64) -> Underlying {
        let conn = next.conn.clone();
        let mut current = self.current.lock().unwrap();
        let old = std::mem::replace(&mut *current, next);
        self.carrying.store(number, Ordering::Release);
        drop(current);
        self.changes.send_replace(conn);
        old
    }

    /// The other end told these addresses of its own, which another
    /// machine anywhere could reach it at.
    pub(crate) fn told(&self, addresses: Vec<std::net::SocketAddr>) {
        *self.heard_told.lock().unwrap() = addresses;
        self.publish_told();
    }

    /// Where the other end may be dialed straight, as it changes: where it
    /// was reached straight (an address that proved to be its, whatever
    /// kind), then what it told; at most [`MOST_TOLD`].
    fn publish_told(&self) {
        let reached = *self.reached.lock().unwrap();
        let heard = self.heard_told.lock().unwrap();
        let mut all: Vec<std::net::SocketAddr> = reached.into_iter().collect();
        all.extend(heard.iter().filter(|address| Some(**address) != reached));
        all.truncate(MOST_TOLD);
        self.told.send_replace(all);
    }

    /// Where the other end may be dialed straight, and each change after.
    pub(crate) fn told_addresses(&self) -> watch::Receiver<Vec<std::net::SocketAddr>> {
        self.told.subscribe()
    }

    /// Its listener's sessions tell `tells` when it may have started or
    /// stopped waiting.
    pub(super) fn tells_waiting_to(&self, tells: Arc<watch::Sender<u64>>) {
        let _ = self.tells_waiting.set(tells);
    }

    /// At the end that accepted: whether its direct path has gone quiet
    /// past `direct_quiet`, as its upkeep finds it.
    pub(crate) fn path_is_quiet(&self, quiet: bool) {
        let was = self.path_quiet.swap(quiet, Ordering::AcqRel);
        if was != quiet
            && let Some(tells) = self.tells_waiting.get()
        {
            tells.send_modify(|changes| *changes += 1);
        }
    }

    /// At the end that accepted: whether it waits for the end that dialed
    /// to come back through the relay: relayed (it lasts its idle time
    /// once its dial ended), or direct on a path gone quiet.
    pub(super) fn waits(&self) -> bool {
        self.ended_now().is_none()
            && self.is_admitted()
            && (self.via() == Via::Relayed || self.path_quiet.load(Ordering::Acquire))
    }

    /// The daemon let the other end in.
    pub(crate) fn admit(&self) {
        self.admitted.send_replace(true);
    }

    pub(crate) fn is_admitted(&self) -> bool {
        *self.admitted.borrow()
    }

    /// Wait until the daemon lets the other end in. `false`: the session
    /// is gone first.
    pub(crate) async fn admitted(&self) -> bool {
        self.admitted.subscribe().wait_for(|admitted| *admitted).await.is_ok()
    }

    /// The listener's place among its connections, held while the
    /// underlying connection is the one it counted.
    pub(in crate::quic) fn hold_slot(&self, slot: Slot) {
        if let Some(held) = self.current.lock().unwrap().held.slot() {
            *held = Some(slot);
        }
    }

    /// The pump of its one stream, set as the stream is opened: a stream
    /// that breaks ends the session.
    pub(crate) fn carry(self: &Arc<Self>, pump: Pump) {
        let broken = pump.broken();
        if self.pump.set(pump).is_ok() {
            let watcher = tokio::spawn(end_when_broken(Arc::downgrade(self), broken));
            self.watching.lock().unwrap().push(watcher);
        }
    }

    pub(crate) fn pump(&self) -> Option<&Pump> {
        self.pump.get()
    }

    /// How it ended, once it has.
    pub(crate) fn ended_now(&self) -> Option<quinn::ConnectionError> {
        self.ended.borrow().clone()
    }

    /// Wait until it ends: how.
    pub(crate) async fn ended(&self) -> quinn::ConnectionError {
        let mut ended = self.ended.subscribe();
        match ended.wait_for(Option::is_some).await {
            Ok(why) => why.clone().expect("waited for it"),
            // The session is being dropped: as a close here.
            Err(_) => quinn::ConnectionError::LocallyClosed,
        }
    }

    /// Close every underlying connection it has, saying `reason` with
    /// `code`.
    pub(in crate::quic) fn close(&self, code: quinn::VarInt, reason: &[u8]) {
        let (current, leaving) = (self.current.lock().unwrap(), self.leaving.lock().unwrap());
        std::iter::once(&*current).chain(leaving.iter()).for_each(|underlying| underlying.conn.close(code, reason));
    }

    /// The endpoints of the underlying connections this end dialed, which
    /// their closes go out through.
    pub(in crate::quic) fn endpoints(&self) -> Vec<quinn::Endpoint> {
        let (current, leaving) = (self.current.lock().unwrap(), self.leaving.lock().unwrap());
        std::iter::once(&*current).chain(leaving.iter()).filter_map(|u| u.held.endpoint().cloned()).collect()
    }

    /// It is over as the other end said in `close`, closing a move of it: its
    /// holder reads the session ended so.
    pub(crate) fn end_as(&self, close: quinn::ApplicationClose) {
        self.end(quinn::ConnectionError::ApplicationClosed(close), 0, b"");
    }

    /// It is over, for `why`: its stream's pipe closes, and so does every
    /// underlying connection it has, saying `code` and `reason`.
    fn end(&self, why: quinn::ConnectionError, code: u32, reason: &[u8]) {
        self.ended.send_if_modified(|ended| ended.is_none() && ended.replace(why).is_none());
        if let Some(pump) = self.pump.get() {
            pump.stop();
        }
        let code = quinn::VarInt::from_u32(code);
        self.conn().close(code, reason);
        for left in self.leaving.lock().unwrap().drain(..) {
            left.conn.close(code, reason);
        }
    }
}
