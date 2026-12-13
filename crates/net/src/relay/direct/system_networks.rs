//! The process's networks: one view of this
//! machine's networks for each process. Its looks read the networks
//! ([`reading`]), number each interface's epochs from one counter and
//! settle them ([`epochs`]), and publish what places and the listener act
//! on ([`snapshot`]); what the system says only wakes a look
//! ([`hearing`], [`looks`]).
//!
//! It is one view of one machine, so a process has one: its entry point
//! (the daemon, `yori`, the app) makes it and gives it to its dialers and
//! listener ([`SystemNetworks`]); a test gives its own, or none, and a
//! socket given none, or a test's listed addresses, has one of its own.
//! Nothing is opened until something first needs the looks, and they go
//! on for as long as anything holds them.

pub(crate) mod carrier;
pub(crate) mod epochs;
pub(crate) mod fingerprint;
pub(crate) mod hearing;
pub(crate) mod held;
mod lan;
pub(crate) mod looks;
pub(crate) mod nat64;
pub(crate) mod reading;
pub(crate) mod routes;
pub(crate) mod settle;
pub(crate) mod snapshot;
mod synthesis;

use crate::relay::Log;
use hearing::Hearing;
use looks::Looks;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;

/// This machine's networks, for one process: made once by whoever owns the
/// process and given to its dialers ([`crate::quic::Dialer::hearing`]) and its
/// listener ([`crate::quic::Listener::bind`]). Clones share it. Where the
/// system can't be heard, its looks go by their own timer alone, and where it
/// can't be read the process goes through its relays alone until it can
/// ([`SystemNetworks::unreadable`]); why is said once through the log it
/// was made with.
#[derive(Clone)]
pub struct SystemNetworks(Arc<Shared>);

/// Handle that wakes when the machine's networks change, keeping the network
/// watcher alive until dropped.
pub struct NetworkChanges {
    _looks: Arc<Looks>,
    rx: watch::Receiver<u64>,
}

impl NetworkChanges {
    /// Wait until the next network snapshot differs from the previous one.
    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.rx.changed().await
    }
}

impl std::fmt::Debug for SystemNetworks {
    /// Never waits.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let looking = self.0.looks.try_lock().map(|looks| looks.strong_count() > 0).unwrap_or(true);
        f.debug_struct("SystemNetworks").field("looking", &looking).finish()
    }
}

/// What every clone of a handle shares.
pub(super) struct Shared {
    say: Log,
    source: Source,
    /// The looks, while anything holds them.
    looks: Mutex<Weak<Looks>>,
    said: SaidOnce,
    /// The last look couldn't read the networks: told to whoever follows
    /// it as it changes ([`SystemNetworks::unreadable_changes`]).
    unreadable: watch::Sender<bool>,
    /// Incremented whenever a look sees a new network snapshot.
    changes: watch::Sender<u64>,
    /// Each interface's NAT64 prefix, for its epoch.
    nat64: Mutex<nat64::Prefixes>,
}

/// Where the networks are read from.
enum Source {
    /// The operating system's.
    System,
    /// A test's listed addresses, one interface
    /// ([`crate::relay::TEST_ADDRESSES_VAR`]).
    Listed(PathBuf),
    /// A test's own readings and routes.
    #[cfg(test)]
    Given { read: Box<dyn Fn() -> std::io::Result<reading::Reading> + Send + Sync>, routes: Arc<dyn routes::Routes> },
}

/// What has been said once and holds until it changes.
#[derive(Default)]
struct SaidOnce {
    /// The system can't be heard, and hasn't been since.
    unheard: AtomicBool,
    /// A hearing stopped, and none has lasted since.
    failed: AtomicBool,
}

impl SystemNetworks {
    /// This machine's networks, saying through `say` what the log should
    /// (each change of network, and why they can't be heard or read).
    pub fn new(say: Arc<dyn Fn(String) + Send + Sync>) -> SystemNetworks {
        SystemNetworks::of(Source::System, say)
    }

    /// A test's listed addresses in `file`, as one interface.
    pub(crate) fn listed(file: PathBuf, say: Log) -> SystemNetworks {
        SystemNetworks::of(Source::Listed(file), say)
    }

