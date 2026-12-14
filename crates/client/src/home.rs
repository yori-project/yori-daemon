//! A daemonless Yori home held in-process by `yori-client`: owns
//! `YORI_HOME/daemon.lock`, `device.key`, `trust.json`, outgoing pairing,
//! mDNS nearby browsing, and local loopback TCP forwards without running a
//! local `yori daemon` process (Gate M9e).
//!
//! Uses the exact same on-disk home layout and lock file (`daemon.lock`) as
//! `yori daemon`, so a device can never run both against the same home at
//! once and migrating to a local Windows daemon later preserves every paired
//! machine without re-pairing.

pub(crate) mod forwards;
pub(crate) mod pairing;
mod storage;

pub(crate) use storage::machine_info;

use crate::reach::Told;
use crate::{Client, Dials, Error, Fingerprint, Machine, Options, Runtime, SshAddress, ThisMachine, v17};
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use storage::{
    apply_told, create_private_dir, detect_machine_name, err_str, load_or_create_key, load_trust, lock_home, now_secs,
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use yori_net::key::{DeviceKey, PublicKey};
use yori_net::relay::RelayAddress;
use yori_net::trust::{Gives, NewMachine, Ssh, Trust};
use yori_proto::MachineInfo;
use yori_proto::letter::Covers;
use yori_proto::relay::JoinedAt;

/// Details of a peer recorded after outgoing pairing succeeds.
pub(crate) struct PairedRecord {
    pub(crate) key: PublicKey,
    pub(crate) name: String,
    pub(crate) addresses: Vec<String>,
    pub(crate) relay: Option<(RelayAddress, JoinedAt)>,
    pub(crate) letter: PublicKey,
}

impl Client {
    /// Open a daemonless Yori home in-process without starting a local
    /// `yori daemon` (Gate M9e): locks `YORI_HOME/daemon.lock`, loads or
    /// creates `device.key` and `trust.json`, supports machine management,
    /// outgoing pairing, LAN discovery, invite joining, and local loopback
    /// TCP forwards to remote machines.
    pub async fn connect_home(options: Options) -> Result<Client, Error> {
        let runtime = Arc::new(Runtime::new()?);
        let (core, task) = runtime.run(v17::Core::connect_home(options)).await??;
        runtime.tasks.lock().unwrap().push(task);
        Ok(Client { core, runtime })
    }

    /// Whether this client is backed by an in-process daemonless home
    /// ([`Client::connect_home`]) rather than a local or remote daemon.
    pub fn is_daemonless(&self) -> bool {
        self.core.is_daemonless()
    }

    /// This device's public key as 52 characters of base32 (`yori key`),
    /// read from this home's `device.key`.
    pub async fn device_key(&self) -> Result<String, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.device_key() }).await?
    }

    /// Options for dialing a remote machine from this client's home: when
    /// this client is daemonless, attaches its in-process home store so
    /// [`Client::connect_to_with`] never touches a local daemon socket.
    pub fn remote_options(&self, mut options: Options) -> Options {
        options.local_home = self.core.local_home();
        options
    }
}

/// An in-process Yori home, held under an exclusive OS lock on `daemon.lock`.
pub(crate) struct LocalHome {
    home: PathBuf,
    _lock: File,
    key: DeviceKey,
    machine_name: String,
    user_name: String,
    trust: Mutex<Trust>,
    writing: AsyncMutex<()>,
    dials: Dials,
    changed: Arc<Notify>,
    forwards: Arc<forwards::LocalForwards>,
}

impl std::fmt::Debug for LocalHome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalHome").field("home", &self.home).field("machine_name", &self.machine_name).finish()
    }
}

impl LocalHome {
    /// Open `home` exclusively without starting a local daemon: creates the
    /// folder and `device.key` if missing, locks `daemon.lock`, and loads
    /// `trust.json`.
    pub(crate) fn open(home: PathBuf, dials: Dials, user_name: String) -> Result<Arc<LocalHome>, Error> {
        create_private_dir(&home)?;
        let lock = lock_home(&home)?;
        let key = load_or_create_key(&home)?;
        let trust = load_trust(&home)?;
        let machine_name = detect_machine_name();
        let changed = Arc::new(Notify::new());
        let forwards = forwards::LocalForwards::new();
        Ok(Arc::new(LocalHome {
            home,
            _lock: lock,
            key,
            machine_name,
            user_name,
            trust: Mutex::new(trust),
            writing: AsyncMutex::new(()),
            dials,
            changed,
            forwards,
        }))
    }

    pub(crate) fn device_key(&self) -> &DeviceKey {
        &self.key
    }

