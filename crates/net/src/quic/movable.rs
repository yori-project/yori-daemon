//! A connection dialed straight to a machine that has a relay, which both
//! ends agreed can move ([`ALPN_MOVABLE`](super::ALPN_MOVABLE)):
//! the first connection of a session, as one through the relay is, its
//! one stream carried by the session's pump from its first byte. Once the
//! dialer's place at the relay is reached, its upkeep keeps it on its best
//! path: when the path it was dialed on dies it moves back through the
//! relay, or resumes there, nothing typed lost or doubled.

use super::alpn::{OFFERED, OFFERED_MOVABLE, OFFERED_PAIR};
use super::answered::Answered;
use super::forward::Carries;
use super::moving::handover::{Redial, token_of};
use super::moving::session::{Held, Session, Underlying};
use super::{Alpn, Connection, Dialer, NotListening, Through, Told, Via, Watching, agreed_to_move};
use crate::relay::direct::resume::ResumeBackoff;
use crate::relay::direct::upkeep::{self, Placed};
use std::sync::Arc;

/// The connection a straight handshake gave, `answered`, on its own
/// `endpoint`, whose machine saying nothing listens there `listening`
/// hears. One both ends agreed can move is the first of a session, which
/// holds its endpoint from then on.
pub(super) fn dialed_straight(
    answered: Answered,
    endpoint: quinn::Endpoint,
    listening: NotListening,
    carries: Carries,
) -> Connection {
    let Answered { conn, peer, alpn } = answered;
    let started = match alpn {
        Alpn::Yori(major) if agreed_to_move(&conn) => token_of(&conn).map(|token| (token, major)),
        _ => None,
    };
    let (session, endpoint) = match started {
        Some((token, major)) => {
            let first = Underlying { conn: conn.clone(), via: Via::Direct, held: Held::dialed(endpoint, None) };
            (Some(Session::new(token, peer, major, first)), None)
        }
        None => (None, Some(endpoint)),
    };
    let told = Arc::new(Told { session, ..Told::new(carries.receive_window()) });
    // For as long as the connection is kept: its machine saying so
    // later is passed on, each time, to whoever holds it. It ends
    // nothing here: it proves nothing.
    let watching = tokio::spawn({
        let told = told.clone();
        async move {
            loop {
                listening.said().await;
                told.not_listening.notify_one();
            }
        }
    });
    Connection {
        inner: conn,
        peer,
        alpn,
        _slot: None,
        _endpoint: endpoint,
        told,
        _listening: Some(Watching(watching)),
        _probing: None,
        placed: None,
    }
}

impl Dialer {
    /// The ALPNs a dial for `alpn` offers: for legacy's name of the client
    /// protocol or of pairing, each of that protocol's names, newest major
    /// first, then `yori-majors`; any other name alone (a move's dial,
    /// which offers every name of moving, is its session's own:
    /// [`super::moving::handover`]). A test's dialer may offer others
    /// ([`Dialer::offering`]).
    pub(super) fn offers<'a>(&self, alpn: &'a &'a [u8]) -> &'a [&'a [u8]] {
        self.offering.unwrap_or(Dialer::offered_from(alpn, OFFERED))
    }

    /// [`Dialer::offers`] on a connection that can move (a dial through a
    /// relay's straight attempts): the names of one that can move
    /// ([`ALPN_MOVABLE`](super::ALPN_MOVABLE)) first.
    pub(super) fn offers_movable<'a>(&self, alpn: &'a &'a [u8]) -> &'a [&'a [u8]] {
        self.offering_movable.unwrap_or(Dialer::offered_from(alpn, OFFERED_MOVABLE))
    }

    /// `client`, the client protocol's names, for `alpn` if it is the
    /// client protocol's legacy name; pairing's names for pairing's; any
    /// other name alone.
    fn offered_from<'a>(alpn: &'a &'a [u8], client: &'a [&'a [u8]]) -> &'a [&'a [u8]] {
        match *alpn {
            super::ALPN => client,
            super::ALPN_PAIR => OFFERED_PAIR,
            _ => std::slice::from_ref(alpn),
        }
    }

    /// `conn`, as a dial through `through` gave it: one dialed straight
    /// that can move is kept on its best path once this dialer's place at
    /// the relay is reached; any other is as it was.
    pub(super) fn kept_moving(&self, mut conn: Connection, through: &Through) -> Connection {
        let Some(session) = conn.told.session().filter(|_| conn.placed.is_none()).cloned() else { return conn };
        let upkeep = upkeep::keep_once_placed(session, self.reach_place(through.clone()));
        conn.placed = upkeep.map(|upkeep| Box::new(Placed::Kept { _upkeep: upkeep }));
        conn
    }

    /// This dialer's place at `through`'s relay, reached now or as soon as
    /// it can be, tried again after the resume backoff (1 s doubling to
    /// 8 s) for as long as whoever waits for it does: what moves a
    /// session through it.
    fn reach_place(&self, through: Through) -> impl Future<Output = Redial> + Send + 'static {
        let (places, key, timers) = (self.places.clone(), self.key.clone(), self.timers);
        let (sockets, telling) = (self.place_sockets.clone(), self.telling.clone());
        async move {
            let mut backoff = ResumeBackoff::new(yori_proto::timers::get());
            loop {
                if let Ok(place) = places.places().at(&through.relay, &key, &sockets, &telling).await {
                    return Redial { key, timers, place, through };
                }
                tokio::time::sleep(backoff.failed()).await;
            }
        }
    }
}
