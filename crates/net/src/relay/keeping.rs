//! Keeping a listener at its relay: connect to it from
//! the listener's own UDP socket, listen there for the listener's key,
//! and when the relay is lost come back to it, after waits that grow
//! ([`super::backoff`]), for as long as the listener is meant to be
//! there. The log says once that the relay was lost or can't be listened
//! at, and once that it can again. While it is there, its connection to
//! the relay follows it to each new network ([`super::follow`]), so the dials
//! through it go on.
//!
//! Whether a machine should be at a relay at all, and which, is its
//! daemon's to decide: it says so through [`AtRelay`].

use super::backoff::Backoff;
#[cfg(feature = "test-hooks")]
use super::direct::OwnAddresses;
use super::direct::beneath::Beneath;
use super::direct::on_networks::OnNetworks;
use super::listening::ListenSocket;
use super::{Link, Log, Outgoing, Reached, Relay};
use crate::key::DeviceKey;
use crate::quic::moving::sessions::Sessions;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::watch;

/// A listener's place at a relay: where its daemon says which relay it
/// is to be reached through, and sees whether it is
/// ([`crate::quic::Listener::relay`]). For as many holders as need it.
#[derive(Clone)]
pub struct AtRelay {
    kept: Arc<Kept>,
}

impl std::fmt::Debug for AtRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AtRelay").finish_non_exhaustive()
    }
}

struct Kept {
    with: With,
    keeper: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// What keeping a listener at a relay works with.
#[derive(Clone)]
struct With {
    socket: Arc<ListenSocket>,
    /// The endpoint the relay is reached from: on the listener's UDP
    /// socket, beside the listener's own.
    endpoint: quinn::Endpoint,
    key: DeviceKey,
    log: Log,
    /// The sessions the listener accepted: while any waits for its dialer
    /// to come back through the relay, the keeper comes back to it soon.
    sessions: Arc<Sessions>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(keeper) = self.keeper.lock().unwrap().take() {
            keeper.abort();
        }
    }
}

impl AtRelay {
    pub(crate) fn new(
        socket: Arc<ListenSocket>,
        endpoint: quinn::Endpoint,
        key: DeviceKey,
        log: Log,
        sessions: Arc<Sessions>,
    ) -> AtRelay {
        let with = With { socket, endpoint, key, log, sessions };
        AtRelay { kept: Arc::new(Kept { with, keeper: Mutex::new(None) }) }
    }

    /// Be reached through `relay` from now on, in place of any relay it
    /// was at, whose place is given up first ([`AtRelay::leave`]), once the
    /// connections that came through it and still go by it are closed,
    /// saying the listener restarts there (code 3), so their dialers take
    /// the reconnect for a restarting daemon, and their closes have gone
    /// out. Must be called in a tokio runtime.
    pub fn go_to(&self, relay: Arc<dyn Relay>) {
        let old_keeper = self.kept.keeper.lock().unwrap().take();
        let with = self.kept.with.clone();
        with.socket.is_leaving();
        let keeper = tokio::spawn(async move {
            let within = yori_proto::timers::get().let_go_wait;
            with.socket.close_relayed(crate::quic::RESTARTING, within).await;
            let left = with.socket.leaves();
            let since = with.socket.stays_away();
            leave_and_stop(left, old_keeper).await;
            keep(with, relay, since).await;
        });
        *self.kept.keeper.lock().unwrap() = Some(keeper);
    }

    /// Be at no relay from now on, its place there given up: the relay is
    /// told so and forgets it, so whoever dials this machine there finds
    /// nobody listening. First, as on a change of relay, the connections
    /// that came through it and still go by it are closed, saying the
    /// listener restarts there (code 3), and their closes have gone out; one
    /// closed already (the listener stopping) is left as it is. A take-over
    /// under way is waited for first. Resolves once the relay has read it,
    /// within a bound ([`Link::leave`]).
    pub async fn leave(&self) {
        let socket = &self.kept.with.socket;
        socket.is_leaving();
        socket.close_relayed(crate::quic::RESTARTING, yori_proto::timers::get().let_go_wait).await;
        self.gives_up().await;
    }

