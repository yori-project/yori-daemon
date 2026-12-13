//! Pairing: pairing windows, the two sides of
//! a pairing, and the machines nearby.
//!
//! **A window** (`PairOpen`) is opened here by an Owner of this machine, on
//! a channel of its own, for [`WINDOW`] or one pairing, whichever ends
//! first; only one is open at a time. While it is, the daemon listens on
//! the network and takes `yori-pair` connections, each through the
//! limits first: one attempt at a time (another dialer is told
//! another pairing is in progress), at most one from a source address per
//! [`Config::pair_spacing`](crate::Config::pair_spacing) (10 s), and a
//! machine's own key never. Each attempt runs the exchange
//! ([`yori_net::pair`]), shows the code to the window's client, and needs
//! both people's yes within 2 minutes; then the dialer is recorded as a
//! device (`added: pair`), told `Paired`, and the window closes. Three
//! attempts refused or failed close it too, as do ten that reached the
//! exchange and showed no code (`unfinished.rs`), and only an Owner opens
//! another: nothing is locked for longer, so nothing a stranger does locks
//! an owner out (the local socket can always open the next window, and the
//! machine's devices connect on `yori` as ever, which these limits never
//! touch). Without a window, `yori-pair` is refused at once.
//!
//! **Dialing** (`PairDial`): this daemon dials the machine at an address
//! with this machine's key (expecting a key if one was given), runs the
//! same exchange as the dialer, shows the code, and once both said yes and
//! the other side said `Paired`, records it as a machine this home dials as
//! one of its owners. With `both`, each side also records the other the
//! other way round.
//!
//! Nothing is recorded on either side unless both people said yes. The
//! code reaches only the person's client (`PairCode`), never the log. No
//! lock is held across a write the other end controls: the window's state
//! is changed under its lock and every message to a peer or a client is
//! sent after letting go.

mod accept;
mod asking;
mod at;
mod dial;
mod greeting;
mod letter;
mod nearby;
mod unfinished;
mod window;

use crate::{Conn, Daemon};
use anyhow::{Result, anyhow, bail};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Weak;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
// What is said when no window is open: with no invite live, before a
// connection is read, so a joiner says it in invite words.
use yori_net::pair::{self, Hello, Wire};
use yori_net::quic::{Connection, Source, Timers};
use yori_net::relay::KeyAddress;
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{PairingInfo, ServerMsg};

/// How long a pairing window stays open.
pub const WINDOW: Duration = Duration::from_secs(300);

/// A window closes after this many attempts refused or failed.
pub const FAILURES: u32 = 3;

/// The most source addresses remembered for the spacing at once: past
/// that a new one is turned away until one is forgotten.
const MAX_RECENT: usize = 1024;

/// How long a connection whose pairing ended has to close by itself
/// (having read the last message) before it is closed here: 2 s
/// (`served_close_wait` in [`yori_proto::timers`]).
fn close_wait() -> Duration {
    yori_proto::timers::get().served_close_wait
}

/// The pairing windows' state: at most one window, and when each source
/// address last began an attempt.
#[derive(Default)]
pub(crate) struct Pairings {
    window: Option<Window>,
    recent: BTreeMap<Source, std::time::Instant>,
    serials: u64,
}

impl Pairings {
    pub(crate) fn window_open(&self) -> bool {
        self.window.is_some()
    }

    /// A window is open for someone outside this machine's networks.
    pub(crate) fn window_for_anywhere(&self) -> bool {
        self.window.as_ref().is_some_and(|window| window.anywhere)
    }
}

/// An open window: until when, whether an attempt is in progress, and
/// where an arriving connection goes (its task's).
struct Window {
    serial: u64,
    until: std::time::Instant,
    busy: bool,
    unfinished: unfinished::Unfinished,
    /// Opened for someone outside this machine's networks.
    anywhere: bool,
    arrivals: mpsc::Sender<Arriving>,
    /// What the window's client is told of attempts turned away (a few
    /// wait at most; more are dropped).
    notices: mpsc::Sender<String>,
    /// The device whose client opened it (this machine's own on its own
    /// socket or from inside a terminal here: [`crate::grant::Peer::letter_device`]):
    /// who lets a dialer in, named to it in `Paired`.
    opened_by: PublicKey,
}

/// A `yori-pair` connection for the window: with its stream and `Hello`
/// already read when joining shared the port and read them first (the dialer
/// says what it is for), else fresh.
pub(crate) struct Arriving {
    conn: Connection,
    read: Option<(Wire, Hello)>,
    /// When it arrived: the one budget before its code runs from then,
    /// whoever read it first.
    since: Instant,
    /// Where it came from as its limits were checked: what it is counted
    /// against, wherever its connection moves meanwhile.
    source: Source,
}

/// What becomes of a `yori-pair` connection that arrives.
enum Arrival {
    Refuse(String),
    TurnAway(String),
    /// Turned away while another pairing is under way here.
    Busy,
}

