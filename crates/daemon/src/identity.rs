//! This machine's identity while its daemon runs: its
//! device key, its name, its trust store and its settings, read once when
//! the daemon starts. The daemon is the only writer of `device.key` and
//! `trust.json` (`yori_net` owns their formats): every change to who may
//! connect is written down first, atomically, and only then made in
//! memory, so a change that can't be written changes nothing.
//!
//! Networking fails closed: a key that can't be read, or a trust store this
//! release leaves alone (a newer format's, or one requiring a feature it
//! lacks), turns it off with the reason (in the log and `yori net`), and
//! nobody is let in over the network until that is fixed. The local socket
//! works as before either way.

use crate::settings::Settings;
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use yori_net::trust::{self, Trust, TrustLoad};
use yori_net::{DeviceKey, KeyFile, PublicKey, key};
use yori_proto::{FileLeftAlone, FileSetAside, KeyInfo, LeftAlone, Role};

/// The identity files a write may leave a temp of.
const FILES: &[&str] = &[key::KEY_FILE, trust::TRUST_FILE, trust::aside::ASIDE_FILE];

/// This machine's identity.
pub struct Identity {
    /// `None`: nothing is written (in-process daemons in tests); the key is
    /// made in memory.
    home: Option<PathBuf>,
    settings: Settings,
    name: String,
    /// The key, or why it can't be used.
    key: Mutex<std::result::Result<DeviceKey, String>>,
    trust: Mutex<Store>,
    /// `trust.json`'s bytes as this daemon last read or wrote them (`None`:
    /// there was no file): one that differs when it next writes was
    /// changed under it, which it says.
    on_disk: Mutex<Option<Vec<u8>>>,
    /// What to log about the trust store since last asked ([`Identity::notes`]).
    notes: Mutex<Vec<String>>,
    /// Problems hit at startup (ignored settings, regenerated key, set-aside trust).
    problems: Mutex<Vec<String>>,
    /// The trust store, when it was found damaged and set aside.
    set_aside: Option<FileSetAside>,
    /// Sandbox keys blocked from inbound host admission and new host/machine grants in memory.
    blocked_sandbox_keys: Mutex<Vec<PublicKey>>,
}

/// The trust store, as the daemon holds it.
enum Store {
    Read(Trust),
    /// A `trust.json` this release can't read (left alone; no trust change is made).
    LeftAlone(LeftAlone),
}

/// What a key is let in as, by the trust store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trusted {
    /// Its name here.
    pub name: String,
    /// A device: Owner of this machine.
    pub owner: bool,
    /// As a member: its role in each session.
    pub sessions: BTreeMap<u64, Role>,
}