    /// The listener, whose endpoint is `listener`, is closing and isn't
    /// waited for: stop coming back to the relay, and leave it once every
    /// connection of the listener's has said its last, which goes out
    /// through the relay first. A process that ends at once after leaves
    /// nothing said, so one that stops waits for this itself
    /// ([`crate::quic::ListenerCloser`]).
    pub(crate) fn leave_once_closed(&self, listener: &quinn::Endpoint) {
        self.kept.with.socket.stays_away();
        let (at_relay, listener) = (self.clone(), listener.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            drop(runtime.spawn(async move {
                listener.wait_idle().await;
                at_relay.leave().await;
            }));
        }
    }

    /// Stop coming back to the relay, and give its place there up: what
    /// that comes to, to be awaited. The keeper runs until the place is
    /// given up, so a take-over under way finishes first and the place
    /// isn't left waiting with a transport connection dropped mid-way;
    /// then it stops, and a connection it was making is given up as it is
    /// dropped ([`Unheld`]).
    fn gives_up(&self) -> impl Future<Output = ()> + Send + 'static {
        let reached = self.kept.with.socket.leaves();
        let keeper = self.kept.keeper.lock().unwrap().take();
        leave_and_stop(reached, keeper)
    }

    /// Whether the listener is listening at its relay, now and each time
    /// that changes.
    pub fn listening(&self) -> watch::Receiver<bool> {
        self.kept.with.socket.listening()
    }

    /// The address the relay sees the listener's UDP socket at, while
    /// the listener is at a relay it reached over UDP: what a machine
    /// on the other side of a router is told to try.
    pub fn public_address(&self) -> Option<SocketAddr> {
        self.kept.with.socket.public()
    }

    /// Tests: tell the machines that reach the listener through its
    /// relay the addresses `own` gives, from now on, so they can go direct:
    /// [`OwnAddresses::of_this_process`] until told.
    #[cfg(feature = "test-hooks")]
    pub fn tells(&self, own: OwnAddresses) {
        self.kept.with.socket.paths().tell(own);
    }

    /// The process's networks, as the listener's socket acts on them:
    /// whether they can be read says whether it goes direct
    /// ([`super::SystemNetworks::unreadable`]).
    pub fn networks(&self) -> super::SystemNetworks {
        self.kept.with.socket.paths().networks()
    }
}

/// Give the place `reached` holds up, if the listener had one, then stop
/// `keeper`, which ran until then: a take-over under way finishes first,
/// so the place isn't left waiting with a transport connection dropped
/// mid-way ([`Unheld`]).
async fn leave_and_stop(reached: Option<Reached>, keeper: Option<tokio::task::JoinHandle<()>>) {
    if let Some(reached) = reached {
        reached.leave().await;
    }
    if let Some(keeper) = keeper {
        keeper.abort();
    }
}

/// Keep the listener at `relay` until this is dropped, or the listener
/// has been told to leave or stay away since `since`
/// ([`ListenSocket::stays_away`]).
async fn keep(with: With, relay: Arc<dyn Relay>, since: u64) {
    let host = relay.host().to_string();
    let mut backoff = Backoff::new(yori_proto::timers::get());
    // The log has said the listener isn't at its relay, and not yet
    // that it is again.
    let mut said_it_isnt = false;
    let mut waiting = with.sessions.waiting_changes();
    loop {
        let mut last = Instant::now();
        let wait = match listen_at(&with, relay.as_ref(), since).await {
            Ok(None) => return,
            Ok(Some((link, addresses))) => {
                if said_it_isnt {
                    (with.log)(format!("yori: listening at the relay {host} again"));
                }
                let listening_since = Instant::now();
                stay(&with.socket, link, addresses).await;
                last = Instant::now();
                (with.log)(format!("yori: lost the relay {host}: trying again until it is back"));
                said_it_isnt = true;
                backoff.after_loss(listening_since.elapsed())
            }
            Err(why) => {
                if !said_it_isnt {
                    (with.log)(format!("yori: can't listen at the relay {host}: {why}; trying again until it can"));
                }
                said_it_isnt = true;
                backoff.after_failure()
            }
        };
        let sessions = with.sessions.clone();
        let waits = move || sessions.any_waiting();
        if !super::backoff::due(last.into(), wait, waits, &mut waiting).await {
            return;
        }
    }
}

