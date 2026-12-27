//! A connection that arrives on the network: let in by its
//! key or refused saying why before anything is read, then served as the
//! Unix socket is, and closed once served, saying why when its key is let
//! in no more, its last message delivered first (#231).

use crate::access::Closing;
use crate::opening::Settling;
use crate::served::{CutOff, LastMessage};
use crate::{Admission, Daemon, hello_wait, log};
use std::sync::Arc;
use std::time::Duration;
use yori_net::quic::{Alpn, Connection, Said};
use yori_proto::major::Major;

/// How long a connection that has been served has, to close by itself
/// once it has read the end of its stream, before it is closed here: 2 s
/// (`served_close_wait` in [`yori_proto::timers`]).
fn close_wait() -> Duration {
    yori_proto::timers::get().served_close_wait
}

impl Daemon {
    /// One connection that completed its handshake: let in by its key, or
    /// refused saying why, before anything is read from it.
    pub(super) async fn arrived(self: Arc<Self>, conn: Connection, refusals: Arc<Said>) {
        let major = match conn.alpn() {
            Alpn::Yori(major) => major,
            // Pairing or joining with a key code, by what
            // is open and what the dialer says it is for.
            Alpn::Pair(_) => return self.yori_pair(conn).await,
            Alpn::Move(_) => return self.moved_in(conn, &refusals).await,
            Alpn::Forward(_) => return self.forward_arrived(conn, refusals).await,
            Alpn::Mic(_) => return self.mic.clone().serve_quic_mic(self.clone(), conn, refusals).await,
            // Answered by the listener, which never hands one on.
            Alpn::Majors => return conn.close(),
        };
        let Some(admission) = self.let_in(&conn, &refusals) else { return };
        self.serve_arrived(conn, major, admission).await;
    }

    /// `conn`'s admission, its key let in: one through a relay may find a
    /// direct path now, and never before (D27). Refused saying why
    /// otherwise.
    fn let_in(&self, conn: &Connection, refusals: &Said) -> Option<Admission> {
        match self.admit(&conn.peer()) {
            Ok(a) => {
                conn.go_direct();
                Some(a.over(conn.path()))
            }
            Err(e) => {
                let why = format!("{e:#}");
                refusals.note("untrusted", || {
                    format!("yori: refused {} from {}: {why}", conn.peer().fingerprint().short(), conn.remote())
                });
                conn.refuse(&why);
                None
            }
        }
    }

    /// Serve `conn`, let in as `admission` says, to its end, then close it.
    async fn serve_arrived(self: Arc<Self>, conn: Connection, major: Major, admission: Admission) {
        let peer = conn.peer();
        // Let in, it keeps the daemon listening until it has been closed,
        // so whatever it is told last as it is refused or cut off, though
        // nobody may be left to let in, reaches it (#231): a change to
        // trust before it is registered for them, at its hello, included.
        let _listening = Closing::serving(&self);
        self.stops.after_admit().await;
        let (send, recv) = match conn.accept_stream(hello_wait()).await {
            Ok(s) => s,
            Err(e) => {
                log!(self.config.log, "yori: a connection from {} ended: {e:#}", peer.fingerprint().short());
                return conn.close();
            }
        };
        // Resolves once the stream is finished and everything written on it
        // has been acknowledged, or the connection ends.
        let stopped = send.stopped();
        let delivered = async {
            tokio::select! {
                () = stopped => {}
                _ = conn.closed() => {}
            }
        };
        let settled = Settling::Agreed(major);
        let (ended, cut_off, _unread) = match self.clone().serve_to_its_end(recv, send, admission, settled).await {
            Ok(served) => (served.ended, served.cut_off, served.reader),
            Err(e) => (Err(e), None, None),
        };
        if let Err(e) = ended {
            log!(self.config.log, "yori: a connection from {} ended: {e:#}", peer.fingerprint().short());
        }
        self.close_served(&conn, cut_off, delivered).await;
    }

    /// Close `conn`, served to its end. Its key no longer trusted (cut
    /// off, refused at its hello, or removed as it ended): the close says
    /// so too, so its client knows at once, never dials again in vain, and
    /// the person's app drops what they had here (the daemon decides, D3).
    async fn close_served(&self, conn: &Connection, cut_off: Option<CutOff>, delivered: impl Future<Output = ()>) {
        let refused = match cut_off {
            Some(cut_off) => Some(cut_off),
            // Served to its end (a member that left, answered): everything
            // it was sent was written.
            None => self.identity.admit(&conn.peer()).err().map(|e| CutOff::new(self, format!("{e:#}"), true)),
        };
        let Some(CutOff { why, last_message }) = refused else {
            // Its stream is finished: it closes once it has read the end.
            return conn.close_within(close_wait()).await;
        };
        // What its stream said last (`LetInNoMore`, a refusal) is delivered
        // as any message is, sent again until the other end has it, before
        // the close, which would take with it whatever wasn't acknowledged
        // yet and is never sent again.
        if let LastMessage::HandedOn { .. } = &last_message {
            // As long as the transport goes on sending what was lost to a
            // peer it hears nothing from: this machine's idle timeout.
            let _ = tokio::time::timeout(self.identity.settings().network.idle_timeout, delivered).await;
        }
        conn.refuse(&why);
        // Only now may the daemon stop listening where the close went.
        drop(last_message);
    }
}