    pub(crate) fn machine_name(&self) -> &str {
        &self.machine_name
    }

    pub(crate) fn user_name(&self) -> &str {
        &self.user_name
    }

    pub(crate) fn dials(&self) -> &Dials {
        &self.dials
    }

    pub(crate) fn changed_notify(&self) -> Arc<Notify> {
        self.changed.clone()
    }

    pub(crate) fn forwards(&self) -> &Arc<forwards::LocalForwards> {
        &self.forwards
    }

    /// This device's name and fingerprint.
    pub(crate) fn key_info(&self) -> ThisMachine {
        let public = self.key.public();
        ThisMachine { name: self.machine_name.clone(), fingerprint: Fingerprint(public.fingerprint().0) }
    }

    /// This device's base32 public key (`yori key`).
    pub(crate) fn public_key_string(&self) -> String {
        self.key.public().to_string()
    }

    /// All machines this home dials, in protocol wire shape.
    pub(crate) fn machines_info(&self) -> Vec<MachineInfo> {
        let now = Some(now_secs());
        let trust = self.trust.lock().unwrap();
        trust.machines.iter().map(|m| machine_info(m, now)).collect()
    }

    /// All machines this home dials, in client crate types.
    pub(crate) fn machines(&self) -> Vec<Machine> {
        self.machines_info().iter().map(v17::machines::machine).collect()
    }

    /// One machine as this home lists it now, by public key.
    pub(crate) fn machine_info_of(&self, key: &PublicKey) -> Option<MachineInfo> {
        let now = Some(now_secs());
        let trust = self.trust.lock().unwrap();
        trust.machine(key).map(|m| machine_info(m, now))
    }

    /// Find a machine by name, key, or fingerprint prefix and return its wire info.
    pub(crate) fn find_machine_info(&self, who: &str) -> Result<MachineInfo, Error> {
        let now = Some(now_secs());
        let trust = self.trust.lock().unwrap();
        let key = trust.find_machine(who).map_err(|e| Error::Refused(format!("{e:#}")))?;
        let machine = trust.machine(&key).ok_or_else(|| Error::Refused(format!("no machine called {who:?}")))?;
        Ok(machine_info(machine, now))
    }

    /// Add a machine to dial at `addresses` as an Owner.
    pub(crate) async fn add_machine(&self, key: [u8; 32], name: &str, addresses: &[String]) -> Result<Machine, Error> {
        let key = PublicKey::from_bytes(key).map_err(|e| Error::Refused(format!("{e:#}")))?;
        if key == self.key.public() {
            return Err(Error::Refused("that is this machine's own key".into()));
        }
        yori_net::trust::needs_an_address(addresses).map_err(|e| Error::Refused(format!("{e:#}")))?;
        let name = name.to_string();
        let addresses = addresses.to_vec();
        let added = self
            .write_trust(move |t| {
                let m = t.add_machine(key, &name, &addresses, Gives::Owner, now_secs()).map_err(err_str)?;
                Ok(machine_info(m, Some(now_secs())))
            })
            .await?;
        Ok(v17::machines::machine(&added))
    }

    /// Stop dialing `who` and drop any active forwards to it.
    pub(crate) async fn forget(&self, who: &str) -> Result<(), Error> {
        let who = who.to_string();
        let removed_key = self
            .write_trust(move |t| {
                let key = t.find_machine(&who).map_err(err_str)?;
                t.remove_machine(&key).map_err(err_str)?;
                Ok(key)
            })
            .await?;
        self.forwards.drop_machine(self, &removed_key);
        Ok(())
    }

    /// Set or clear the SSH address of `who`.
    pub(crate) async fn set_ssh(&self, who: &str, ssh: Option<SshAddress>) -> Result<(), Error> {
        let who = who.to_string();
        let ssh = ssh.map(|s| Ssh { address: s.address, port: s.port, other: Default::default() });
        self.write_trust_if_changed(move |t| {
            let key = t.find_machine(&who).map_err(err_str)?;
            t.set_machine_ssh(&key, ssh).map_err(err_str)
        })
        .await
    }

    /// Rename `who` to `name`.
    pub(crate) async fn name_machine(&self, who: &str, name: &str) -> Result<(), Error> {
        let (who, name) = (who.to_string(), name.to_string());
        self.write_trust(move |t| {
            let key = t.find_machine(&who).map_err(err_str)?;
            t.rename_machine(&key, &name).map_err(err_str)?;
            Ok(())
        })
        .await?;
        self.forwards.republish(self);
        Ok(())
    }

