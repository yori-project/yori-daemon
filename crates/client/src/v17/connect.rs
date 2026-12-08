//! Reaching the daemon: this machine's through its socket
//! ([`Core::connect`]) or another machine's over QUIC
//! ([`Core::connect_remote`]), saying hello on each connection and
//! subscribing before it becomes the client's.

use super::hearing::hear;
use super::link::{Link, write};
use super::reader::read;
use super::{Core, Halves, LOCAL, Rd, Remote, Transport, VERSION, Way, Wr};
use crate::daemon::Patience;
use crate::{Error, Options};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncRead;
use tokio::sync::{mpsc, watch};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, Resume, ServerMsg, Welcome};

/// The longest another machine has, once dialed, to greet this client, and
/// to send the first bytes of its answer to the subscription or each next
/// ones while it sends a long snapshot: one that took the
/// connection and says nothing, or stops, is dialed again later, never
/// waited on; one sending a big snapshot slowly but steadily is waited for.
/// 10 s (`answer_wait` in [`proto::timers`]).
fn answer_wait() -> Duration {
    proto::timers::get().answer_wait
}

/// A reader that counts the bytes read through it.
struct Counted {
    inner: Rd,
    read: Arc<AtomicU64>,
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        let got = buf.filled().len() - before;
        if got > 0 {
            self.read.fetch_add(got as u64, Ordering::Relaxed);
        }
        polled
    }
}

/// The most frames waiting to be written to the daemon.
pub(super) const OUT: usize = 1024;

/// What saying hello on a connection came to ([`Core::establish_as`]).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Established {
    /// It is the client's connection now.
    Installed,
    /// Asked for beside the client's connection: it reached the same
    /// daemon, which went on from where that connection is, and was
    /// closed again.
    SameDaemon,
}

impl Core {
    /// Reach the daemon of `options.home` (starting it if none runs),
    /// subscribe, and start the task that replaces the connection whenever
    /// it ends, whose handle the caller owns.
    pub async fn connect(options: Options) -> Result<(Arc<Core>, tokio::task::JoinHandle<()>), Error> {
        let core = Arc::new(Core::new(options, Way::Local));
        let mut reach = core.daemon.reach(Patience::LAUNCH);
        loop {
            let (r, w) = reach.next().await?.into_split();
            match core.establish(Box::new(r), Box::new(w), LOCAL, None).await {
                Ok(()) => break,
                // The daemon was going away: the next one.
                Err(Error::Disconnected) => continue,
                Err(e) => return Err(e),
            }
        }
        let task = tokio::spawn(core.clone().supervise());
        Ok((core, task))
    }

    /// Say hello on `stream`, start its reader and writer, and subscribe
    /// (resuming where the last connection got to). Only then is it the
    /// connection requests go on.
    pub(super) async fn establish(
        self: &Arc<Self>,
        r: Rd,
        w: Wr,
        transport: Transport,
        quic: Option<yori_net::quic::Connection>,
    ) -> Result<(), Error> {
        self.establish_as((r, w), transport, quic, false).await.map(|_| ())
    }

    /// [`Core::establish`]. With `beside`, the connection was dialed while
    /// the client's own was in doubt ([`Core::doubt`]), to learn from the
    /// daemon itself whether it is the one that connection reaches: it
    /// subscribes from where the client's listing is, as any connection
    /// does, and a daemon that answers `Resumed` has those events, so it
    /// is the same daemon (a planned restart carries them on, and closes
    /// its connections saying so; a crash starts over). Then nothing is
    /// installed and this connection is closed. Any other daemon answers
    /// with a snapshot, and this connection becomes the client's.
    async fn establish_as(
        self: &Arc<Self>,
        halves: Halves,
        transport: Transport,
        quic: Option<yori_net::quic::Connection>,
        beside: bool,
    ) -> Result<Established, Error> {
        let (r, w) = halves;
        // Every byte read is counted, so a long answer still arriving is
        // told apart from one that has stopped (the subscription's, below).
        let bytes_read = Arc::new(AtomicU64::new(0));
        let r: Rd = Box::new(Counted { inner: r, read: bytes_read.clone() });
        let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
        let (welcome, speaking) = self.greeted(&mut rd, &mut wr, quic.as_ref()).await?;
        let (out, frames) = mpsc::channel(OUT);
        let link = Arc::new(Link {
            me: welcome.client_id,
            sees_all: transport.owns_machine,
            version: proto::daemon_version(speaking, &welcome.capabilities),
            capabilities: welcome.capabilities,
            out,
            waiting: Mutex::new(HashMap::new()),
            routes: Mutex::new(HashMap::new()),
            closing: Mutex::new(HashMap::new()),
            gone: watch::channel(false).0,
            _quic: quic,
            cut_off: Mutex::new(None),
        });
        tokio::spawn(write(wr, frames, link.clone()));
        tokio::spawn(read(rd, link.clone(), self.clone()));
        let answered = self.subscribe_on(&link, &bytes_read).await;
        let resumed = matches!(answered, Ok(ServerMsg::Resumed { .. }));
        let subscribed = match answered {
            Ok(ServerMsg::Snapshot { .. } | ServerMsg::Resumed { .. }) => Ok(()),
            Ok(_) => Err(Error::NoDaemon("it didn't answer the subscription with a snapshot".into())),
            Err(Error::Refused(why)) => Err(Error::NoDaemon(format!("it refused the subscription: {why}"))),
            Err(e) => Err(e),
        };
        if let Err(e) = subscribed {
            // Its reader and writer stop, and the connection closes.
            link.end();
            return Err(e);
        }
        if beside && resumed {
            link.end();
            if let Some(quic) = &link._quic {
                quic.close();
            }
            return Ok(Established::SameDaemon);
        }
        self.install(link);
        Ok(Established::Installed)
    }