    /// Tests: networks read from the addresses `file` lists, as one
    /// interface ([`crate::relay::TEST_ADDRESSES_VAR`]): one that can't be
    /// read is as networks that can't be.
    #[cfg(feature = "test-hooks")]
    pub fn listed_in(file: PathBuf, say: Arc<dyn Fn(String) + Send + Sync>) -> SystemNetworks {
        SystemNetworks::listed(file, say)
    }

    fn of(source: Source, say: Log) -> SystemNetworks {
        let (looks, said, nat64) = (Mutex::new(Weak::new()), SaidOnce::default(), Mutex::default());
        let unreadable = watch::channel(false).0;
        let changes = watch::channel(0).0;
        SystemNetworks(Arc::new(Shared { say, source, looks, said, unreadable, changes, nat64 }))
    }

    /// Whether the last look couldn't read this machine's networks (the
    /// owner's answer of 2026-11-24): then direct paths are off,
    /// the process goes through its relays alone, from sockets whose
    /// source the system chooses, telling no address and pinging none, and
    /// a move is noticed only when a relay stops answering. False while
    /// nothing has looked: the process looks once it goes through a relay.
    pub fn unreadable(&self) -> bool {
        *self.0.unreadable.borrow()
    }

    /// [`SystemNetworks::unreadable`] now, and each time it changes.
    pub fn unreadable_changes(&self) -> watch::Receiver<bool> {
        self.0.unreadable.subscribe()
    }

    /// Wake whenever the machine's network interfaces or reachability change.
    /// Keeps the OS network watcher alive while the returned handle is held.
    pub fn watch_changes(&self) -> NetworkChanges {
        let looks = self.looks();
        let rx = self.0.changes.subscribe();
        NetworkChanges { _looks: looks, rx }
    }

    /// Whether `ip` is on one of this machine's local networks: a private
    /// address on the subnet of an address of one of its interfaces, as the
    /// system lists them now. Not when they can't be read:
    /// nothing is guessed. Reads them afresh, off the async threads, so it
    /// is asked once for a path, not for every look at it.
    pub async fn on_a_lan(&self, ip: IpAddr) -> bool {
        let shared = self.0.clone();
        let read = tokio::task::spawn_blocking(move || shared.source.read()).await;
        match read {
            Ok(Ok(reading)) => lan::on_a_lan(ip, &reading.addresses),
            Ok(Err(_)) | Err(_) => false,
        }
    }

    /// The looks: those under way, or begun now. Must be called in a
    /// tokio runtime.
    pub(crate) fn looks(&self) -> Arc<Looks> {
        let mut kept = self.0.looks.lock().unwrap();
        if let Some(looks) = kept.upgrade() {
            return looks;
        }
        let hearing = match self.0.source {
            Source::System => Hearing::Unheard,
            _ => Hearing::Never,
        };
        let looks = Looks::begin(self.0.clone(), hearing);
        *kept = Arc::downgrade(&looks);
        looks
    }

    /// Tests: once a look begun after this is asked is done, the send
    /// rule evaluated at it for every socket's pairs and what it cuts cut:
    /// what a test records as when the networks it changed were seen.
    pub async fn looked_again(&self) {
        let looks = self.looks();
        looks.look_now_for(looks.done()).done().await;
    }
}

#[cfg(test)]
impl SystemNetworks {
    /// Networks a test reads with `read`, whose routes are `routes`,
    /// hearing `said`.
    pub(crate) fn given(
        read: impl Fn() -> std::io::Result<reading::Reading> + Send + Sync + 'static,
        routes: Arc<dyn routes::Routes>,
        said: tokio::sync::watch::Receiver<hearing::Said>,
        say: Log,
    ) -> (SystemNetworks, Arc<Looks>) {
        let networks = SystemNetworks::of(Source::Given { read: Box::new(read), routes }, say);
        let looks = Looks::begin(networks.0.clone(), Hearing::told_by(said));
        *networks.0.looks.lock().unwrap() = Arc::downgrade(&looks);
        (networks, looks)
    }
}