    /// Record a machine paired via `pair_dial`, with its relay/addresses and letter.
    pub(crate) async fn record_paired(&self, record: PairedRecord) -> Result<String, Error> {
        self.write_trust(move |t| {
            let now = now_secs();
            let new =
                NewMachine { key: record.key, name: &record.name, addresses: &record.addresses, gives: Gives::Owner };
            let recorded_name = match record.relay {
                Some((at, joined)) => t.add_machine_at_relay(new, at, joined, now).map_err(err_str)?.name.clone(),
                None => t
                    .add_paired_machine(record.key, &record.name, &record.addresses, now)
                    .map_err(err_str)?
                    .name
                    .clone(),
            };
            t.keep_letter(&record.key, record.letter, Covers::Every).map_err(err_str)?;
            Ok(recorded_name)
        })
        .await
    }

    /// Record a machine joined via invite key code (`Client::join`).
    pub(crate) async fn record_joined(&self, joined: &yori_net::join::Joined, at: &str) -> Result<Machine, Error> {
        let key = joined.key;
        let name = joined.machine.clone();
        let given = Gives::Sessions(vec![yori_net::trust::GivenSession {
            session: joined.session,
            name: joined.session_name.clone(),
            role: yori_proto::keeping::OrUnknown::Known(joined.role),
            other: Default::default(),
        }]);
        let session = joined.session;
        let let_in_by = PublicKey::from_bytes(joined.let_in_by).map_err(|e| Error::Refused(format!("{e:#}")))?;
        let relay = joined.relay.clone();
        let at = at.trim().to_string();
        let added = self
            .write_trust(move |t| {
                let now = now_secs();
                let is_y1 = yori_net::relay::KeyAddress::read(&at).is_some();
                let addresses = if is_y1 { Vec::new() } else { vec![at.clone()] };
                let new = NewMachine { key, name: &name, addresses: &addresses, gives: given };
                let m = match relay {
                    Some(relay_addr) => {
                        let how = if is_y1 { JoinedAt::Relay } else { JoinedAt::Addresses };
                        t.add_machine_at_relay(new, relay_addr, how, now).map_err(err_str)?
                    }
                    None => t.add_machine(key, &name, &addresses, new.gives, now).map_err(err_str)?,
                };
                let info = machine_info(m, Some(now));
                t.keep_letter(&key, let_in_by, Covers::Session(session)).map_err(err_str)?;
                Ok(info)
            })
            .await?;
        Ok(v17::machines::machine(&added))
    }

    /// Record what a remote client learned about machine `key` (reach, refusal, relay).
    pub(crate) async fn tell_reach(&self, key: [u8; 32], told: Told) -> Result<(), Error> {
        let key = PublicKey::from_bytes(key).map_err(|e| Error::NotAnswered(format!("{e:#}")))?;
        self.write_trust_if_changed(move |t| apply_told(t, &key, told)).await
    }

    /// Mutate `Trust`, save `trust.json` atomically, and wake machine-list watchers.
    async fn write_trust<T: Send + 'static>(
        &self,
        edit: impl FnOnce(&mut Trust) -> Result<T, String> + Send + 'static,
    ) -> Result<T, Error> {
        let _guard = self.writing.lock().await;
        let mut next = self.trust.lock().unwrap().clone();
        let out = edit(&mut next).map_err(Error::Refused)?;
        let home = self.home.clone();
        let to_save = next.clone();
        tokio::task::spawn_blocking(move || yori_net::trust::save(&home, &to_save))
            .await
            .map_err(|e| Error::NoDaemon(format!("saving trust store: {e}")))?
            .map_err(|e| Error::NoDaemon(format!("saving trust store: {e:#}")))?;
        *self.trust.lock().unwrap() = next;
        self.changed.notify_waiters();
        Ok(out)
    }

    /// Like [`write_trust`], skipping the disk write when `edit` returns `Ok(false)`.
    async fn write_trust_if_changed(
        &self,
        edit: impl FnOnce(&mut Trust) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), Error> {
        let _guard = self.writing.lock().await;
        let mut next = self.trust.lock().unwrap().clone();
        let changed = edit(&mut next).map_err(Error::Refused)?;
        if !changed {
            return Ok(());
        }
        let home = self.home.clone();
        let to_save = next.clone();
        tokio::task::spawn_blocking(move || yori_net::trust::save(&home, &to_save))
            .await
            .map_err(|e| Error::NoDaemon(format!("saving trust store: {e}")))?
            .map_err(|e| Error::NoDaemon(format!("saving trust store: {e:#}")))?;
        *self.trust.lock().unwrap() = next;
        self.changed.notify_waiters();
        Ok(())
    }
}
