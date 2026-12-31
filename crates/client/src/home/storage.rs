//! Disk I/O, locking, and trust-store wire conversion for [`super::LocalHome`].

use crate::Error;
use crate::reach::Told;
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use yori_net::key::{DeviceKey, KeyFile, PublicKey};
use yori_net::relay::RelayAddress;
use yori_net::trust::{Gives, Trust, TrustLoad};
use yori_proto::{self as proto, MachineInfo, MemberSession, ReachKind};

/// The home lock file shared with `yori daemon`.
const LOCK_FILE: &str = "daemon.lock";

pub(super) fn err_str(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(super) fn apply_told(t: &mut Trust, key: &PublicKey, told: Told) -> Result<bool, String> {
    let now = now_secs();
    match told {
        Told::Refused(why) => t.reached_machine(key, Some(&why), now).map_err(err_str),
        Told::Reached(kind) => {
            let mut changed = t.seen_machine(key, now).map_err(err_str)?;
            if matches!(kind, ReachKind::GotIn) {
                changed |= t.reached_machine(key, None, now).map_err(err_str)?;
            }
            Ok(changed)
        }
        Told::HomeRelay(Ok(addr)) => {
            let parsed = RelayAddress::parse(&addr).map_err(err_str)?;
            t.machine_relay_is(key, Ok(parsed)).map_err(err_str)
        }
        Told::HomeRelay(Err(why)) => t.machine_relay_is(key, Err(Some(why))).map_err(err_str),
        Told::DialThroughRelay(on) => t.dial_through_relay(key, on).map_err(err_str),
        Told::Addresses(addresses) => t.machine_told(key, &addresses).map_err(err_str),
    }
}

pub(super) fn create_private_dir(home: &Path) -> Result<(), Error> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(home).map_err(|e| Error::NoDaemon(format!("creating {}: {e}", home.display())))
}

pub(super) fn lock_home(home: &Path) -> Result<File, Error> {
    let path = home.join(LOCK_FILE);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let file = opts.open(&path).map_err(|e| Error::NoDaemon(format!("opening {}: {e}", path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(Error::NoDaemon(format!(
            "{} is held by another Yori process (close it before opening another against the same home)",
            path.display()
        ))),
        Err(std::fs::TryLockError::Error(e)) => Err(Error::NoDaemon(format!("locking {}: {e}", path.display()))),
    }
}

pub(super) fn load_or_create_key(home: &Path) -> Result<DeviceKey, Error> {
    match yori_net::key::load_or_make(home).map_err(|e| Error::NoDaemon(format!("loading device key: {e:#}")))? {
        KeyFile::Made(k) | KeyFile::Read(k) => Ok(k),
        KeyFile::Unreadable(why) => Err(Error::NoDaemon(format!("device.key can't be read: {why}"))),
    }
}

pub(super) fn load_trust(home: &Path) -> Result<Trust, Error> {
    match yori_net::trust::load(home) {
        TrustLoad::Read(trust) => Ok(trust),
        TrustLoad::LeftAlone(why) => Err(Error::NoDaemon(format!("trust.json was left alone: {why}"))),
        TrustLoad::Damaged { why, aside } => {
            let moved = aside.map_or_else(String::new, |p| format!(" (moved aside to {})", p.display()));
            tracing::warn!("yori: trust.json was damaged ({why}){moved}; starting with an empty store");
            Ok(Trust::default())
        }
    }
}

pub(super) fn detect_machine_name() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "this-device".into());
    yori_net::name::usable_name(&raw).unwrap_or_else(|| "this-device".into())
}

pub(crate) fn machine_info(m: &yori_net::trust::Machine, now: Option<u64>) -> MachineInfo {
    let gives = match m.gives.known() {
        Some(Gives::Owner) => proto::Gives::Owner,
        Some(Gives::Sessions(given)) => proto::Gives::Sessions(
            given
                .iter()
                .filter_map(|g| {
                    let role = (*g.role.known()?).into();
                    Some(MemberSession { session: g.session, name: Some(g.name.clone()), role })
                })
                .collect(),
        ),
        None => proto::Gives::Sessions(Vec::new()),
    };
    MachineInfo {
        name: m.name.clone(),
        fingerprint: m.key.fingerprint(),
        key: *m.key.as_bytes(),
        addresses: m.dialed_at(),
        gives,
        since: m.since,
        refused: m.refused.as_ref().map(|r| proto::MachineRefused { why: r.why.clone(), since: r.since }),
        ssh: m.ssh.as_ref().map(|s| proto::SshAddress { address: s.address.clone(), port: s.port }),
        seen_ago: now.and_then(|now| m.last_seen.map(|at| now.saturating_sub(at))),
        relay: m.told_relay().map(|told| {
            told.map(|r| proto::relay::MachineRelay {
                relay: r.at.to_string(),
                on: r.on,
                relay_only: m.reached_only_through_relay(),
            })
        }),
        let_in: m.let_in.iter().filter_map(|kept| kept.letter()).collect(),
        is_sandbox: m.is_sandbox,
    }
}
