//! A connection moving to another path: a new connection, with a fresh handshake between
//! the same two device keys, takes the old one's place and carries on its
//! stream where the old one left off.
//!
//! The end that dialed moves it ([`move_to`]): it dials the new path
//! (`yori-move/1`, then legacy's `yori-move`, expecting the other end's
//! key; each connection's frames in the major its name settled) and says on it which
//! connection it carries on, and which move this is ([`Frame::Resume`]).
//! The other end's daemon lets that connection in as it would any other,
//! by its key; only then is it heard ([`Connection::moves_in`]): its
//! session is found by the token both ends exported, and must be of the
//! same key and let go direct by the daemon. That end answers how many
//! bytes it has delivered ([`Frame::Resumed`]) and reads on on the old
//! connection meanwhile. Only once answered does the end that dialed
//! carry on on the new one, and say so, with how many bytes it delivered
//! ([`Frame::Moved`]); the other end then switches too, and closes the
//! old one. Each sends again from what the other said, and what comes
//! twice is passed over. Until the end that dialed hears the answer
//! nothing has changed: a move turned away, unanswered or on a path that
//! dies is given up, and the connection goes on where it was.

use super::super::alpn::OFFERED_MOVE;
use super::super::dial_on::{Handshake, dial_on};
use super::super::through::{relayed_transport, straight_transport};
use super::super::{Alpn, Connection, Slot, Through, Timers, Via, handshake_time};
use super::frame::{Frame, Framed, Token};
use super::pump::{Reader, Writer};
use super::session::{Held, Session, Underlying};
use super::sessions::Sessions;
use crate::key::DeviceKey;
use crate::relay::direct::prober::Proof;
use crate::relay::place::Place;
use crate::relay::stable::canonical;
use crate::tls::Expect;
use quinn::AsyncUdpSocket;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::time::Instant;
use yori_proto::major::Major;

/// The label a connection's token is exported under.
const TOKEN_LABEL: &[u8] = b"EXPORTER-yori-move";

/// The token of the session that starts on `conn`.
pub(crate) fn token_of(conn: &quinn::Connection) -> Option<Token> {
    let mut token = [0u8; 16];
    conn.export_keying_material(&mut token, TOKEN_LABEL, b"").ok()?;
    Some(Token(token))
}

/// Which path a connection goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// Straight to where a pong proved a path to, from the place's socket
    /// its ping left from and its pong landed on.
    Straight(Proof),
    /// Through the relay.
    Relay,
}

impl Way {
    /// Whether `session` goes this way now: straight to the same address,
    /// or through the relay.
    pub(crate) fn is_how(&self, session: &Session) -> bool {
        match (self, session.via()) {
            (Way::Straight(proof), Via::Direct) => canonical(session.conn().remote_address()) == proof.from,
            (Way::Relay, Via::Relayed) => true,
            (Way::Straight(_), Via::Relayed) | (Way::Relay, Via::Direct) => false,
        }
    }
}

/// What the end that dialed needs to dial a session's next connection.
pub(crate) struct Redial {
    pub key: DeviceKey,
    pub timers: Timers,
    /// The place at the relay the session came through: its probes go
    /// out of the place's sockets, a connection straight to the other end
    /// out of the one that proved its path, and one back through the
    /// relay on the place's connection there, whatever became of the last.
    pub place: Arc<Place>,
    /// The relay, and the other end's key there.
    pub through: Through,
}

impl Redial {
    /// A new connection by `way`, its handshake done, and the major its
    /// frames are in. One back through the relay waits for the place's
    /// connection there while it is made afresh, for a handshake's time at
    /// most.
    async fn connect(&self, way: Way) -> Result<(Underlying, Major), String> {
        let peer = self.through.key;
        let (socket, to, via, endpoint, dial): (Arc<dyn AsyncUdpSocket>, SocketAddr, Via, _, _) = match way {
            Way::Straight(proof) => {
                let to = proof.from;
                let straight = self.place.straight(proof, peer)?;
                let endpoint = straight.endpoint_config();
                (Arc::new(straight), to, Via::Direct, endpoint, None)
            }
            Way::Relay => {
                let dialing = tokio::time::timeout(handshake_time(), self.place.dial(peer)).await;
                let dial = dialing.map_err(|_| "the relay wasn't reached again in time".to_string())?;
                let dial = dial.map_err(|why| format!("{why:?}"))?;
                let (stable, heard) = (dial.stable(), dial.heard());
                (Arc::new(dial), stable, Via::Relayed, crate::quic::going_direct::endpoint_config(), Some(heard))
            }
        };
        let transport = match via {
            Via::Direct => straight_transport(self.timers),
            Via::Relayed => relayed_transport(self.timers, false, Default::default()),
        };
        let transport = transport.map_err(|e| format!("{e:#}"))?;
        let by = Instant::now() + handshake_time();
        let how = Handshake { key: &self.key, expect: Expect::Key(peer), alpns: OFFERED_MOVE, transport, endpoint, by };
        let (endpoint, answered) = dial_on(socket, to, how).await.map_err(|(_, why)| why)?;
        // A machine that shares no major of moving with this one: a later
        // release's, past every major this build speaks.
        let Alpn::Move(major) = answered.alpn else {
            answered.conn.close(quinn::VarInt::from_u32(0), b"");
            return Err("it shares no protocol major of moving with this machine".into());
        };
        Ok((Underlying { conn: answered.conn, via, held: Held::dialed(endpoint, dial) }, major))
    }
}

