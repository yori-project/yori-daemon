//! Tests: a move as anyone may try one,
//! so a test can show what the other end lets carry on: a connection of
//! another key, or one its daemon never let go direct, saying it carries
//! on a connection it isn't.

use super::frame::{Frame, Framed, Token};
pub use super::session::SwitchHold;
use crate::quic::Connection;

/// Tests: one underlying connection, kept from being let go of while held.
pub struct Carrier(quinn::Connection);

impl Carrier {
    /// Whether it is `other`.
    pub fn is(&self, other: &Carrier) -> bool {
        self.0.stable_id() == other.0.stable_id()
    }

    /// Where its other end is, as quinn has it now.
    pub fn remote(&self) -> std::net::SocketAddr {
        self.0.remote_address()
    }
}

/// What a move says it carries on: a connection's token, as only its two
/// ends know it.
#[derive(Clone, Copy, Debug)]
pub struct Ticket(Token);

impl Connection {
    /// Tests: what a move of this connection would say it carries on.
    pub fn move_ticket(&self) -> Option<Ticket> {
        self.told.session().map(|session| Ticket(session.token))
    }

    /// Tests: how many underlying connections of this one are open: the
    /// one that carries it and, at the end that dialed, those it moved
    /// away from that the other end hasn't closed yet.
    pub fn underlying_open(&self) -> usize {
        self.told.session().map_or(1, |session| session.open())
    }

    /// Tests: the underlying connection that carries this one now, held
    /// for as long as the test keeps it.
    pub fn carried_by(&self) -> Carrier {
        Carrier(self.current())
    }

    /// Tests: whether the other end takes datagrams on the connection
    /// that carries this one now.
    pub fn takes_datagrams(&self) -> bool {
        self.current().max_datagram_size().is_some()
    }

    /// Tests: how many resumes the end that dialed has begun for it.
    pub fn resumes_begun(&self) -> u64 {
        self.told.session().map_or(0, |session| session.resumes_begun())
    }

    /// Tests: how many of those ran out of time.
    pub fn resumes_out_of_time(&self) -> u64 {
        self.told.session().map_or(0, |session| session.resumes_out_of_time())
    }

    /// Tests: how many times a move or a resume put this connection back
    /// through the relay, at the end that dialed it: each is counted
    /// however soon a direct path takes it again, which sampling
    /// [`Connection::via`] can miss.
    pub fn times_back_through_the_relay(&self) -> u64 {
        self.told.session().map_or(0, |session| session.times_back_through_the_relay())
    }

    /// Tests: hold the next move of this connection, at the end that
    /// dialed, as it switches ([`SwitchHold`]); `None` for one that can't
    /// move.
    pub fn hold_next_switch(&self) -> Option<std::sync::Arc<SwitchHold>> {
        self.told.session().map(|session| session.hold_next_switch())
    }

    /// Tests: how many underlying connections this one holds, open or not.
    pub fn underlying_held(&self) -> usize {
        self.told.session().map_or(1, |session| session.held())
    }

    /// Tests: on this connection, dialed on `yori-move` or `yori-move/1`,
    /// say it carries on `ticket` as its first move: how much the other end
    /// said it has delivered, or how it was turned away.
    pub async fn tries_to_carry_on(&self, ticket: Ticket) -> Result<u64, String> {
        let (mut send, mut recv) = self.move_stream().await?;
        send.write(Frame::Resume { token: ticket.0, number: 1 }).await.map_err(|e| e.to_string())?;
        match recv.read().await {
            Ok(Some(Frame::Resumed { delivered })) => Ok(delivered),
            Ok(other) => Err(format!("it answered {other:?}")),
            Err(_) => Err(self.closed().await.to_string()),
        }
    }

    /// Tests: carry on `ticket` here as its first move, then put `raw` on
    /// the stream: what a stream that breaks carries.
    pub async fn carries_on_saying(&self, ticket: Ticket, raw: &[u8]) -> Result<(), String> {
        let (mut send, mut recv) = self.move_stream().await?;
        send.write(Frame::Resume { token: ticket.0, number: 1 }).await.map_err(|e| e.to_string())?;
        let Ok(Some(Frame::Resumed { .. })) = recv.read().await else { return Err("it didn't answer".into()) };
        send.write(Frame::Moved { delivered: 0 }).await.map_err(|e| e.to_string())?;
        tokio::io::AsyncWriteExt::write_all(&mut send.stream, raw).await.map_err(|e| e.to_string())?;
        // Kept open until the other end has read it.
        let _ = recv.stream.read_to_end(usize::MAX).await;
        Ok(())
    }

    /// A stream of frames opened on this connection, in the major its name
    /// settled.
    async fn move_stream(&self) -> Result<(Framed<quinn::SendStream>, Framed<quinn::RecvStream>), String> {
        let major = self.alpn.major().ok_or("it agreed on no major")?;
        let (send, recv) = self.inner.open_bi().await.map_err(|e| e.to_string())?;
        Ok((Framed::new(send, major), Framed::new(recv, major)))
    }
}
