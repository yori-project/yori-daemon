//! What the daemon tells its chat relay as things change around it: who has a
//! role in each session, read from the trust store; a session ending; the
//! machine's device key changing; the daemon starting, and carrying on after a
//! handover that failed. Each runs off the async threads: the relay reads and
//! writes files.

use super::{Bounds, ChatBounds, ChatRelays, Roles, Setup, WallClock};
use crate::log::{Log, log};
use crate::{Daemon, TaskGuard};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;
use yori_net::DeviceKey;
use yori_proto::{ChatDevice, Role};

/// How often every chat is looked at for what it held as long as it may be.
const TEND_EVERY: Duration = Duration::from_secs(60 * 60);

impl ChatRelays {
    /// The relays of `daemon`, whose trust store says who has a role,
    /// keeping chats in `home` and holding as much as `bounds` says.
    pub(crate) fn of(
        daemon: Weak<Daemon>,
        home: Option<&Path>,
        bounds: ChatBounds,
        device_key: Result<DeviceKey, String>,
        log: Log,
    ) -> Arc<ChatRelays> {
        let of = daemon.clone();
        let roles = Arc::new(move |session| of.upgrade().and_then(|daemon| daemon.chat_roles(session)));
        let lives = Arc::new(move |session| daemon.upgrade().is_some_and(|daemon| daemon.session_lives(session)));
        let bounds = Bounds::of(bounds);
        let disk = Arc::new(super::disk::OnDisk);
        ChatRelays::new(home, device_key, Setup { clock: Arc::new(WallClock), bounds, roles, lives, log, disk })
    }
}

impl Daemon {
    /// Who has a role in `session` now: this machine's own device, the
    /// devices and members its trust store gives one there, and the keys
    /// a transport in this process gave one. `None` while the trust store
    /// can't be read (a newer build's): nobody's role is known then, to
    /// have or to have lost.
    fn chat_roles(&self, session: u64) -> Option<Roles> {
        let key = |key: &yori_net::PublicKey| *key.as_bytes();
        let (devices, members) = self.identity.read(|trust| {
            let role_there = |member: &yori_net::trust::Member| {
                let given = member.sessions.iter().find(|s| s.session == session);
                given.map(|given| (key(&member.key), Role::from(given.role)))
            };
            let devices: Vec<ChatDevice> = trust.devices.iter().map(|device| key(&device.key)).collect();
            let members: Vec<(ChatDevice, Role)> = trust.members.iter().filter_map(role_there).collect();
            (devices, members)
        })?;
        let mut owners: BTreeSet<ChatDevice> = devices.into_iter().collect();
        owners.extend(self.identity.device_key().ok().map(|own| key(&own.public())));
        let owned = owners.iter().map(|owner| (*owner, Role::Owner));
        let mut with_a_role: BTreeMap<ChatDevice, Role> = members.into_iter().chain(owned).collect();
        for (keyed, grant) in self.keyed.lock().unwrap().iter() {
            let Some(role) = grant.role_in(session) else { continue };
            if grant.owns_machine() {
                owners.insert(*keyed);
            }
            with_a_role.entry(*keyed).or_insert(role);
        }
        Some(Roles { with_a_role, owners })
    }

    /// Run `work` on the chat relay off the async threads.
    async fn with_chat_relay(&self, work: impl FnOnce(&ChatRelays) + Send + 'static) {
        let relays = self.chat_relays.clone();
        let _ = tokio::task::spawn_blocking(move || work(&relays)).await;
    }

    /// As the daemon starts: read the chats kept, and let go of those
    /// whose session isn't among `live` (it ended while no daemon ran).
    pub(crate) async fn read_chats(&self, live: BTreeSet<u64>) {
        let device_key = self.identity.device_key();
        self.with_chat_relay(move |relays| {
            relays.load(device_key);
            relays.settle(&live);
        })
        .await;
    }

    /// Who has a role may have changed: every chat is put in order by who
    /// has one now.
    pub(crate) async fn chat_roles_changed(&self) {
        self.with_chat_relay(ChatRelays::tend).await;
    }

