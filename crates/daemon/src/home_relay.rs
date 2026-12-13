//! This machine and its home relay: the one
//! relay it is reached through, `network.relay` in `config.toml`.
//!
//! The daemon is at its home relay only while it listens on the network
//! and someone needs the relay to reach it: a key it lets in reaches it
//! through the relay (it paired or joined through it, or its owner
//! turned the relay on for it), a live invite is for someone outside its
//! networks, or a pairing window was opened for one. A daemon that lets
//! nobody in, or only people on its own networks, is at no relay, and
//! nothing of it is there. `network.relay = "off"` keeps it from being
//! at any relay whatever the trust store says: it is reachable through
//! none. Dialing other machines through theirs stays each machine's own
//! toggle in this home.
//!
//! Each owner's client on another machine is told the home relay as it
//! connects (`HomeRelay`), so the home that dials this machine keeps
//! where it is reached current. A `network.relay` that can't be read is
//! at no relay and told as nothing, never as none.

pub(crate) mod picker;
mod select;
mod set;

use crate::settings::HomeRelay;
use crate::{Conn, Daemon, TaskGuard, identity, log};
use anyhow::{Result, anyhow, bail};
use std::sync::{Arc, Weak};
use tokio::sync::{mpsc, watch};
use yori_net::PublicKey;
use yori_net::quic::Remote;
use yori_net::relay::{AtRelay, KeyAddress, RelayAddress};
use yori_net::trust::Trust;
use yori_proto::relay::MachineRelayChange;
use yori_proto::{self as proto, ServerMsg};
use yori_relay_client::RelayAt;

/// What is said when something needs a relay and this machine uses none.
const NO_RELAY: &str = "this machine uses no relay: `network.relay = \"off\"` in its config.toml";

/// What is said when something needs a relay and none is set.
const NO_RELAY_SET: &str = "this machine has no relay yet: Yori's hosted relay has no name yet, so set `network.relay` \
                            in its config.toml to a relay (one you run with `yori-relay`) to be reached from anywhere";

/// What is said when hosted relays are configured but none has answered yet.
const NO_RELAY_PROBING: &str =
    "still measuring latency to Yori's hosted relays (or offline); try again once a region is reachable";

/// What is said when something needs a relay and what this machine's
/// `config.toml` says of its relay can't be read.
const RELAY_UNREADABLE: &str = "this machine's `network.relay` in its config.toml can't be read: it uses no relay \
                                until it is fixed (its log says why)";

/// A change to what this home keeps of a machine's relay.
#[derive(Clone)]
enum Change {
    Home(Result<RelayAddress, proto::relay::NoRelay>),
    Dial(bool),
    Told(Vec<String>),
}

impl Change {
    /// What a client asked for, its relay read.
    fn read(asked: MachineRelayChange) -> Result<Change> {
        Ok(match asked {
            MachineRelayChange::Home(Ok(relay)) => Change::Home(Ok(RelayAddress::parse(&relay)?)),
            MachineRelayChange::Home(Err(why)) => Change::Home(Err(why)),
            MachineRelayChange::Dial(on) => Change::Dial(on),
            MachineRelayChange::Told(addresses) => Change::Told(addresses),
        })
    }

    /// Make it to machine `key` in `trust`: whether it changed anything.
    fn apply(self, trust: &mut Trust, key: &PublicKey) -> Result<bool> {
        match self {
            Change::Home(relay) => trust.machine_relay_is(key, relay.map_err(Some)),
            Change::Dial(on) => trust.dial_through_relay(key, on),
            Change::Told(addresses) => trust.machine_told(key, &addresses),
        }
    }
}

/// One listening endpoint's place at a relay, and the relay it was last
/// told to be at.
pub(crate) struct Placed {
    place: AtRelay,
    relay: Option<RelayAddress>,
}

impl Placed {
    pub(crate) fn new(place: AtRelay) -> Placed {
        Placed { place, relay: None }
    }

    /// Be at `relay` from now on, or with `None` at no relay: nothing
    /// happens when that is where it is already. Coming back to a relay
    /// that goes away is the place's own ([`AtRelay`]).
    pub(crate) fn be_at(&mut self, relay: Option<RelayAddress>, log: &crate::log::Log) {
        if self.relay == relay {
            return;
        }
        match &relay {
            Some(relay) => {
                log!(log, "yori: reachable through the relay {} from now on", relay.host);
                self.place.go_to(Arc::new(RelayAt::of(relay)));
            }
            None => {
                log!(log, "yori: nobody needs the relay to reach this machine: leaving it");
                let place = self.place.clone();
                // The daemon goes on meanwhile: nothing here waits for the
                // relay to have read it.
                drop(tokio::spawn(async move { place.leave().await }));
            }
        }
        self.relay = relay;
    }
}

