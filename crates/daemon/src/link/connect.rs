//! Making a link: the holder reached in the major it speaks, the hellos
//! exchanged with it, and the links that stand for a holder that listens
//! but isn't answering, or for none at all.

use super::greet_legacy::greet_legacy;
use super::greet_one::greet_one;
use super::{Inner, Link, Speaks, started_folders};
use crate::log::{Log, log};
use crate::state::LEGACY_MAJOR;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, FromHolder, Held, Hello, ToHolder};
use yori_proto::legacy::holder as legacy;
use yori_proto::send_frame;

/// How a handshake went.
pub enum Handshake<R> {
    Spoken(Spoken<R>),
    /// Not a holder this daemon can speak to. It is left running.
    Unspoken(Unspoken),
}

/// A holder this daemon speaks to: the link to it, the terminals it
/// holds, and what reads it.
pub struct Spoken<R> {
    pub link: Arc<Link>,
    pub held: Vec<Held>,
    pub rd: hp::Reader<R>,
}

/// A holder this daemon couldn't speak to, and why. It is left running.
pub struct Unspoken {
    /// What it said of itself, if it said hello.
    pub introduced: Option<Introduced>,
    pub why: String,
    /// It answered, but not as a holder this daemon can speak to ever
    /// could: another protocol generation or major, a hang-up with no
    /// hello (a close or a reset), something unreadable, or something else
    /// than its terminals first. Not a holder that is slow, stopped or
    /// busy, which may yet answer.
    pub never: bool,
}

/// How a holder introduced itself: its hello, with the holder protocol it
/// says in legacy's terms, as `Status` shows it (a holder of major 1:
/// generation 1, revision 9).
pub struct Introduced {
    pub hello: Hello,
    pub generation: u32,
    pub revision: u32,
}

/// What a holder said first: its hello, how the two speak, and the first
/// message after the hello (`None`: it hung up), with the connection.
pub(super) struct Greeted<R, W> {
    pub(super) hello: Hello,
    pub(super) speaks: Speaks,
    pub(super) first: Option<FromHolder>,
    pub(super) rd: hp::Reader<R>,
    pub(super) wr: hp::Writer<W>,
}

impl Unspoken {
    /// A holder that can never be spoken to, for `why`, which said no hello.
    pub fn never(why: String) -> Unspoken {
        Unspoken { introduced: None, why, never: true }
    }
}

/// How a daemon approaches a holder it reaches: what it says, how long it
/// waits for the holder's answer ([`hello_wait`](super::hello_wait), but
/// in tests), and where it logs what goes wrong on the link after.
pub struct Approach {
    /// Its hello, which says its release alone.
    pub hello: Hello,
    /// Its version as legacy's hello says it, the release and the commit.
    pub version: String,
    pub wait: Duration,
    pub log: Log,
}