/// Connect to `relay` and listen there for the listener's key: the
/// connection, and the relay's addresses as found for it. `None`: the
/// listener was told to leave meanwhile. A connection not taken, for
/// either, is given up at the relay.
async fn listen_at(with: &With, relay: &dyn Relay, since: u64) -> Result<Option<(Arc<dyn Link>, Vec<IpAddr>)>, String> {
    // Its pair evaluated before its first send, from where the system
    // sends to the relay.
    let found = crate::address::resolve(relay.host(), relay.port()).await;
    let found = found.map_err(|e| format!("the relay {} has no address: {e:#}", relay.host()))?;
    let addresses: Vec<IpAddr> = found.iter().map(SocketAddr::ip).collect();
    if !with.socket.filter().evaluate(&addresses).await {
        return Err("no way to the relay from here holds the send rule".into());
    }
    let networks = with.socket.paths().networks();
    let from = Outgoing::filtered(&with.endpoint, with.socket.filter());
    let reached = relay.connect(&from, &with.key, &networks).await.map_err(|e| format!("{e:#}"))?;
    let unheld = Unheld(Some(reached));
    unheld.link().listen().await?;
    with.socket.paths().reaches_relay(relay.host());
    let link = unheld.link().clone();
    match with.socket.listens_at(unheld.hand_over(), since) {
        Ok(()) => Ok(Some((link, addresses))),
        Err(not_taken) => {
            drop(Unheld(Some(not_taken)));
            Ok(None)
        }
    }
}

/// A connection to the relay the keeper made and hasn't handed to the
/// listener: dropped before it is (its listening refused, the keeper
/// stopped meanwhile), its place is given up, not left waiting for a
/// take-over nobody will make.
struct Unheld(Option<Reached>);

impl Unheld {
    // The connection is there until `hand_over` takes it, which takes
    // `self` with it: the `expect`s can't fail.
    fn link(&self) -> &Arc<dyn Link> {
        &self.0.as_ref().expect("held until handed over").link
    }

    fn hand_over(mut self) -> Reached {
        self.0.take().expect("handed over once")
    }
}

impl Drop for Unheld {
    fn drop(&mut self) {
        let (Some(reached), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current()) else { return };
        drop(runtime.spawn(reached.leave()));
    }
}

/// Stay at the relay on `link` until the connection is over, following
/// the listener to each new network meanwhile, from where the system sends
/// to one of `addresses`, the relay's (of every family it has: a take-over
/// may go by another than the connection did).
async fn stay(socket: &Arc<ListenSocket>, link: Arc<dyn Link>, addresses: Vec<IpAddr>) {
    let beneath: Arc<dyn Beneath> = socket.clone();
    let told = super::follow::Told { networks: OnNetworks::of(&beneath), unanswered: socket.unanswered() };
    let now = link.relay_address().map(|relay| relay.ip());
    let relay = now.into_iter().chain(addresses).collect();
    let own = super::follow::own_socket::OwnSocket { link, filter: socket.filter().clone(), relay };
    let following = super::follow::follow(told, Arc::new(own));
    tokio::select! {
        () = lost(socket) => {}
        () = following => {}
    }
}

/// Resolves once the listener's connection to its relay is over.
async fn lost(socket: &ListenSocket) {
    loop {
        socket.lost().await;
        // Told of an earlier connection's end, with this one still up.
        if !socket.is_at_relay() {
            return;
        }
    }
}
