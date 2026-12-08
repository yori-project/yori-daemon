//! A connection to a daemon, this machine's or another's, and saying
//! hello on it.

use crate::home;
use anyhow::{Context as _, Result, bail};
use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};

/// What a connection reads from and writes to: this machine's socket, or
/// another machine's stream over QUIC.
pub type Rd = Box<dyn AsyncRead + Unpin + Send>;
pub type Wr = Box<dyn AsyncWrite + Unpin + Send>;

/// A connection to a daemon, in protocol version 16: requests on channel
/// 0, each with an id of its own; `yori attach` adds one terminal channel.
pub struct Conn {
    pub rd: proto::Reader<Rd>,
    pub wr: proto::Writer<Wr>,
    /// This connection's member id.
    pub id: u64,
    /// The id the next request gets.
    pub(crate) next: u64,
    /// The QUIC connection it is on, to another machine: open as long as
    /// this is, and closed when this is let go of ([`Conn::close`], or
    /// dropped), never left open until the process exits.
    pub link: Option<Box<yori_net::quic::Connection>>,
    /// What tells this home's daemon how `link` is doing and, as it ends,
    /// what it ended in ([`yori_client::reach::keep_home_told`]).
    pub telling: Option<tokio::task::JoinHandle<()>>,
    /// That machine's name.
    pub on: Option<String>,
    /// What its daemon's `Welcome` said it can do.
    pub capabilities: Vec<String>,
    /// The version its daemon speaks ([`proto::daemon_version`]): what it
    /// sends is read in that version's shape.
    pub version: u32,
}

/// A connection to another machine let go of closes its link there and
/// then, so its end is told to this home's daemon as it is let go of. Left
/// open (the task telling this home of it keeps it alive), it would end
/// only as the process exits, or when that machine closes it, and be told
/// as reached after anything this process was told meanwhile: a refusal
/// on the connection that replaced it, undone (S-035, its cli kind).
impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(link) = &self.link {
            link.close();
        }
    }
}

impl Conn {
    /// Let go of it, closing its link to another machine, once this home's
    /// daemon has been told what the link ended in: so whatever this
    /// process tells it next (another connection's refusal) comes after.
    /// Waits at most as long as that telling may take (a couple of
    /// seconds, [`yori_client::reach::keep_home_told`]).
    pub async fn close(mut self) {
        if let Some(link) = &self.link {
            link.close();
        }
        if let Some(telling) = self.telling.take() {
            let _ = telling.await;
        }
    }

    /// An id no request on this connection has had yet.
    pub fn next_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Send `msg` on `channel`: 0 for a request, a terminal's own for
    /// what is for that terminal. No answer is waited for.
    pub async fn send(&mut self, channel: u16, msg: ClientMsg) -> Result<()> {
        proto::send_client_on(&mut self.wr, channel, &msg, self.version).await
    }

    /// The next message, passing over one this build can't read (another
    /// version's daemon). Cancel-safe, so a loop can `select!` on it.
    pub async fn recv(&mut self) -> Result<(u16, ServerMsg)> {
        loop {
            let frame = proto::recv_frame(&mut self.rd).await?.context("the daemon closed the connection")?;
            if let Ok(got) = proto::decode_server_on(&frame, self.version) {
                return Ok(got);
            }
        }
    }

