//! Pairing machines: the machines nearby ([`NearbyWatch`]), pairing
//! windows opened here, and dials of another machine's window
//! ([`Pairing`]).

use crate::{
    Client, Code, Error, Fingerprint, Nearby, NearbyEvent, PairPeer, PairWith, PairingEvent, Runtime, session_chat, v17,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc;
use yori_proto::ClientMsg;

impl Client {
    /// The machines announcing themselves on the LAN, as this machine's
    /// daemon finds them within a few seconds: to pair with.
    pub async fn nearby(&self) -> Result<Vec<Nearby>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.nearby().await }).await?
    }

    /// Watch the machines announcing themselves on the LAN: this machine's
    /// daemon looks for as long as the watch is kept, and each machine is told
    /// as it finds it and as it goes ([`NearbyWatch::next`]), with nothing
    /// asked again. Dropping the watch ends it, and the daemon's looking.
    pub fn watch_nearby(&self) -> Result<NearbyWatch, Error> {
        let (told, events) = mpsc::channel(64);
        // Not aborted when the watch is dropped: it then sees its events
        // end and closes the watch's channel first.
        self.runtime.rt.as_ref().ok_or(Error::Closed)?.spawn(v17::nearby::run(self.core.clone(), told));
        Ok(NearbyWatch { events, _runtime: self.runtime.clone() })
    }

    /// Open a pairing window on this client's machine: for 5
    /// minutes, or one pairing. Each machine that dials in is shown with
    /// its code ([`PairingEvent::Code`]), to [`Pairing::confirm`]; a
    /// machine paired is let in as an owner of this one. Dropping the
    /// [`Pairing`] closes the window.
    pub async fn open_pairing(&self) -> Result<Pairing, Error> {
        if self.core.is_daemonless() {
            return Err(Error::NoLocalDaemon);
        }
        self.open_window(|id| ClientMsg::PairOpen { id }).await
    }

    /// As [`Client::open_pairing`], for a machine outside this machine's
    /// networks (`yori pair --anywhere`): the daemon
    /// waits at its home relay while the window lasts, and the
    /// [`Pairing::anywhere`] address is what the other machine pairs with.
    /// Refused by a machine that uses no relay.
    pub async fn open_pairing_anywhere(&self) -> Result<Pairing, Error> {
        if self.core.is_daemonless() {
            return Err(Error::NoLocalDaemon);
        }
        self.open_window(|id| ClientMsg::Relay(yori_proto::relay::RelayAsk::PairOpen { id })).await
    }

    /// A pairing window opened by `open`.
    async fn open_window(&self, open: fn(u64) -> ClientMsg) -> Result<Pairing, Error> {
        let core = self.core.clone();
        let (link, opened) = self.runtime.run(async move { core.pairing(open).await }).await??;
        Ok(Pairing {
            end: PairingEnd::Daemon { link, channel: opened.channel },
            inbox: opened.inbox,
            anywhere: opened.anywhere,
            ends: opened.ends,
            attempt: AtomicU64::new(0),
            chat: session_chat::pairings::PairedLetIn::window(&self.core),
            chat_notice: None,
            _runtime: self.runtime.clone(),
        })
    }

    /// Pair this client's machine with the machine at `address` (a host
    /// name or an IP address, with a port if it isn't 4710, or a `y1:`
    /// address, which goes through its relay), which must
    /// have a window open: its daemon dials it, and
    /// once both people have confirmed the same code, dials it from then on
    /// as one of its owners.
    pub async fn pair(&self, address: &str, with: PairWith) -> Result<Pairing, Error> {
        if let Some(home) = self.core.home_way() {
            let address = address.to_string();
            let started =
                self.runtime.run(async move { crate::home::pairing::start_pair(home, address, with) }).await??;
            return Ok(Pairing {
                end: PairingEnd::Home { answers: started.answers, task: started.task },
                inbox: started.inbox,
                anywhere: None,
                ends: None,
                attempt: AtomicU64::new(0),
                chat: session_chat::pairings::PairedLetIn::dial(&self.core),
                chat_notice: None,
                _runtime: self.runtime.clone(),
            });
        }
        let key = match &with.key {
            Some(k) => {
                Some(*yori_net::PublicKey::parse(k).map_err(|e| Error::NotAnswered(format!("{e:#}")))?.as_bytes())
            }
            None => None,
        };
        let (core, address) = (self.core.clone(), address.to_string());
        let fingerprint = with.fingerprint.map(|f| yori_proto::Fingerprint(f.0));
        let dial = move |id| ClientMsg::PairDial { id, address, key, fingerprint, both: with.both, name: with.name };
        let (link, opened) = self.runtime.run(async move { core.pairing(dial).await }).await??;
        Ok(Pairing {
            end: PairingEnd::Daemon { link, channel: opened.channel },
            inbox: opened.inbox,
            anywhere: opened.anywhere,
            ends: opened.ends,
            attempt: AtomicU64::new(0),
            chat: session_chat::pairings::PairedLetIn::dial(&self.core),
            chat_notice: None,
            _runtime: self.runtime.clone(),
        })
    }
}