/// A move that didn't happen: the close the other end closed its new
/// connection with, if it did (what a resume and a move go by);
/// `None` for any other failure (no answer, a
/// handshake that failed, nothing to move).
#[derive(Clone, Debug, Default)]
pub(crate) struct Unmoved {
    pub closed_with: Option<quinn::ApplicationClose>,
}

/// Move `session`, which this end dialed, to `way`. `Err`: it didn't
/// move, and why; it goes on where it was. Cancel-safe: dropped before
/// the other end answered, nothing has changed; once it answered, the
/// switch is made to its end in a task of its own ([`switch`]).
pub(crate) async fn move_to(session: &Arc<Session>, redial: &Redial, way: Way) -> Result<(), Unmoved> {
    session.pump().ok_or_else(Unmoved::default)?;
    let (next, major) = redial.connect(way).await.map_err(|_| Unmoved::default())?;
    let number = session.next_move();
    let answered = match resumed(&next.conn, major, session.token, number).await {
        Ok(answered) => answered,
        Err(_) => {
            let closed_with = match next.conn.close_reason() {
                Some(quinn::ConnectionError::ApplicationClosed(close)) => Some(close),
                _ => None,
            };
            next.conn.close(quinn::VarInt::from_u32(0), b"");
            return Err(Unmoved { closed_with });
        }
    };
    let switching = tokio::spawn(switch(session.clone(), next, number, answered));
    switching.await.unwrap_or_else(|_| Err(Unmoved::default()))
}

/// Carry `session` on on `next`, move `number`, as the other end
/// `answered`: whatever becomes of what awaits it (a resume's deadline,
/// a mover dropped), so its pump never stays stopped, nor its session
/// carried by a connection it never said it carries on on.
async fn switch(session: Arc<Session>, next: Underlying, number: u64, answered: Answered) -> Result<(), Unmoved> {
    let Answered { mut send, recv, delivered: theirs } = answered;
    let pump = session.pump().ok_or_else(Unmoved::default)?;
    let ours = pump.stop_reading().await.ok_or_else(Unmoved::default)?;
    session.replace(next, number);
    #[cfg(feature = "test-hooks")]
    session.switching_held().await;
    // Lost with a path that dies now: the next move resends from there.
    let _ = send.write(Frame::Moved { delivered: ours }).await;
    pump.go_on(boxed_writer(send), boxed_reader(recv), theirs);
    Ok(())
}

/// The other end's answer to a move: the stream the session carries on
/// on, and how many bytes of this end's it has delivered.
struct Answered {
    send: Framed<quinn::SendStream>,
    recv: Framed<quinn::RecvStream>,
    delivered: u64,
}

/// Say on `next`, whose frames are in `major`, which session it may carry
/// on, as move `number`: its stream, and how many bytes the other end has
/// delivered.
async fn resumed(next: &quinn::Connection, major: Major, token: Token, number: u64) -> Result<Answered, String> {
    let saying = async {
        let (send, recv) = next.open_bi().await.map_err(|e| e.to_string())?;
        let (mut send, mut recv) = (Framed::new(send, major), Framed::new(recv, major));
        send.write(Frame::Resume { token, number }).await.map_err(|e| e.to_string())?;
        match recv.read().await {
            Ok(Some(Frame::Resumed { delivered })) => Ok(Answered { send, recv, delivered }),
            Ok(other) => Err(format!("it answered {other:?}")),
            Err(e) => Err(e.to_string()),
        }
    };
    tokio::time::timeout(handshake_time(), saying).await.map_err(|_| "it didn't answer".to_string())?
}

impl Connection {
    /// This connection, on `yori-move`, which the daemon let in by its
    /// key, takes the place of the connection whose stream it carries on
    /// once the other end says it carries on here. `Err`: it carries on none,
    /// and it is closed, saying why: "no such session" (code 5) when there is
    /// none it may carry on (over, of another key, or not let go direct), so
    /// the other end ends it too; turned away for now (code 2) for anything
    /// that a later move may get past (it came late, said nothing in time, or
    /// the stream it carries on isn't open yet, or a later move carries it on),
    /// so the other end goes on where it was. Only the daemon's admission
    /// refuses a move (code 1), before this.
    pub async fn moves_in(mut self) -> Result<(), String> {
        let moved = self.take_place().await;
        match &moved {
            Ok(()) => Ok(()),
            Err(NotMovedIn::NoSuchSession(why)) => {
                self.close_with(super::super::ended::NO_SUCH_SESSION, why);
                Err(why.clone())
            }
            Err(NotMovedIn::NotNow(why)) => {
                self.turn_away(why);
                Err(why.clone())
            }
        }
    }