    /// From now on, hourly, every chat lets go of what it held as long as
    /// it may be (the wall clock may jump, so nothing waits 30 days), and
    /// once now: a role lost as the last daemon stopped is asked out, and
    /// an end that couldn't be recorded is tried again at each. Meanwhile
    /// a write of each session refused `NotKept` is tried again
    /// ([`retrying`]), and each chat is woken as a re-add hold ends
    /// ([`holds_ending`]).
    pub(crate) async fn keep_chats_tended(&self) {
        self.chat_roles_changed().await;
        let relays = Arc::downgrade(&self.chat_relays);
        let retrying = retrying(relays.clone(), self.chat_relays.retry_news());
        let holding = holds_ending(relays.clone(), self.chat_relays.hold_news());
        let tending = async move {
            loop {
                tokio::time::sleep(TEND_EVERY).await;
                let Some(relays) = relays.upgrade() else { return };
                let _ = tokio::task::spawn_blocking(move || relays.tend()).await;
            }
        };
        let both = async move {
            tokio::join!(tending, retrying, holding);
        };
        *self.chat_tending.lock().unwrap() = Some(TaskGuard::spawn(both));
    }

    /// `session` ended: its chat goes with it.
    pub(crate) async fn chat_session_ended(&self, session: u64) {
        self.with_chat_relay(move |relays| relays.session_ended(session)).await;
    }

    /// This machine has a new device key, `key`: its relay identity is
    /// that key's, and the chats that named the old one go.
    pub(crate) async fn chat_rebound(&self, key: &yori_net::DeviceKey) {
        let key = key.clone();
        self.with_chat_relay(move |relays| relays.rebound(&key)).await;
    }

    /// A handover failed and this daemon carries on: chats are relayed
    /// again, and what couldn't be done meanwhile is done now (a role
    /// that went, a session that ended).
    pub(crate) async fn carry_on_relaying_chats(&self) {
        let live: BTreeSet<u64> = self.sessions.lock().unwrap().iter().map(|s| s.id).collect();
        // A device key changed while it was sealed is taken now.
        let key = self.identity.device_key();
        if let Err(why) = &key {
            log!(
                self.config.log,
                "yori: this machine's device key can't be read as it carries on ({why}): its chats are left as they are"
            );
        }
        let key = key.ok();
        self.with_chat_relay(move |relays| {
            relays.unseal();
            if let Some(key) = &key {
                relays.rebound(key);
            }
            relays.settle(&live);
            relays.tend();
        })
        .await;
    }
}

/// Try a write of each session refused `NotKept` once its try is due
/// ([`ChatRelays::retry_due`]), waking for the earliest, or for news of a
/// refusal when none waits.
async fn retrying(relays: Weak<ChatRelays>, news: Arc<tokio::sync::Notify>) {
    let mut next = None;
    loop {
        match next {
            None => news.notified().await,
            Some(at) => {
                tokio::select! {
                    () = tokio::time::sleep_until(tokio::time::Instant::from_std(at)) => {}
                    () = news.notified() => {}
                }
            }
        }
        let Some(relays) = relays.upgrade() else { return };
        let tried = tokio::task::spawn_blocking(move || relays.retry_due(std::time::Instant::now())).await;
        next = tried.unwrap_or(None);
    }
}

/// Wake each chat as a re-add hold of it ends ([`ChatRelays::holds_ended`]),
/// sleeping until the next ends, or until news of a device held back when
/// none waits.
async fn holds_ending(relays: Weak<ChatRelays>, news: Arc<tokio::sync::Notify>) {
    let mut since = 0;
    loop {
        let Some(live) = relays.upgrade() else { return };
        let Ok((now, next)) = tokio::task::spawn_blocking(move || live.holds_ended(since)).await else { return };
        since = now;
        match next {
            None => news.notified().await,
            Some(end) => {
                let wait = Duration::from_millis(end.saturating_sub(now));
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = news.notified() => {}
                }
            }
        }
    }
}