    /// Say hello on `rd` and `wr` (to another machine if `quic`): the
    /// daemon's welcome, and the version it was said hello in.
    async fn greeted(
        &self,
        rd: &mut proto::Reader<Rd>,
        wr: &mut proto::Writer<Wr>,
        quic: Option<&yori_net::quic::Connection>,
    ) -> Result<(Welcome, u32), Error> {
        // The version a refusal named is said once, on the dial right after
        // it: every other dial starts again at this one's, so a daemon
        // moved onto a newer build is said hello to in it.
        let speaking = self.speak.swap(VERSION, Ordering::Relaxed);
        let hello = Hello { version: speaking, name: self.name.clone() };
        if proto::send_hello(wr, &hello).await.is_err() {
            return Err(self.why_closed(quic).await);
        }
        // Another machine that took the connection and says nothing is
        // given up on, never waited for; this machine's own
        // daemon answers at once, or its socket would not have.
        let greeted = match quic.is_some() {
            true => tokio::time::timeout(answer_wait(), proto::recv_greeting(rd))
                .await
                .map_err(|_| Error::NoDaemon(format!("it said nothing within {} s", answer_wait().as_secs())))?,
            false => proto::recv_greeting(rd).await,
        };
        match greeted {
            Ok(Some(Greeting::Welcome(welcome))) => Ok((welcome, speaking)),
            // A daemon that refuses this version for another it speaks (a
            // build from before daemons let in every version) is said
            // hello to again in that one, at once (`Disconnected`: dial again).
            Ok(Some(Greeting::Refused(why))) => {
                if let Some(theirs) = proto::speaks(&why).filter(|v| *v != speaking) {
                    self.speak.store(theirs, Ordering::Relaxed);
                    return Err(Error::Disconnected);
                }
                Err(Error::NoDaemon(format!("it refused this client: {}", crate::peer_text(&why))))
            }
            Ok(None) | Err(_) => Err(self.why_closed(quic).await),
        }
    }

    /// Subscribe on `link`, resuming where this client's listing is: the
    /// daemon's answer, or why there is none. `bytes_read` counts what has
    /// come on the connection.
    async fn subscribe_on(&self, link: &Link, bytes_read: &AtomicU64) -> Result<ServerMsg, Error> {
        let after = self.listing.lock().unwrap().as_ref().map(|l| Resume { epoch: l.epoch, seq: l.seq });
        let id = self.id();
        let asking = link.ask(id, ClientMsg::Subscribe { id, session: None, after });
        match link._quic.is_some() {
            // Another machine's snapshot may be megabytes on a slow link: it
            // is waited for as long as its bytes keep coming, and given up
            // on only once nothing at all has come for the answer wait.
            true => {
                tokio::pin!(asking);
                let mut seen = bytes_read.load(Ordering::Relaxed);
                loop {
                    tokio::select! {
                        answer = &mut asking => break answer,
                        _ = tokio::time::sleep(answer_wait()) => {
                            let now = bytes_read.load(Ordering::Relaxed);
                            if now == seen {
                                break Err(Error::NoDaemon(format!(
                                    "its answer to the subscription stopped for {} s",
                                    answer_wait().as_secs()
                                )));
                            }
                            seen = now;
                        }
                    }
                }
            }
            false => asking.await,
        }
    }

    /// Make `link`, subscribed, the client's connection.
    fn install(self: &Arc<Self>, link: Arc<Link>) {
        *self.capabilities.lock().unwrap() = link.capabilities.clone();
        self.reached_for_releases(&link);
        // The connection it takes the place of, if one is still there
        // (only beside one in doubt): ended once this is the client's, so
        // the client is never without one and nothing dials meanwhile.
        let old = self.link.send_replace(Some(link.clone()));
        if let Some(old) = old {
            old.end();
            if let Some(quic) = &old._quic {
                quic.close();
            }
        }
        self.publish(&link);
        if link.is_gone() {
            // It ended meanwhile, before it was the connection: the reader
            // found none to take down.
            self.lost(&link);
        }
    }