/// Ends the window it guards when dropped: its task ended, by itself or
/// because its channel closed or its connection ended.
struct WindowGuard {
    daemon: Weak<Daemon>,
    serial: u64,
}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.upgrade() {
            d.end_window(self.serial);
        }
    }
}

/// Where a pairing channel's messages go, and its number.
#[derive(Clone)]
struct Telling {
    out: mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
}

impl Telling {
    /// Tell the client, waiting at most as long as the people may: a client
    /// that doesn't read is given up on, and the pairing with it.
    async fn tell(&self, msg: ServerMsg) -> Result<()> {
        match tokio::time::timeout(pair::people_time(), self.out.send((self.channel, msg))).await {
            Ok(Ok(())) => Ok(()),
            _ => bail!("the client that asked to pair isn't there any more"),
        }
    }

    /// Tell the client within [`pair::message_time`] (a code: the people's time
    /// runs from when it is shown, so it must be shown at once or not at
    /// all).
    async fn tell_soon(&self, msg: ServerMsg) -> Result<()> {
        match tokio::time::timeout(pair::message_time(), self.out.send((self.channel, msg))).await {
            Ok(Ok(())) => Ok(()),
            _ => bail!("the client that asked to pair didn't take the code in time"),
        }
    }

    /// Tell the client if it can be told at once (a courtesy: the other
    /// side said yes).
    fn tell_now(&self, msg: ServerMsg) {
        let _ = self.out.try_send((self.channel, msg));
    }
}

impl Daemon {
    /// Tell the open window's owner `why`, if a window is open (a few wait
    /// at most; more are dropped).
    pub(crate) fn tell_window(&self, why: String) {
        let notices = self.pairings.lock().unwrap().window.as_ref().map(|w| w.notices.clone());
        if let Some(n) = notices {
            let _ = n.try_send(why);
        }
    }

    /// Someone may be let in over the network now: the trust store says so,
    /// or a pairing window is open.
    pub(crate) fn someone_to_let_in(&self) -> bool {
        self.identity.has_someone_to_let_in() || self.pairings.lock().unwrap().window_open()
    }

    /// This machine's key, or why networking is off.
    fn pairing_key(&self) -> Result<DeviceKey> {
        self.identity.device_key().map_err(|why| anyhow!("{why}"))
    }

    /// The user this daemon runs as.
    fn user(&self) -> String {
        std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "this machine's user".into())
    }

    /// Where this machine may be dialed, as it tells a machine it pairs with:
    /// the addresses `listen` names (but loopback), with its port; none when
    /// it listens everywhere (it doesn't know its addresses), and none on
    /// the harness's LAN.
    fn reported_addresses(&self) -> Vec<String> {
        use crate::settings::Listen;
        if self.config.lan.is_test() || self.config.any_port {
            return Vec::new();
        }
        let network = &self.identity.settings().network;
        match &network.listen {
            Listen::On(ips) => ips
                .iter()
                .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
                .map(|ip| SocketAddr::new(*ip, network.port).to_string())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn pairing_info(&self, window: Option<Duration>, anywhere: Option<KeyAddress>) -> Result<PairingInfo> {
        let key = self.identity.key_info()?;
        Ok(PairingInfo {
            name: key.name,
            fingerprint: key.fingerprint,
            window_secs: window.map(|w| u32::try_from(w.as_secs()).unwrap_or(u32::MAX)),
            anywhere: anywhere.map(|address| address.to_string()),
        })
    }

    /// The timers a connection this daemon dials runs with, a pairing's
    /// or a forward's: this machine's.
    pub(crate) fn dial_timers(&self) -> Timers {
        let n = &self.identity.settings().network;
        Timers { idle_timeout: n.idle_timeout, keepalive: n.keepalive }
    }
}

/// A fresh, random attempt id: an answer names the attempt it answers, so
/// one typed before a code was shown (or for another) never counts.
fn attempt_id() -> Result<u64> {
    let n = pair::nonce()?;
    let b: [u8; 8] = n.expose()[..8].try_into().expect("8 bytes");
    Ok(u64::from_le_bytes(b) | 1)
}

/// The person's answer to `attempt`: any answer for another attempt (typed
/// ahead, or late for the one before) is passed over. No answer (the
/// channel closed) is a no.
async fn answer_to(answers: &mut mpsc::Receiver<(u64, bool)>, attempt: u64) -> bool {
    while let Some((answered, yes)) = answers.recv().await {
        if answered == attempt {
            return yes;
        }
    }
    false
}

/// Refused unless `conn` is an owner of this machine: only an owner
/// opens a pairing window on it.
pub(crate) fn pairing_owner_only(conn: &Conn) -> Result<()> {
    if !conn.grant.owns_machine() {
        bail!("only an owner of this machine can open a pairing window on it");
    }
    Ok(())
}