impl Daemon {
    /// This machine's home relay, unless it uses none.
    pub(crate) fn home_relay(&self) -> Option<RelayAddress> {
        match &*self.home_relay_setting.borrow() {
            HomeRelay::At(relay) => Some(relay.clone()),
            HomeRelay::Unnamed => self.hosted_relay.borrow().clone(),
            HomeRelay::Off | HomeRelay::Unreadable => None,
        }
    }

    /// The daemon's places at the relays it dials through, one for each
    /// relay: made at the first need, saying
    /// what they must in the daemon's log.
    pub(crate) fn relay_places(&self) -> yori_net::relay::RelayPlaces {
        let mut listening = self.listening.lock().unwrap();
        let log = self.config.log.clone();
        let made = || {
            yori_net::relay::RelayPlaces::new(
                Some(Arc::new(move |line| log!(log, "{line}"))),
                self.config.networks.clone(),
            )
        };
        listening.relay_places.get_or_insert_with(made).clone()
    }

    /// Stop listening for good and close every connection from another
    /// machine, telling each that this daemon restarts if `to_restart`,
    /// waiting at most `let_go_wait` for the closes to go out; then give
    /// every place at a relay the daemon dialed through up, waiting for
    /// each relay to have read it.
    pub(crate) async fn close_and_leave(&self, to_restart: bool) {
        let (closers, places) = {
            let mut l = self.listening.lock().unwrap();
            l.stopped = true;
            (std::mem::take(&mut l.closers), l.relay_places.clone())
        };
        let deadline = tokio::time::Instant::now() + self.config.let_go_wait;
        futures_util::future::join_all(closers.iter().map(|c| async move {
            match to_restart {
                true => c.close_to_restart_by(deadline).await,
                false => c.close_by(deadline).await,
            }
        }))
        .await;
        if let Some(places) = places {
            places.leave_all().await;
        }
    }

    /// Why this machine has no home relay now.
    fn no_relay(&self) -> anyhow::Error {
        match *self.home_relay_setting.borrow() {
            HomeRelay::Unreadable => anyhow!(RELAY_UNREADABLE),
            HomeRelay::Unnamed if !self.config.hosted_relays.is_empty() => anyhow!(NO_RELAY_PROBING),
            HomeRelay::Unnamed => anyhow!(NO_RELAY_SET),
            HomeRelay::Off | HomeRelay::At(_) => anyhow!(NO_RELAY),
        }
    }

    /// This machine's `y1:` address: its key at its home relay.
    pub(crate) fn key_address(&self) -> Result<KeyAddress> {
        let Some(relay) = self.home_relay() else { return Err(self.no_relay()) };
        let key = self.identity.device_key().map_err(|why| anyhow!("{why}"))?.public();
        Ok(KeyAddress { key, relay })
    }

    /// The relay this machine is to be at while it listens, if any.
    pub(crate) fn relay_wanted(&self) -> Option<RelayAddress> {
        let relay = self.home_relay()?;
        let now = identity::now();
        let wanted = self.pairings.lock().unwrap().window_for_anywhere()
            || self.identity.read(|trust| trust.wants_relay(now)).unwrap_or(false);
        wanted.then_some(relay)
    }

    /// What an Owner of the machine is told by itself as it connects,
    /// before anything it asks is answered: the files this daemon didn't
    /// read (first, when its client asked for them), the latest release
    /// and, on this machine, whether direct paths are on and its forwards
    /// (when its client asked for them), each kept current for as long as
    /// what this returns is kept; and this machine's home relay.
    pub(crate) async fn tell_what_owners_are_told(self: &Arc<Self>, conn: &Conn) -> Vec<crate::TaskGuard> {
        let telling_files = self.tell_files_not_read(conn).await;
        let telling_release = crate::release_check::tell(&self.latest_release, conn).await;
        let telling_relay = self.tell_home_relay(conn).await;
        let telling_paths = self.tell_direct_paths(conn).await;
        let telling_forwards = self.tell_forwards(conn).await;
        let telling = telling_files.into_iter().chain(telling_release).chain(telling_relay).chain(telling_paths);
        telling.chain(telling_forwards).collect()
    }

    /// The `HomeRelay` message to send to an owner now, if one should be sent.
    fn home_relay_notice(&self) -> Option<HomeRelayNotice> {
        let setting = self.home_relay_setting.borrow().clone();
        let custom = matches!(setting, HomeRelay::At(_));
        match (self.key_address(), setting.why_none()) {
            (Ok(address), _) => Some(Ok(proto::relay::HomeRelay {
                relay: address.relay.to_string(),
                address: address.to_string(),
                custom,
            })),
            (Err(_), Some(_)) if setting == HomeRelay::Unnamed && !self.config.hosted_relays.is_empty() => None,
            (Err(_), Some(why)) => Some(Err(why)),
            // Unreadable, or a key that can't be read: told nothing.
            (Err(_), None) => None,
        }
    }