    /// Reach another machine: `options`' home dials `machine` (as this
    /// home's daemon keeps it) with the home's key, and the connection is
    /// replaced whenever it ends ([`Core::supervise`]). One this home was
    /// told refuses its key isn't dialed at all: `NotTrusted`, with its
    /// words, until it is recorded again.
    pub async fn connect_remote(
        options: Options,
        machine: &proto::MachineInfo,
    ) -> Result<(Arc<Core>, tokio::task::JoinHandle<()>), Error> {
        let key = yori_net::key::load(&options.home).map_err(|e| Error::NoDaemon(format!("{e:#}")))?;
        let remote = Remote::of(machine, key, options.dialing.clone(), &options.dials)?;
        let core = Arc::new(Core::new(options, Way::Remote(Box::new(remote))));
        let Way::Remote(remote) = &core.way else { unreachable!("made remote just above") };
        // Told before that it no longer trusts this home: nothing has
        // changed since (it would have been recorded again), so it is said,
        // not dialed in vain.
        if let Some(refused) = &machine.refused {
            return Err(Error::NotTrusted(refused.why.clone()));
        }
        match core.dial(remote).await {
            Ok(()) => {}
            Err(Error::NotTrusted(why)) => {
                core.not_trusted(why.clone()).await;
                return Err(Error::NotTrusted(why));
            }
            Err(e) => return Err(e),
        }
        let task = tokio::spawn(core.clone().supervise());
        Ok((core, task))
    }

    /// Dial `remote` once and say hello there; then, for as long as the
    /// connection lasts, hear whether it answers.
    pub(super) async fn dial(self: &Arc<Self>, remote: &Remote) -> Result<(), Error> {
        // At most as many machines dialed at once as the caller allows.
        let _turn = match &remote.dialing {
            Some(d) => Some(d.clone().acquire_owned().await.map_err(|_| Error::Closed)?),
            None => None,
        };
        let quic = self.dial_transport(remote).await.map_err(|e| {
            self.none_taken.store(none_taken(&e), Ordering::Relaxed);
            match e {
                yori_net::quic::DialError::NoAnswer(why) | yori_net::quic::DialError::NotListening(why) => {
                    Error::NoAnswer(why)
                }
                e => Error::NoDaemon(e.to_string()),
            }
        })?;
        self.none_taken.store(false, Ordering::Relaxed);
        // Dialed: the handshake is done, so another machine may be dialed
        // while this one says hello (bounded too: the answer wait).
        drop(_turn);
        match self.greet(remote, quic, false).await {
            // Told the version it speaks: dialed again at once, saying it.
            Err(Error::Disconnected) if self.speak.load(Ordering::Relaxed) != VERSION => {
                Box::pin(self.dial(remote)).await
            }
            other => other.map(|_| ()),
        }
    }

    /// Ask the transport for a connection to `remote`, proving its key.
    pub(super) async fn dial_transport(
        &self,
        remote: &Remote,
    ) -> Result<yori_net::quic::Connection, yori_net::quic::DialError> {
        if self.dials.fetch_add(1, Ordering::Relaxed) > 0 {
            self.list_again(remote).await;
        }
        let reach = remote.listed.lock().unwrap().reach.clone();
        reach.dial(&remote.dialer, yori_net::quic::ALPN).await
    }

    /// Say hello on `quic`, just dialed, and subscribe; once it is the
    /// client's connection, hear whether it answers for as long as it
    /// lasts. `beside`: [`Core::establish_as`].
    pub(super) async fn greet(
        self: &Arc<Self>,
        remote: &Remote,
        quic: yori_net::quic::Connection,
        beside: bool,
    ) -> Result<Established, Error> {
        let (send, recv) = match quic.open_stream().await {
            Ok(s) => s,
            Err(_) => return Err(self.why_closed(Some(&quic)).await),
        };
        let (path, told) = (quic.path(), quic.told_addresses());
        let established =
            self.establish_as((Box::new(recv), Box::new(send)), remote.transport, Some(quic), beside).await?;
        if established == Established::Installed {
            if let Some(link) = self.link.borrow().clone() {
                tokio::spawn(hear(Arc::downgrade(self), link, yori_net::quic::Hearing::new(path)));
            }
            self.tell_told_addresses(told);
            // Reached: said hello there, and subscribed.
            self.got_in.fetch_add(1, Ordering::Relaxed);
            self.tell_reached(proto::ReachKind::GotIn);
        }
        Ok(established)
    }
}

/// A dial got no connection because nothing takes one at its machine
/// now: nothing listens or answers, or its daemon takes none (too busy,
/// or let go of the network and not yet gone), at one address at least,
/// whatever an address that fails for a reason of its own says beside
/// it (a name that never resolved). Not an answer of the machine's about
/// itself (another key), and not when every address failed for a reason
/// of its own.
fn none_taken(e: &yori_net::quic::DialError) -> bool {
    use yori_net::quic::DialError;
    matches!(e, DialError::NoAnswer(_) | DialError::NotListening(_) | DialError::Busy(_) | DialError::Partly(_))
}

#[cfg(test)]
mod tests;