impl Identity {
    /// The identity in `home` (made there if it has none yet), and what to
    /// log about it.
    pub fn load(home: Option<&Path>) -> (Identity, Vec<String>) {
        let (settings, mut problems) = match home {
            Some(h) => Settings::load(h),
            None => (Settings::default(), Vec::new()),
        };
        let name = settings.name.clone().unwrap_or_else(|| yori_net::name::machine_name(&host_name()));
        let (mut on_disk, mut set_aside, mut said_early) = (None, None, Vec::new());
        let (key, trust) = match home {
            None => (DeviceKey::generate().map_err(|e| format!("{e:#}")), Store::Read(reserving(Trust::default()))),
            Some(h) => {
                yori_net::fs::clean_temps(h, FILES);
                // Said, never changed: the owner may have a reason.
                use std::os::unix::fs::PermissionsExt as _;
                if let Ok(m) = std::fs::metadata(h)
                    && m.permissions().mode() & 0o077 != 0
                {
                    problems.push(format!(
                        "{} is {:o}, not 700: others on this machine may read what is in it, this machine's key \
                         among it",
                        h.display(),
                        m.permissions().mode() & 0o777
                    ));
                }
                let trusted_before = trust::trust_file(h).exists();
                let key = match key::load_or_make(h) {
                    Ok(KeyFile::Read(k)) => Ok(k),
                    Ok(KeyFile::Made(k)) => {
                        if trusted_before {
                            problems.push(format!(
                                "{} was missing, so a new key was made: every machine that trusted the old one \
                                 must pair again",
                                key::KEY_FILE
                            ));
                        }
                        Ok(k)
                    }
                    Ok(KeyFile::Unreadable(why)) => Err(unusable_key(&why)),
                    Err(e) => Err(format!("this machine has no key ({e:#}): networking is off")),
                };
                let trust = match trust::load(h) {
                    TrustLoad::Read(mut t) => {
                        problems.extend(
                            std::mem::take(&mut t.notes).into_iter().map(|n| format!("{}: {n}", trust::TRUST_FILE)),
                        );
                        said_early.extend(invites_over::take_over_invites_away(h, &mut t, &mut problems));
                        on_disk = read_trust_file(h);
                        Store::Read(reserving(t))
                    }
                    TrustLoad::LeftAlone(why) => Store::LeftAlone(why),
                    TrustLoad::Damaged { why, aside } => {
                        set_aside = Some(trust_set_aside(&why, aside.as_deref(), &mut problems));
                        Store::Read(reserving(Trust::default()))
                    }
                };
                (key, trust)
            }
        };
        let mut said = problems.clone();
        said.extend(said_early);
        if let Err(why) = &key {
            said.push(why.clone());
        }
        if let Store::LeftAlone(why) = &trust {
            said.push(left_alone(why));
        }
        // A daemon with no home has no identity that outlives it: nothing said.
        if let (Ok(k), Some(_)) = (&key, home) {
            said.insert(0, format!("this machine is {name} ({})", k.public().fingerprint()));
        }
        let identity = Identity {
            home: home.map(Path::to_path_buf),
            settings,
            name,
            key: Mutex::new(key),
            trust: Mutex::new(trust),
            on_disk: Mutex::new(on_disk),
            notes: Mutex::new(Vec::new()),
            problems: Mutex::new(problems),
            set_aside,
            blocked_sandbox_keys: Mutex::new(Vec::new()),
        };
        (identity, said)
    }

    /// The settings it started with.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// What this machine calls itself.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its name, fingerprint and key, or why its key can't be used.
    pub fn key_info(&self) -> Result<KeyInfo> {
        match &*self.key.lock().unwrap() {
            Ok(k) => Ok(self.info(&k.public())),
            Err(why) => bail!("{why}"),
        }
    }

    /// The private key, for the transport to prove this machine is itself, or
    /// why it can't be used.
    pub fn device_key(&self) -> std::result::Result<DeviceKey, String> {
        self.key.lock().unwrap().clone()
    }

    /// What `key` is as this machine's: its name, fingerprint and bytes.
    pub fn info(&self, key: &PublicKey) -> KeyInfo {
        KeyInfo { name: self.name.clone(), fingerprint: key.fingerprint(), key: *key.as_bytes() }
    }

    /// A new key in place of the old one (or of one that can't be read),
    /// written first (`yori key --new`): the key made. Blocks
    /// on the disk.
    pub fn new_key(&self) -> Result<DeviceKey> {
        let key = match &self.home {
            Some(h) => key::make_new(h)?,
            None => DeviceKey::generate()?,
        };
        *self.key.lock().unwrap() = Ok(key.clone());
        self.problems.lock().unwrap().retain(|p| !p.starts_with(key::KEY_FILE));
        Ok(key)
    }

    /// Why nobody may be let in over the network now, if so: the key can't
    /// be used, or the trust store is left alone (fail closed).
    pub fn networking_off(&self) -> Option<String> {
        if let Err(why) = &*self.key.lock().unwrap() {
            return Some(why.clone());
        }
        match &*self.trust.lock().unwrap() {
            Store::LeftAlone(why) => Some(left_alone(why)),
            Store::Read(_) => None,
        }
    }