    async fn take_place(&mut self) -> Result<(), NotMovedIn> {
        let Resuming { session, number, mut send, mut recv } = self.resuming().await?;
        let pump = session.pump().ok_or_else(|| NotMovedIn::not_now("its stream isn't open yet"))?;
        let delivered = Frame::Resumed { delivered: pump.delivered() };
        send.write(delivered).await.map_err(|e| NotMovedIn::NotNow(e.to_string()))?;
        let moved = tokio::select! {
            moved = recv.read() => moved,
            _ = session.ended() => return Err(NotMovedIn::no_such_session("the connection it carries on is over")),
        };
        let Ok(Some(Frame::Moved { delivered })) = moved else {
            return Err(NotMovedIn::not_now("it didn't carry on here"));
        };
        let _switching = session.switching().await;
        session.switch(self.underlying(), number).ok_or_else(|| NotMovedIn::not_now("a later move carries it on"))?;
        pump.go_on(boxed_writer(send), boxed_reader(recv), delivered);
        Ok(())
    }

    /// The stream this connection opened, and the session it says it
    /// carries on: one of this connection's key, which its daemon let go
    /// direct, and which lasts. One its token names no such session of is
    /// "no such session".
    async fn resuming(&self) -> Result<Resuming, NotMovedIn> {
        let sessions = self
            .sessions()
            .ok_or_else(|| NotMovedIn::not_now("it came from nowhere a connection that may move here was found at"))?;
        let accepted = tokio::time::timeout(handshake_time(), self.inner.accept_bi()).await;
        let opened = accepted.map_err(|_| NotMovedIn::not_now("it opened no stream"))?;
        let (send, recv) = opened.map_err(|e| NotMovedIn::NotNow(e.to_string()))?;
        let Some(major) = self.alpn.major() else { return Err(NotMovedIn::not_now("it agreed on no major")) };
        let (send, mut recv) = (Framed::new(send, major), Framed::new(recv, major));
        let said = tokio::time::timeout(handshake_time(), recv.read()).await;
        let Ok(Ok(Some(Frame::Resume { token, number }))) = said else {
            return Err(NotMovedIn::not_now("it said no connection"));
        };
        let live = |session: &Arc<Session>| {
            session.peer == self.peer && session.is_admitted() && session.ended_now().is_none()
        };
        let session = sessions.find(token).filter(live);
        let session =
            session.ok_or_else(|| NotMovedIn::NoSuchSession("it carries on no connection of this key's".into()))?;
        Ok(Resuming { session, number, send, recv })
    }

    /// What this connection is to a session it carries: its place among
    /// the listener's connections and its probing go with it.
    fn underlying(&mut self) -> Underlying {
        let via = if self.told.relayed.is_some() { Via::Relayed } else { Via::Direct };
        let held = Held::accepted(self._slot.take(), self._probing.take());
        Underlying { conn: self.inner.clone(), via, held }
    }

    /// This connection, holding `slot`: a session holds it with the
    /// underlying connection that carries it now.
    pub(in super::super) fn with_slot(mut self, slot: Slot) -> Connection {
        match self.told.session() {
            Some(session) => session.hold_slot(slot),
            None => self._slot = Some(slot),
        }
        self
    }

    fn sessions(&self) -> Option<&Arc<Sessions>> {
        match self.placed.as_deref() {
            Some(crate::relay::direct::upkeep::Placed::Move(sessions)) => Some(sessions),
            _ => None,
        }
    }
}

/// Why a connection didn't carry a session on here, as its close says.
enum NotMovedIn {
    /// It names no session here that may move, or the one it names is
    /// over: the other end ends it.
    NoSuchSession(String),
    /// Anything a later move may get past: the other end goes on where it
    /// was.
    NotNow(String),
}

impl NotMovedIn {
    fn no_such_session(why: &str) -> NotMovedIn {
        NotMovedIn::NoSuchSession(why.to_string())
    }

    fn not_now(why: &str) -> NotMovedIn {
        NotMovedIn::NotNow(why.to_string())
    }
}

/// A move as heard on its connection: the session it carries on, which
/// of its moves it is, and its stream.
struct Resuming {
    session: Arc<Session>,
    number: u64,
    send: Framed<quinn::SendStream>,
    recv: Framed<quinn::RecvStream>,
}

/// A move's stream's halves, as a session's pump takes them.
fn boxed_writer(send: Framed<quinn::SendStream>) -> Writer {
    Framed::new(Box::new(send.stream), send.major)
}

fn boxed_reader(recv: Framed<quinn::RecvStream>) -> Reader {
    Framed::new(Box::new(recv.stream), recv.major)
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_agrees_with_legacy_on_the_token_label() {
        assert_eq!(super::TOKEN_LABEL, crate::legacy::quic::moving::TOKEN_LABEL, "0.1.1 exports a token otherwise");
    }
}