impl Link {
    /// Reach a holder that speaks protocol major `major` (a terminal's
    /// record, or its major file, says which; [`LEGACY_MAJOR`] for
    /// legacy): say hello in it, and read the holder's hello and
    /// terminals. A major after legacy is settled by the preamble first,
    /// never by trying one and then another. The caller sets up those
    /// terminals and then calls [`Link::start`]. Anything going wrong on
    /// the holder's side (it hangs up, says something unreadable, is busy
    /// with another daemon, doesn't answer) is [`Handshake::Unspoken`],
    /// never an error: one bad socket must not stop a daemon. `socket` is
    /// where it listens, if anywhere.
    pub async fn connect<R, W>(r: R, w: W, mine: &Approach, major: u32, socket: Option<PathBuf>) -> Handshake<R>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let greeting = async {
            match major {
                LEGACY_MAJOR => greet_legacy(r, w, &mine.hello, &mine.version).await,
                _ => greet_one(r, w, &mine.hello).await,
            }
        };
        match tokio::time::timeout(mine.wait, greeting).await {
            Ok(Ok(Ok(greeted))) => Link::greeted(greeted, socket, mine.log.clone()),
            Ok(Ok(Err(unspoken))) => Handshake::Unspoken(unspoken),
            // It hung up (reset, or closed while writing) or said something
            // unreadable: no holder this daemon can speak to does either.
            Ok(Err(e)) => Handshake::Unspoken(Unspoken::never(format!("it couldn't be spoken to: {e:#}"))),
            Err(_) => {
                let why = format!("it didn't answer within {} s", mine.wait.as_secs_f64());
                Handshake::Unspoken(Unspoken { introduced: None, why, never: false })
            }
        }
    }

    /// The link to a holder that said hello, if its first message is its
    /// terminals.
    fn greeted<R, W>(greeted: Greeted<R, W>, socket: Option<PathBuf>, log: Log) -> Handshake<R>
    where
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let Greeted { hello, speaks, first, rd, wr } = greeted;
        let held = match first {
            Some(FromHolder::Terminals { held, .. }) => held,
            Some(FromHolder::Busy) => {
                let why = "another daemon is connected to it".to_string();
                return Handshake::Unspoken(Unspoken {
                    introduced: Some(introduced(hello, speaks)),
                    why,
                    never: false,
                });
            }
            other => {
                let why = format!("it started with {other:?} instead of its terminals");
                return Handshake::Unspoken(Unspoken { introduced: Some(introduced(hello, speaks)), why, never: true });
            }
        };
        let writer = spawn_writer(wr, speaks, log);
        // Ids come from the holder: an id at the very top leaves no room
        // for new terminals in it, which `spawn` refuses rather than wraps.
        let next_id = held.iter().map(|h| h.id).max().map_or(Some(1), |m| m.checked_add(1));
        let link = Arc::new(Link {
            hello,
            speaks,
            socket,
            out: writer.0,
            inner: Mutex::new(Inner { next_id, ..Inner::default() }),
            started_folders: started_folders(&held),
            writer: Mutex::new(Some(writer.1)),
            tasks: Mutex::new(Vec::new()),
            born: Instant::now(),
            backoff: Mutex::new(Duration::ZERO),
            limits: Mutex::new(None),
            watch_delay: Mutex::new(Duration::ZERO),
        });
        Handshake::Spoken(Spoken { link, held, rd })
    }

    /// No connection: the holder on `socket` listens but hasn't answered
    /// this daemon yet, and `hello` is what is known of it. Its terminals
    /// are kept on this until it answers, through a link of its own;
    /// nothing sent here goes anywhere, and nothing starts here.
    pub fn unanswered(hello: Hello, socket: PathBuf) -> Arc<Link> {
        Link::unconnected(hello, Some(socket))
    }

    /// A link to a holder it `speaks` to that is connected (as far as it
    /// knows), and what it sends that holder: for tests.
    #[cfg(test)]
    pub(crate) fn to_outbox(speaks: Speaks) -> (Arc<Link>, mpsc::UnboundedReceiver<ToHolder>) {
        let (out, outbox) = mpsc::unbounded_channel();
        let link = Arc::new(Link {
            hello: Hello::new("0.1.0", "aaaaaaaaaaaa"),
            speaks,
            socket: None,
            out,
            inner: Mutex::new(Inner { next_id: Some(1), ..Inner::default() }),
            started_folders: BTreeMap::new(),
            writer: Mutex::new(None),
            tasks: Mutex::new(Vec::new()),
            born: Instant::now(),
            backoff: Mutex::new(Duration::ZERO),
            limits: Mutex::new(None),
            watch_delay: Mutex::new(Duration::ZERO),
        });
        (link, outbox)
    }

    /// No holder at all: what an exited terminal is left with once its
    /// holder has let it go. Nothing sent here goes anywhere.
    pub fn ended() -> Arc<Link> {
        Link::unconnected(Hello::new(crate::version::release_of(crate::version::current()), "-"), None)
    }

    /// A link with no connection, which speaks nothing: it says major 1,
    /// so nothing is held back from it, and whatever it is sent is dropped.
    fn unconnected(hello: Hello, socket: Option<PathBuf>) -> Arc<Link> {
        let (out, _) = mpsc::unbounded_channel();
        Arc::new(Link {
            hello,
            speaks: Speaks::One,
            socket,
            out,
            inner: Mutex::new(Inner { closed: true, gone: true, ..Inner::default() }),
            started_folders: BTreeMap::new(),
            writer: Mutex::new(None),
            tasks: Mutex::new(Vec::new()),
            born: Instant::now(),
            backoff: Mutex::new(Duration::ZERO),
            limits: Mutex::new(None),
            watch_delay: Mutex::new(Duration::ZERO),
        })
    }
}

/// What the daemon introduced of a holder it speaks to as `speaks`.
pub(super) fn introduced(hello: Hello, speaks: Speaks) -> Introduced {
    Introduced { hello, generation: legacy::GENERATION, revision: speaks.revision() }
}

/// The task that writes what the link sends, in the major it speaks, and
/// the sender that feeds it. Not aborted when the link is dropped: it ends
/// once every queued message is written (the last `Forget` or `Retire`
/// matters most) and the link, the only sender, is gone. `release` stops
/// it at once. A message it can't say ends it too, said in `log`: the
/// holder must never miss one and hear the next.
fn spawn_writer<W>(
    mut wr: hp::Writer<W>,
    speaks: Speaks,
    log: Log,
) -> (mpsc::UnboundedSender<ToHolder>, tokio::task::JoinHandle<()>)
where
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut outbox) = mpsc::unbounded_channel::<ToHolder>();
    let writer = tokio::spawn(async move {
        while let Some(msg) = outbox.recv().await {
            let frame = match speaks.encode(msg) {
                Ok(frame) => frame,
                Err(e) => {
                    log!(log, "yori: a message to a holder couldn't be said, so its link ends: {e:#}");
                    return;
                }
            };
            if send_frame(&mut wr, frame).await.is_err() {
                return;
            }
        }
    });
    (out, writer)
}

#[cfg(test)]
mod tests;