    /// The trust store, if this release can't read it: left as it is, for
    /// the daemon's status to say.
    pub fn left_alone(&self) -> Option<FileLeftAlone> {
        match &*self.trust.lock().unwrap() {
            Store::LeftAlone(why) => Some(FileLeftAlone { kind: trust::KIND.into(), why: why.clone() }),
            Store::Read(_) => None,
        }
    }

    pub fn set_aside(&self) -> Option<FileSetAside> {
        self.set_aside.clone()
    }
    pub fn problems(&self) -> Vec<String> {
        let mut all = self.problems.lock().unwrap().clone();
        all.extend(self.networking_off());
        all
    }
    /// What `key` is let in as, by the trust store; refused if unlisted or networking is off.
    pub fn admit(&self, key: &PublicKey) -> Result<Trusted> {
        if self.networking_off().is_some() {
            bail!("this machine lets nobody in over the network now");
        }
        self.trusted(key)
            .ok_or_else(|| anyhow::anyhow!("this machine doesn't trust your key {}", key.fingerprint().short()))
    }
    /// What the trust store gives `key` now, if anything.
    pub fn trusted(&self, key: &PublicKey) -> Option<Trusted> {
        if self.blocked_sandbox_keys.lock().unwrap().contains(key) {
            return None;
        }
        self.read(|t| trusted_in(t, key)).flatten()
    }

    /// `look` at the trust store, if this build can read it.
    pub fn read<R>(&self, look: impl FnOnce(&Trust) -> R) -> Option<R> {
        match &*self.trust.lock().unwrap() {
            Store::Read(t) => Some(look(t)),
            Store::LeftAlone(_) => None,
        }
    }

    /// Change the trust store: `change` is made on a copy, which is written
    /// down (blocking on the disk) and only then kept. Refused, with nothing
    /// changed, if `change` refuses, it can't be written, or the store is
    /// left alone. Callers make one change at a time.
    pub fn change<R>(&self, change: impl FnOnce(&mut Trust) -> Result<R>) -> Result<R> {
        // Held from the copy to its being kept: a caller that stopped waiting
        // leaves its change running, and another made meanwhile would be lost.
        let mut on_disk = self.on_disk.lock().unwrap();
        let mut copy = match &*self.trust.lock().unwrap() {
            Store::Read(t) => t.clone(),
            Store::LeftAlone(why) => bail!("{}", left_alone(why)),
        };
        let blocked = self.blocked_sandbox_keys.lock().unwrap().clone();
        let before_blocked: Vec<_> =
            blocked.iter().map(|k| (*k, sandbox_guard::SandboxGrantShape::capture(&copy, k))).collect();
        let result = change(&mut copy)?;
        for (k, prev) in before_blocked {
            prev.reject_additions(&copy, &k)?;
        }
        // Said once the change is kept, never for one that wasn't.
        let said = std::mem::take(&mut copy.notes);
        if let Some(h) = &self.home {
            if read_trust_file(h) != *on_disk {
                self.notes.lock().unwrap().push(format!(
                    "{} was changed while the daemon ran, which isn't supported (it is read only when the daemon \
                     starts): it is written over with what the daemon trusts",
                    trust::TRUST_FILE
                ));
            }
            // With what a released build would drop, beside it.
            *on_disk = Some(trust::save(h, &copy)?);
        }
        *self.trust.lock().unwrap() = Store::Read(copy);
        self.notes.lock().unwrap().extend(said.into_iter().map(|note| format!("{}: {note}", trust::TRUST_FILE)));
        // Written again: a damaged store set aside is behind us.
        self.problems.lock().unwrap().retain(|p| !p.starts_with(trust::TRUST_FILE));
        Ok(result)
    }

    /// What to log about the trust store since this was last asked.
    pub fn notes(&self) -> Vec<String> {
        std::mem::take(&mut *self.notes.lock().unwrap())
    }

