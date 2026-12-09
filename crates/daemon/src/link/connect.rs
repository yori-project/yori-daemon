//! Making a link: the hello exchanged with a holder, and the links that
//! stand for a holder that listens but isn't answering, or for none at all.

use super::{Inner, Link, folders_after, started_folders};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, FromHolder, Held, Hello, ToHolder};
use yori_proto::{recv, send};

/// How a handshake went.
pub enum Handshake<R> {
    Spoken(Arc<Link>, Vec<Held>, hp::Reader<R>),
    /// Not a holder this daemon can speak to. It is left running.
    Unspoken {
        hello: Option<Hello>,
        why: String,
        /// It answered, but not as a holder this daemon can speak to ever
        /// could: another protocol generation, a hang-up with no hello (a
        /// close or a reset), something unreadable, or something else than
        /// its terminals first. Not a holder that is
        /// slow, stopped or busy, which may yet answer.
        never: bool,
    },
}

impl Link {
    /// Say hello and read the holder's hello and terminals. The caller sets
    /// up those terminals and then calls [`Link::start`].
    /// Anything going wrong on the holder's side (it hangs up, says
    /// something unreadable, is busy with another daemon, doesn't answer)
    /// is [`Handshake::Unspoken`], never an error: one bad socket must not
    /// stop a daemon. `socket` is where it listens, if anywhere; it has
    /// `wait` to answer ([`hello_wait`], but in tests).
    pub async fn connect<R, W>(r: R, w: W, mine: &Hello, socket: Option<PathBuf>, wait: Duration) -> Handshake<R>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let mut rd = hp::reader(r);
        let mut wr = hp::writer(w);
        let answer = async {
            send(&mut wr, mine).await?;
            let hello = recv::<_, Hello>(&mut rd).await?;
            let Some(hello) = hello else { return Ok((None, None, Some(Vec::new()))) };
            if hello.generation != hp::GENERATION {
                return Ok((Some(hello), None, Some(Vec::new())));
            }
            let first = recv::<_, FromHolder>(&mut rd).await?;
            let folders = folders_after(&mut rd, &hello, &first).await?;
            anyhow::Ok((Some(hello), first, folders))
        };
        let (hello, first, folders) = match tokio::time::timeout(wait, answer).await {
            Ok(Ok(got)) => got,
            // It hung up (reset, or closed while writing) or said something
            // unreadable: no holder this daemon can speak to does either.
            Ok(Err(e)) => {
                let why = format!("it couldn't be spoken to: {e:#}");
                return Handshake::Unspoken { hello: None, why, never: true };
            }
            Err(_) => {
                let why = format!("it didn't answer within {} s", wait.as_secs_f64());
                return Handshake::Unspoken { hello: None, why, never: false };
            }
        };
        let Some(hello) = hello else {
            let why = "it hung up without saying hello".into();
            return Handshake::Unspoken { hello: None, why, never: true };
        };
        if hello.generation != hp::GENERATION {
            let why = format!(
                "it speaks holder protocol generation {}, and this daemon speaks generation {}",
                hello.generation,
                hp::GENERATION
            );
            return Handshake::Unspoken { hello: Some(hello), why, never: true };
        }
        // A hang-up between its terminals and where they started is a
        // hang-up: it is reached again, never adopted without them.
        let Some(folders) = folders else {
            let why = "it hung up before saying where its terminals started".to_string();
            return Handshake::Unspoken { hello: Some(hello), why, never: false };
        };
        let held = match first {
            Some(FromHolder::Terminals(list)) => list,
            Some(FromHolder::Busy) => {
                let why = "another daemon is connected to it".to_string();
                return Handshake::Unspoken { hello: Some(hello), why, never: false };
            }
            other => {
                let why = format!("it started with {other:?} instead of its terminals");
                return Handshake::Unspoken { hello: Some(hello), why, never: true };
            }
        };
        let revision = hello.revision.min(hp::REVISION);
        let (out, mut outbox) = mpsc::unbounded_channel::<ToHolder>();
        // Not aborted when the link is dropped: it ends once every queued
        // message is written (the last `Forget` or `Retire` matters most) and
        // the link, the only sender, is gone. `release` stops it at once.
        let writer = tokio::spawn(async move {
            while let Some(msg) = outbox.recv().await {
                if send(&mut wr, &msg).await.is_err() {
                    return;
                }
            }
        });
        // Ids come from the holder: an id at the very top leaves no room
        // for new terminals in it, which `spawn` refuses rather than wraps.
        let next_id = held.iter().map(|h| h.id).max().map_or(Some(1), |m| m.checked_add(1));
        let link = Arc::new(Link {
            hello,
            revision,
            // Only a legacy hello is spoken so far.
            major: crate::state::LEGACY_MAJOR,
            socket,
            out,
            inner: Mutex::new(Inner { next_id, ..Inner::default() }),
            started_folders: started_folders(folders),
            writer: Mutex::new(Some(writer)),
            tasks: Mutex::new(Vec::new()),
            born: Instant::now(),
            backoff: Mutex::new(Duration::ZERO),
            limits: Mutex::new(None),
            watch_delay: Mutex::new(Duration::ZERO),
        });
        Handshake::Spoken(link, held, rd)
    }

    /// No connection: the holder on `socket` listens but hasn't answered
    /// this daemon yet, and `hello` is what is known of it. Its terminals'
    /// terminals are kept on this until it answers; nothing sent here goes
    /// anywhere, and nothing starts here.
    pub fn unanswered(hello: Hello, socket: PathBuf) -> Arc<Link> {
        let (out, _) = mpsc::unbounded_channel();
        Arc::new(Link {
            revision: hello.revision.min(hp::REVISION),
            hello,
            major: crate::state::LEGACY_MAJOR,
            socket: Some(socket),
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

    /// No holder at all: what an exited terminal is left with once its
    /// holder has let it go. Nothing sent here goes anywhere.
    pub fn ended() -> Arc<Link> {
        let (out, _) = mpsc::unbounded_channel();
        Arc::new(Link {
            revision: hp::REVISION,
            hello: Hello::new(crate::version::current(), "-"),
            major: crate::state::LEGACY_MAJOR,
            socket: None,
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