/// A watch of the machines nearby ([`Client::watch_nearby`]): what this
/// machine's daemon finds, as it finds it. Dropping it ends the watch.
pub struct NearbyWatch {
    events: mpsc::Receiver<NearbyEvent>,
    _runtime: Arc<Runtime>,
}

impl NearbyWatch {
    /// What the daemon tells next; `None` once nothing more comes (after
    /// `Ended`, or the client has gone).
    pub async fn next(&mut self) -> Option<NearbyEvent> {
        self.events.recv().await
    }
}

enum PairingEnd {
    Daemon { link: Arc<v17::link::Link>, channel: u16 },
    Home { answers: mpsc::UnboundedSender<(u64, bool)>, task: tokio::task::AbortHandle },
}

/// A pairing window, or a pairing with another machine: its events, and
/// the person's answer. Dropping it closes it (a window closes; a dial
/// that hasn't finished records nothing).
pub struct Pairing {
    end: PairingEnd,
    inbox: mpsc::UnboundedReceiver<yori_proto::ServerMsg>,
    /// A window for anywhere: the `y1:` address the other machine pairs
    /// with.
    anywhere: Option<String>,
    /// A window: when it closes by itself.
    ends: Option<std::time::Instant>,
    /// The attempt whose code was shown last (0: none yet): what
    /// `confirm` answers.
    attempt: AtomicU64,
    /// Who is let in on this machine for chat by it ([`session_chat`]).
    pub(crate) chat: session_chat::pairings::PairedLetIn,
    /// A notice to tell next: a machine paired couldn't be remembered.
    pub(crate) chat_notice: Option<PairingEvent>,
    pub(crate) _runtime: Arc<Runtime>,
}

impl Pairing {
    /// A window opened for anywhere ([`Client::open_pairing_anywhere`]):
    /// this machine's `y1:` address, its key at its home relay, as its
    /// daemon wrote it: `yori pair <address>` there pairs with it.
    pub fn anywhere(&self) -> Option<&str> {
        self.anywhere.as_deref()
    }

    /// A window: when it closes by itself unless one pairing closes it
    /// first, by the daemon's own time left as it opened it. `None` for a dial.
    pub fn ends(&self) -> Option<std::time::Instant> {
        self.ends
    }

    /// The next event as the daemon tells it; `None` once nothing more
    /// comes (after `Closed`).
    pub(crate) async fn next_told(&mut self) -> Option<PairingEvent> {
        use yori_proto::{PairEnd, ServerMsg};
        loop {
            let event = match self.inbox.recv().await? {
                ServerMsg::PairCode(c) => {
                    self.attempt.store(c.attempt, Ordering::Relaxed);
                    PairingEvent::Code {
                        peer: PairPeer {
                            name: c.peer.name,
                            user: c.peer.user,
                            fingerprint: Fingerprint(c.peer.fingerprint.0),
                            key: c.peer.key,
                            address: c.peer.address,
                        },
                        both: c.both,
                        code: Code(c.code.0),
                    }
                }
                ServerMsg::PairConfirmed => PairingEvent::PeerConfirmed,
                ServerMsg::PairEnded(PairEnd::Paired { name, fingerprint, let_in_by }) => {
                    PairingEvent::Paired { name, fingerprint: Fingerprint(fingerprint.0), let_in_by }
                }
                ServerMsg::PairEnded(PairEnd::Refused(why)) => PairingEvent::Refused(why),
                ServerMsg::PairClosed { why } => PairingEvent::Closed(why),
                ServerMsg::PairNotice { why } => PairingEvent::Notice(why),
                // `Closed` ends the channel: nothing follows.
                ServerMsg::Closed => return None,
                _ => continue,
            };
            return Some(event);
        }
    }

    /// The person's answer to "does the other screen show the same code?"
    /// for the code shown last ([`PairingEvent::Code`]): only `true` is a
    /// yes. Refused before any code has been shown: an answer is always to
    /// a code the person saw.
    pub fn confirm(&self, yes: bool) -> Result<(), Error> {
        let attempt = self.attempt.load(Ordering::Relaxed);
        if attempt == 0 {
            return Err(Error::NotAnswered("no code has been shown yet: there is nothing to confirm".into()));
        }
        match &self.end {
            PairingEnd::Daemon { link, channel } => link.send_now(*channel, &ClientMsg::PairConfirm { attempt, yes }),
            PairingEnd::Home { answers, .. } => answers.send((attempt, yes)).map_err(|_| Error::Closed),
        }
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        match &self.end {
            PairingEnd::Daemon { link, channel } => link.close_soon(*channel),
            PairingEnd::Home { task, .. } => task.abort(),
        }
    }
}