    /// Send the request `ask` makes with a new id and wait for its answer:
    /// its reply, or its error as an `Err`. Anything else that arrives
    /// meanwhile is passed over.
    pub async fn request(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> Result<ServerMsg> {
        Ok(self.ask(ask).await?.1)
    }

    /// As [`Conn::request`], with the channel the answer came on: an
    /// `Attach`'s is the channel it opened.
    pub async fn ask(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> Result<(u16, ServerMsg)> {
        let id = self.next_id();
        self.send(0, ask(id)).await?;
        loop {
            match self.recv().await? {
                (_, ServerMsg::Error { id: Some(i), message }) if i == id => bail!(message),
                (channel, msg) if msg.id() == Some(id) => return Ok((channel, msg)),
                _ => {}
            }
        }
    }
}

/// Connect to this machine's daemon, starting it if it isn't running.
pub(crate) async fn connect() -> Result<Conn> {
    match hello(home::daemon_stream().await?).await {
        Ok(conn) => Ok(conn),
        // A daemon from before daemons let in any protocol version
        // refuses this version, saying the one it speaks: said hello to in
        // that.
        // One too old to be said hello to so (it greets otherwise) is
        // told as before: `yori restart` moves it onto this build.
        Err(e) => match speaks(&e).filter(|v| *v != PROTOCOL_VERSION) {
            Some(v) => match hello_with(home::daemon_stream().await?, v).await {
                Ok(conn) => Ok(conn),
                Err(_) => Err(older_daemon(e)),
            },
            None => Err(older_daemon(e)),
        },
    }
}

/// A daemon that refused this build's hello is an older build: say what
/// to do about it.
fn older_daemon(e: anyhow::Error) -> anyhow::Error {
    match speaks(&e) {
        Some(v) if v < PROTOCOL_VERSION => e.context(
            "the running daemon is an older build; `yori restart` moves it onto this one, keeping every terminal",
        ),
        _ => e,
    }
}

/// Say hello with this build's protocol (version 11), the only one its
/// daemon speaks. A daemon that doesn't speak it says which it does: an
/// `Err` that [`speaks`] reads.
pub async fn hello(stream: tokio::net::UnixStream) -> Result<Conn> {
    let (r, w) = stream.into_split();
    hello_over(Box::new(r), Box::new(w)).await
}

/// Say hello with `version`, an older one than this build's: only for
/// `yori restart` asking a daemon of the last build to hand over, in what
/// both versions encode alike ([`proto::restartable`]).
pub async fn hello_with(stream: tokio::net::UnixStream, version: u32) -> Result<Conn> {
    let (r, w) = stream.into_split();
    hello_as(Box::new(r), Box::new(w), version).await
}

/// As [`hello`], over any transport (another machine's stream).
pub async fn hello_over(r: Rd, w: Wr) -> Result<Conn> {
    hello_as(r, w, PROTOCOL_VERSION).await
}

/// As [`hello_over`], saying `version` (one a daemon said it speaks).
pub async fn hello_over_as(r: Rd, w: Wr, version: u32) -> Result<Conn> {
    hello_as(r, w, version).await
}

async fn hello_as(r: Rd, w: Wr, version: u32) -> Result<Conn> {
    let mut conn = Conn {
        rd: proto::reader(r),
        wr: proto::writer(w),
        id: 0,
        next: 0,
        link: None,
        telling: None,
        on: None,
        capabilities: vec![],
        version,
    };
    proto::send_hello(&mut conn.wr, &Hello { version, name: user_name() }).await?;
    // A daemon that never answers (one stuck handing over, say) is never
    // waited for for ever: a daemon still starting answers well within this.
    let greeting = tokio::time::timeout(HELLO_WAIT, proto::recv_greeting(&mut conn.rd))
        .await
        .map_err(|_| anyhow::anyhow!("the daemon didn't answer within {} s", HELLO_WAIT.as_secs()))?;
    match greeting? {
        Some(Greeting::Welcome(w)) => {
            conn.id = w.client_id;
            conn.version = proto::daemon_version(version, &w.capabilities);
            conn.capabilities = w.capabilities;
        }
        Some(Greeting::Refused(e)) => bail!(e),
        None => bail!("the daemon closed the connection"),
    }
    Ok(conn)
}

/// The longest a client waits for a daemon to answer its hello: far
/// longer than any start takes (a debug build on a busy machine hashes and
/// copies a 100 MB binary first), as a backstop only. A daemon restarting
/// in place is sealed for at most `in_place_wait` before it execs, so no
/// client waits on a sealed daemon for ever anyway.
pub const HELLO_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// The name this person goes by in sessions.
pub fn user_name() -> String {
    std::env::var("USER").unwrap_or_else(|_| "me".into())
}

/// The protocol a daemon that refused a hello says it speaks:
/// `protocol 6 is not supported (this daemon speaks 3)`.
pub fn speaks(e: &anyhow::Error) -> Option<u32> {
    proto::speaks(&format!("{e:#}"))
}

#[cfg(test)]
mod hello_tests {
    use super::*;

    /// A daemon that takes the connection and never answers (one stuck
    /// handing over) is given up on, never waited for for ever.
    #[tokio::test(start_paused = true)]
    async fn a_daemon_that_never_answers_the_hello_is_given_up_on() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (r, w) = tokio::io::split(ours);
        let asked = hello_over(Box::new(r), Box::new(w)).await;
        let e = asked.err().expect("no daemon answered, yet the hello succeeded");
        assert!(format!("{e:#}").contains(&format!("didn't answer within {} s", HELLO_WAIT.as_secs())), "{e:#}");
        drop(theirs);
    }
}