    /// Tell `conn` this machine's home relay, before anything it asks is
    /// answered, and again whenever its setting changes or latency-based
    /// region selection picks a different hosted relay: an Owner of the
    /// machine on another machine, whose home keeps where this one is
    /// reached, or on this one, whose app shows it. A setting that can't be
    /// read is told as nothing, never as none: that home would forget where
    /// this machine is reached.
    async fn tell_home_relay(self: &Arc<Self>, conn: &Conn) -> Option<TaskGuard> {
        if !conn.grant.owns_machine() {
            return None;
        }
        let hosted = self.hosted_relay.subscribe();
        let setting = self.home_relay_setting.subscribe();
        let initial = self.home_relay_notice();
        if let Some(relay) = initial.clone()
            && conn.out.send((0, ServerMsg::HomeRelay { relay })).await.is_err()
        {
            return None;
        }
        let out = conn.out.clone();
        let me = Arc::downgrade(self);
        Some(TaskGuard::spawn(follow_home_relay(me, hosted, setting, initial, out)))
    }

    /// The relay's `MachineRelay`: what this home keeps of machine
    /// `who`'s relay changes, as a client of this home says. One that
    /// changes nothing isn't written.
    pub(crate) async fn machine_relay(&self, conn: &Conn, who: &str, change: MachineRelayChange) -> Result<()> {
        if !conn.grant.owns_machine() || conn.peer.is_network() {
            bail!("how a machine is dialed is set by an owner of this machine, on it, never over the network");
        }
        let change = Change::read(change)?;
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find_machine(who))??;
        if self.store(|t| change.clone().apply(&mut t.clone(), &key))?? {
            self.write_trust(move |t| change.apply(t, &key).map(drop)).await?;
        }
        Ok(())
    }

    /// The relay's `ReachMe`: let the key of `conn`, an owner's device on
    /// another machine, in through this machine's home relay, or no
    /// longer.
    pub(crate) async fn reach_me(&self, conn: &Conn, on: bool) -> Result<()> {
        let key = self.may_reach_me(conn, on)?;
        let _one = self.trust.changing.lock().await;
        if self.store(|t| t.clone().reach_through_relay(&key, on))?? {
            self.write_trust(move |t| t.reach_through_relay(&key, on).map(drop)).await?;
        }
        Ok(())
    }

    /// The key of `conn`, which asks to reach this machine through its
    /// home relay (`on`) or no longer: refused, saying why, unless it may.
    fn may_reach_me(&self, conn: &Conn, on: bool) -> Result<PublicKey> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can turn its relay on for their device");
        }
        let crate::grant::Peer::Key { key, .. } = conn.peer else {
            bail!(
                "the relay is turned on for a device that dials this machine: run `yori machines relay <machine> \
                 on` on that device"
            );
        };
        if on && self.home_relay().is_none() {
            return Err(self.no_relay());
        }
        // Off would cut the connection asking for it before it is
        // answered, and leave its device no way here.
        if !on && self.reaches_through_relay(conn) {
            bail!(
                "this device reaches this machine through its relay now, so turning the relay off would leave it no \
                 way here: turn it off from a network this machine can be reached on at its addresses"
            );
        }
        Ok(key)
    }

    /// Whether `conn` reaches this machine through its relay: it came
    /// through it, and needs it even while its packets go direct, since its
    /// direct path is found through the relay and ends with it.
    fn reaches_through_relay(&self, conn: &Conn) -> bool {
        let trusted = self.trust.let_in.lock().unwrap();
        let path = trusted.get(&conn.id).and_then(|trusted| trusted.path.as_ref());
        path.is_some_and(|path| matches!(path.remote(), Remote::Relayed { .. }))
    }
}

type HomeRelayNotice = std::result::Result<proto::relay::HomeRelay, proto::relay::NoRelay>;

/// Push updated `ServerMsg::HomeRelay` messages to an owner connection whenever
/// the configured `network.relay` setting changes or latency-based region
/// selection picks a different hosted relay.
async fn follow_home_relay(
    me: Weak<Daemon>,
    mut hosted: watch::Receiver<Option<RelayAddress>>,
    mut setting: watch::Receiver<HomeRelay>,
    mut last: Option<HomeRelayNotice>,
    out: mpsc::Sender<(u16, ServerMsg)>,
) {
    loop {
        let changed = tokio::select! {
            r = hosted.changed() => r.is_ok(),
            r = setting.changed() => r.is_ok(),
        };
        if !changed {
            return;
        }
        let Some(daemon) = me.upgrade() else { return };
        let now = daemon.home_relay_notice();
        if now == last {
            continue;
        }
        last = now.clone();
        let Some(relay) = now else { continue };
        if out.send((0, ServerMsg::HomeRelay { relay })).await.is_err() {
            return;
        }
    }
}
