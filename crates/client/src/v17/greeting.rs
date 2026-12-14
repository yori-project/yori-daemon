//! Settling a connection's protocol major, and the hello and greeting in
//! it. On this machine's socket the preamble offers the majors after
//! legacy: a daemon of this flow answers with the major it chose, and one
//! of 0.1.1 doesn't answer, so a second connection says legacy's hello
//! there. Over the network the protocol name the connection agreed on
//! settled it already.

use super::speech::Speech;
use super::{Halves, Rd, Wr};
use crate::Error;
use bytes::Bytes;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use tokio::net::UnixStream;
use yori_proto::major::Major;
#[cfg(unix)]
use yori_proto::major::SPOKEN_AFTER_LEGACY;
#[cfg(unix)]
use yori_proto::settle::dial::{Settled, settle_on_socket};
use yori_proto::{self as proto, Build, Greeting, Hello, Welcome, m1};

/// A connection to a daemon, its major settled and nothing said on it yet.
pub(super) struct Opened {
    pub(super) halves: Halves,
    pub(super) major: Major,
}

/// A reader that counts the bytes read through it.
pub(super) struct Counted {
    pub(super) inner: Rd,
    pub(super) read: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl tokio::io::AsyncRead for Counted {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        let got = buf.filled().len() - before;
        if got > 0 {
            self.read.fetch_add(got as u64, std::sync::atomic::Ordering::Relaxed);
        }
        polled
    }
}

/// Settle the major with the daemon on `stream`, this machine's socket at
/// `socket`, nothing said on it yet. A daemon of 0.1.1 is reached again
/// at `socket`, for legacy. A connection lost meanwhile is
/// [`Error::Disconnected`], to be reached again; its refusal, in its
/// words, and an answer that can't be read are no daemon for this client.
#[cfg(unix)]
pub(super) async fn opened_here(stream: UnixStream, socket: &Path) -> Result<Opened, Error> {
    let settled = settle_on_socket(stream, socket, SPOKEN_AFTER_LEGACY).await.map_err(|e| {
        match e.downcast_ref::<std::io::Error>() {
            Some(_) => Error::Disconnected,
            None => Error::NoDaemon(format!("its answer on which protocol major to speak couldn't be read: {e:#}")),
        }
    })?;
    let (rd, wr, major) = match settled {
        Settled::Major { major, rd, wr } => (rd, wr, major),
        Settled::Legacy { rd, wr } => (rd, wr, Major::Legacy),
        Settled::Refused(why) => {
            return Err(Error::NoDaemon(format!("it refused this client: {}", crate::peer_text(&why))));
        }
    };
    let halves: Halves = (Box::new(rd.into_inner()), Box::new(wr.into_inner()));
    Ok(Opened { halves, major })
}

/// How a connection settled on `major` is spoken.
pub(super) fn speech_of(major: Major) -> Speech {
    match major {
        Major::Legacy => Speech::Legacy,
        Major::One => Speech::One,
    }
}

/// Say hello as `name` on `wr`, in `major`: in major 1 listing the
/// capabilities this client reads, never the daemon's. The connection
/// lost is [`Error::Disconnected`].
pub(super) async fn send_hello(wr: &mut proto::Writer<Wr>, major: Major, name: &str) -> Result<(), Error> {
    let said = match major {
        Major::Legacy => proto::send_hello(wr, &Hello { version: super::VERSION, name: name.into() }).await,
        Major::One => {
            let capabilities = crate::CAPABILITIES_READ.iter().map(|c| c.to_string()).collect();
            let hello = m1::Hello { name: name.into(), capabilities };
            proto::send_frame(wr, Bytes::from(m1::encode_hello(&hello))).await
        }
    };
    said.map_err(|_| Error::Disconnected)
}

/// A daemon's greeting: as legacy's for the rest of the client, and the
/// build a welcome in major 1 says (legacy's says none).
pub(super) struct Greeted {
    pub(super) greeting: Greeting,
    pub(super) build: Option<Build>,
}

/// The daemon's greeting on `rd`, said in `major`: `None` if it closed
/// first. One that can't be read is no daemon for this client.
pub(super) async fn recv_greeting(rd: &mut proto::Reader<Rd>, major: Major) -> Result<Option<Greeted>, Error> {
    if major == Major::Legacy {
        let greeting = proto::recv_greeting(rd).await.map_err(unread)?;
        return Ok(greeting.map(|greeting| Greeted { greeting, build: None }));
    }
    let Some(frame) = proto::recv_frame(rd).await.map_err(unread)? else { return Ok(None) };
    Ok(Some(match m1::decode_greeting(&frame).map_err(unread)? {
        m1::Greeting::Welcome(m1::Welcome { client_id, role, capabilities, build }) => {
            Greeted { greeting: Greeting::Welcome(Welcome { client_id, role, capabilities }), build: Some(build) }
        }
        m1::Greeting::Refused(why) => Greeted { greeting: Greeting::Refused(why), build: None },
    }))
}

/// A greeting that couldn't be read, for `e`: no daemon for this client.
fn unread(e: impl std::fmt::Display) -> Error {
    Error::NoDaemon(format!("its greeting couldn't be read: {e:#}"))
}
