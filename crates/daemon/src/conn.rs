//! A connection as the daemon keeps it: who it is and what its grant gives,
//! its channels and what each carries, and its `Looking` reports bounded.

use crate::connection::FLUSH;
use crate::credit::Credit;
use crate::grant::{Grant, MadeFrom, Peer, Starter};
use crate::key_changing::ChangingKeys;
use crate::served::Hangup;
use crate::task_guard::TaskGuard;
use crate::terminal::Terminal;
use crate::{flush_wait, invites, session, terminal, transfer};
use anyhow::{Context as _, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{mpsc, watch};
use yori_net::PublicKey;
use yori_proto::{self as proto, MAX_CHANNELS, Role, ServerMsg};

/// A connection the trust store let in.
#[derive(Clone)]
pub(crate) struct TrustedConn {
    pub(crate) key: PublicKey,
    pub(crate) conn: Conn,
    /// Set once the connection has been served to its end.
    pub(crate) ended: watch::Receiver<bool>,
    /// Where it is, and its round trip, when it came over the network.
    pub(crate) path: Option<yori_net::quic::Path>,
}

/// One connection, as its reader (a terminal's messages) and its worker
/// (requests) both see it.
#[derive(Clone)]
pub(crate) struct Conn {
    pub(crate) id: u64,
    pub(crate) checked_paste: Arc<crate::request::agent_handover::cancellation::ConnectionPaste>,
    /// The keys whose trust is being changed now ([`Daemon::changing_key`]).
    pub(crate) changing_keys: ChangingKeys,
    pub(crate) name: String,
    /// The capabilities its client's hello listed (none in legacy): new
    /// behaviour is used only where it listed the capability it came with.
    pub(crate) capabilities: Arc<[String]>,
    /// What its transport granted it: every request is decided by this.
    pub(crate) grant: Grant,
    /// Who it is, as its transport proved it.
    pub(crate) peer: Peer,
    pub(crate) out: mpsc::Sender<(u16, ServerMsg)>,
    /// Its open channels, by number (1 to [`MAX_CHANNELS`]): terminals
    /// attached, and transfers. A channel whose terminal (or transfer)
    /// ended stays here, sending nothing, until the client closes it: only
    /// then may its number go to another, so nothing the client sent for
    /// the old one reaches the new one. Only the worker opens them, and
    /// both close them; held briefly, never across an `.await`, and before
    /// any terminal's lock.
    pub(crate) channels: Arc<Mutex<BTreeMap<u16, Channel>>>,
    /// This connection asked for a handover that was done:
    /// [`ASKED_NOTHING`], [`ASKED_HANDOVER`], or the round of a handover in
    /// place (`Daemon::in_place_round`, from 1).
    pub(crate) handed_over: Arc<AtomicU64>,
    /// The sender of its subscription's events, if it subscribed.
    pub(crate) subscription: Arc<Mutex<Option<TaskGuard>>>,
    /// Set when the daemon closes it, saying how.
    pub(crate) hangup: Arc<watch::Sender<Option<Hangup>>>,
    /// Who waits for its writer to have written everything queued before
    /// a mark ([`Conn::flushed`]), by the mark's token.
    pub(crate) flushes: Arc<Mutex<BTreeMap<u64, tokio::sync::oneshot::Sender<()>>>>,
    /// The `Looking` reports it sent, bounded.
    pub(crate) looking: Arc<Mutex<LookingGate>>,
    /// Where it was made from: from inside a terminal, its
    /// grant and person are that terminal's starter's.
    pub(crate) caller: MadeFrom,
}

/// One connection's `Looking` reports: at most
/// [`proto::LOOKING_PER_SECOND`] taken in any second; one past them waits,
/// the latest for each channel winning, and is taken once the second has
/// passed. A report decides nothing, so this only bounds the work (and
/// the presences sent) one connection can cause.
#[derive(Default)]
pub(crate) struct LookingGate {
    /// When each report taken in the last second was.
    pub(crate) taken: std::collections::VecDeque<std::time::Instant>,
    /// Reports waiting, by channel: the latest of each, with the terminal
    /// it was for (a channel's number can go to another terminal).
    pub(crate) waiting: BTreeMap<u16, (Weak<Terminal>, bool)>,
    /// A timer takes what waits once there's room: set while one runs,
    /// cleared by it, under this lock, only once nothing waits.
    pub(crate) timing: bool,
    pub(crate) timer: Option<TaskGuard>,
}

impl LookingGate {
    /// Forget what was taken more than a second (`looking_period` in
    /// [`proto::timers`]) before `now`.
    fn forget_before(&mut self, now: std::time::Instant) {
        let period = proto::timers::get().looking_period;
        while self.taken.front().is_some_and(|t| now.duration_since(*t) >= period) {
            self.taken.pop_front();
        }
    }

    /// There's room for one more report at `now` (nothing waiting before it).
    pub(crate) fn room(&mut self, now: std::time::Instant) -> bool {
        self.forget_before(now);
        self.taken.len() < proto::LOOKING_PER_SECOND
    }
}

/// One channel open on a connection: a terminal attached, or a transfer.
pub(crate) struct Channel {
    pub(crate) lane: Lane,
    /// What the daemon may still send on it.
    pub(crate) credit: Arc<Credit>,
    /// Passes the terminal's events on, within the credit, or runs the
    /// transfer: stopped when the channel closes (which cancels a transfer
    /// that hasn't ended). Started once the first message is on its way.
    pub(crate) _task: Option<TaskGuard>,
}

/// What a channel carries.
pub(crate) enum Lane {
    Terminal(Arc<Terminal>),
    /// An exec, a read, a write or a put ([`transfer`]); an upload's end
    /// for the reader, where its `Data` goes.
    Transfer(Option<transfer::Uploading>),
    /// Being closed by the daemon (its session taken away): the number is
    /// held until its `Closed` is queued ([`Conn::close_session`]).
    Closing,
    /// A pairing window or a pairing with another machine:
    /// where the person's answer goes, with the attempt it answers.
    Pairing(mpsc::Sender<(u64, bool)>),
    /// An invite this connection confirms joins with: it
    /// stops waiting when the channel closes.
    Invite(invites::WaitGuard),
    /// A watch of the machines nearby:
    /// its task tells them, and ends when the channel closes.
    Nearby,
    /// A watch of a session's chat: its task passes what
    /// is held for the connection's device, and ends when the channel
    /// closes.
    Chat,
}

impl Channel {
    /// The terminal attached on it, if it is a terminal's.
    pub(crate) fn terminal(&self) -> Option<&Arc<Terminal>> {
        match &self.lane {
            Lane::Terminal(t) => Some(t),
            Lane::Transfer(_) | Lane::Closing | Lane::Pairing(_) | Lane::Invite(_) | Lane::Nearby | Lane::Chat => None,
        }
    }
}

impl Conn {
    /// Its client's hello listed `capability`.
    pub(crate) fn listed(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|listed| listed == capability)
    }

    /// Its role in `t`'s session. Only ever asked of a terminal it was
    /// let see, so never refused in practice; the grant still decides.
    pub(crate) fn role_in(&self, t: &Terminal) -> Result<Role> {
        self.grant.role_in(t.session()).context("no grant for that session")
    }

    /// Who it subscribes as, and is told a session's listing as.
    pub(crate) fn subscriber(&self) -> crate::events::Subscriber {
        let (id, grant, person, device) = (self.id, self.grant.clone(), self.person(), self.peer.fingerprint());
        let reads_ports = self.listed(proto::capability::PORTS);
        let reads_mic = self.listed(proto::capability::MIC);
        crate::events::Subscriber { id, grant, person, device, reads_ports, reads_mic }
    }

    /// As a session's history names it: its name and
    /// fingerprint, and whether it is of the machine's owners.
    pub(crate) fn told(&self) -> proto::Person {
        proto::Person {
            name: self.name.clone(),
            fingerprint: self.peer.fingerprint(),
            you: self.grant.owns_machine(),
            this_device: false,
        }
    }

    /// As a member with `role`: its name and fingerprint.
    pub(crate) fn who(&self, role: Role) -> terminal::Who {
        terminal::Who { name: self.name.clone(), fingerprint: self.peer.fingerprint(), role, person: self.person() }
    }

    /// What it is told when what it asked for fails with `e` (request
    /// `id`, if it had one): a value where the daemon has one
    /// ([`terminal::Told`]), else the daemon's words.
    pub(crate) fn refused(&self, id: Option<u64>, e: &anyhow::Error) -> ServerMsg {
        let words = || ServerMsg::Error { id, message: format!("{e:#}") };
        let Some(told) = e.downcast_ref::<terminal::Told>() else { return words() };
        match (told, id) {
            (terminal::Told::NotNow { by, seconds }, Some(id)) => {
                let refusal = proto::Refusal::NotNow { by: by.told(self.person()), seconds: *seconds };
                ServerMsg::Refused { id, refusal }
            }
            (terminal::Told::InputStopped { .. }, None) => ServerMsg::Notice(proto::Notice::InputStopped),
            (terminal::Told::InputRefusedOnce { .. }, None) => ServerMsg::Notice(proto::Notice::InputRefusedOnce),
            _ => words(),
        }
    }

    /// Who the terminals it starts are started by.
    pub(crate) fn starter(&self) -> Starter {
        self.peer.starter()
    }

    /// The person it is, as driving counts people (D26): this machine's
    /// owners (its grant is the machine's), else a member by the key it
    /// proved, else (in-process members, tests) a person of its own.
    pub(crate) fn person(&self) -> terminal::Person {
        match self.peer {
            _ if self.grant.owns_machine() => terminal::Person::Owner,
            Peer::Key { key, .. } => terminal::Person::Key(*key.as_bytes()),
            Peer::ThisMachine => terminal::Person::Connection(self.id),
        }
    }

    /// The key it proved and its grant, for whether it may drive now; none
    /// for this machine's own socket, which proves no key.
    pub(crate) fn keyed(&self) -> Option<terminal::Keyed> {
        let Peer::Key { key, .. } = self.peer else { return None };
        let key = *key.as_bytes();
        let (hangup, changing) = (self.hangup.clone(), self.changing_keys.clone());
        // Never drives once the daemon is closing it, nor starts driving
        // while what its key is trusted with is being changed.
        let closing = Arc::new(move || hangup.borrow().is_some());
        let changing = Arc::new(move || changing.lock().unwrap().contains(&key));
        Some(terminal::Keyed { key, grant: self.grant.clone(), closing, changing })
    }

    /// Wait until its writer has written everything queued so far: whether
    /// it did within [`flush_wait`].
    pub(crate) async fn flushed(&self) -> bool {
        let (done, written) = tokio::sync::oneshot::channel();
        let token = session::random_id();
        self.flushes.lock().unwrap().insert(token, done);
        let marked = self.out.send((FLUSH, ServerMsg::Done { id: token })).await.is_ok();
        let flushed = marked && matches!(tokio::time::timeout(flush_wait(), written).await, Ok(Ok(())));
        self.flushes.lock().unwrap().remove(&token);
        flushed
    }

    /// Close `channel`, if it is open: detach its terminal (it stops
    /// watching it, and driving it if it did), or cancel its transfer if it
    /// hasn't ended.
    pub(crate) fn close(&self, channel: u16) {
        // A report waiting for it is forgotten with it.
        self.looking.lock().unwrap().waiting.remove(&channel);
        let closed = self.channels.lock().unwrap().remove(&channel);
        if let Some(t) = closed.as_ref().and_then(Channel::terminal) {
            t.unwatch(self.id);
        }
    }

    /// The lowest channel number free, or why there is none.
    pub(crate) fn free_channel(&self) -> Result<u16> {
        let channels = self.channels.lock().unwrap();
        (1..=MAX_CHANNELS)
            .find(|n| !channels.contains_key(n))
            .with_context(|| format!("at most {MAX_CHANNELS} channels can be open on one connection: close one first"))
    }

    /// The terminals attached on its channels.
    pub(crate) fn attached(&self) -> Vec<Arc<Terminal>> {
        self.channels.lock().unwrap().values().filter_map(|c| c.terminal().cloned()).collect()
    }

    /// The sessions of the terminals attached on its channels.
    pub(crate) fn attached_sessions(&self) -> BTreeSet<u64> {
        self.channels.lock().unwrap().values().filter_map(|c| c.terminal().map(|t| t.session())).collect()
    }

    /// Close every channel whose terminal `which` picks (`Leave`: those of
    /// one session), those whose terminal ended included: the numbers it
    /// closed, each free again once the caller has sent its `Closed`.
    pub(crate) fn close_where(&self, which: impl Fn(&Terminal) -> bool) -> Vec<u16> {
        let closed: Vec<(u16, Channel)> = {
            let mut channels = self.channels.lock().unwrap();
            let numbers: Vec<u16> =
                channels.iter().filter(|(_, c)| c.terminal().is_some_and(|t| which(t))).map(|(n, _)| *n).collect();
            numbers.into_iter().filter_map(|n| channels.remove(&n).map(|c| (n, c))).collect()
        };
        closed
            .into_iter()
            .map(|(n, c)| {
                if let Some(t) = c.terminal() {
                    t.unwatch(self.id);
                }
                n
            })
            .collect()
    }

    /// Close every channel as it ends: whether it dropped or the daemon
    /// closed it, nothing is held for it (D26).
    pub(crate) fn close_all(&self) {
        let all = std::mem::take(&mut *self.channels.lock().unwrap());
        self.looking.lock().unwrap().waiting.clear();
        for c in all.into_values() {
            if let Some(t) = c.terminal() {
                t.unwatch(self.id);
            }
        }
    }
}