    /// Someone may be let in over the network (excluding blocked sandbox keys).
    pub fn has_someone_to_let_in(&self) -> bool {
        let blocked = self.blocked_sandbox_keys.lock().unwrap().clone();
        self.read(|t| {
            let ok = |k: &PublicKey| !blocked.contains(k) && !t.machine(k).is_some_and(|m| m.is_sandbox);
            t.devices.iter().any(|d| d.lets_in() && ok(&d.key))
                || t.members.iter().any(|m| ok(&m.key) && m.roles().next().is_some())
                || t.invites.iter().any(|i| i.role.known().is_some())
        })
        .unwrap_or(false)
    }

    /// Whether any non-owner member currently holds an Editor (or higher) role.
    pub fn has_shared_editors(&self) -> bool {
        let blocked = self.blocked_sandbox_keys.lock().unwrap().clone();
        self.read(|t| {
            let ok = |k: &PublicKey| !blocked.contains(k) && !t.machine(k).is_some_and(|m| m.is_sandbox);
            t.members.iter().any(|m| ok(&m.key) && m.roles().any(|(_, r)| Role::from(r).can_drive()))
        })
        .unwrap_or(false)
    }
}

/// `t`, with this machine's own user's name reserved: the local socket's
/// members go by it (their `Hello`), so no device or member may take it.
fn reserving(mut t: Trust) -> Trust {
    t.reserved = std::env::var("USER").ok().filter(|u| !u.is_empty()).into_iter().collect();
    t
}

/// `trust.json`'s bytes in `home`, if there is a file that can be read.
fn read_trust_file(home: &Path) -> Option<Vec<u8>> {
    match yori_net::fs::read_capped(&trust::trust_file(home), trust::MAX_TRUST_FILE) {
        yori_net::fs::Read::Bytes(b) => Some(b),
        _ => None,
    }
}

/// What the trust store `t` gives `key`, if anything (never admits a managed
/// sandbox machine or an unreadable future entry).
pub fn trusted_in(t: &Trust, key: &PublicKey) -> Option<Trusted> {
    if t.machine(key).is_some_and(|m| m.is_sandbox) {
        return None;
    }
    let owner = t.device(key).is_some_and(|device| device.lets_in());
    let sessions: BTreeMap<u64, Role> = t
        .member(key)
        .map(|m| m.roles().map(|(session, role)| (session, Role::from(role))).collect())
        .unwrap_or_default();
    if !owner && sessions.is_empty() {
        return None;
    }
    Some(Trusted { name: t.name_of(key)?.to_string(), owner, sessions })
}

/// The trust store found damaged (`why`) and moved to `aside` (none: it
/// couldn't be): said among the `problems`, and for the status.
fn trust_set_aside(why: &str, aside: Option<&Path>, problems: &mut Vec<String>) -> FileSetAside {
    let moved = match aside {
        Some(p) => format!("it was moved to {}", p.display()),
        None => "it couldn't even be moved aside".into(),
    };
    problems.push(format!(
        "{} couldn't be read ({why}); {moved}, so nobody is trusted until you pair again",
        trust::TRUST_FILE
    ));
    FileSetAside { kind: trust::KIND.into(), copy: aside.map(|p| p.display().to_string()) }
}

fn unusable_key(why: &str) -> String {
    format!(
        "{} can't be used ({why}): networking is off until `yori key --new` makes a new key (every machine that \
         trusted the old one must then pair again)",
        key::KEY_FILE
    )
}

fn left_alone(why: &LeftAlone) -> String {
    // The store names its file major its format.
    let why = match why {
        LeftAlone::NewerMajor(format) => format!("it is in format {format}, newer than this release reads"),
        LeftAlone::Lacks(_) => why.to_string(),
    };
    format!("{} is left as it is, and nobody is let in over the network: {why}", trust::TRUST_FILE)
}

/// This machine's host name, or nothing if it has none.
fn host_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most `buf.len()` bytes into `buf`.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// Seconds since 1970, for the trust store's times.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
mod invites_over;
mod sandbox_guard;
#[cfg(test)]
mod tests;
