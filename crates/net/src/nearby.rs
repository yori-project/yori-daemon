//! Machines nearby on the LAN: what a daemon announces, and
//! how a browse finds the others.
//!
//! A daemon announces only while it listens and its `announce` setting
//! allows it, and only on a network it can be reached from (never for a
//! daemon listening on loopback alone): a [`Record`] of its **name**, its
//! key's **fingerprint** and its **port**, and, while a key code is live, a
//! 16-bit **tag** of it. Nothing else. Looking happens only when someone asks:
//! a browse (`yori pair --nearby`), for at most [`BROWSE_TIME`], or a [`Watch`]
//! (Add a machine's card, while it is open), which tells each machine as it
//! is found and as it goes for as long as it is kept. Either keeps at
//! most [`MAX_NEARBY`] machines; a record that is malformed or oversized
//! is ignored.
//!
//! Where it goes is a [`Lan`]:
//!
//! - **mDNS** ([`Lan::mdns`]), for `yori daemon` on a real machine: a
//!   service of our own, `_yori._udp`, with the record in its TXT
//!   properties (`n`, `fp`, `t`), on every interface the OS has (mdns-sd).
//! - **The harness's LAN** ([`Lan::test`]): set only by the scenario
//!   harness ([`TEST_LAN_VAR`] for a process machine), an address on
//!   loopback that takes the run's announcements and answers its browses
//!   with the run's machines only, each at the address the run's network
//!   gives for it ([`LanMsg`]); a watch there is told the run's machines
//!   again whenever they change. Nothing is ever announced or browsed on
//!   a real network in a test.
//! - **Off** ([`Lan::off`]): every daemon a test starts in its own process
//!   but the harness's, so none of them can multicast.

mod harness_lan;
mod mdns;

use crate::name::{MAX_NAME, clean_name};
use anyhow::{Context as _, Result, bail};
pub use harness_lan::{LanMsg, LanNearby, LanRecord};
use harness_lan::{TestWatching, say, test_browse, test_watch};
use mdns::Mdns;
use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use yori_proto::Fingerprint;

/// The mDNS service a daemon announces under.
pub const SERVICE: &str = "_yori._udp.local.";

/// The longest a browse looks (at most 5 s).
pub const BROWSE_TIME: Duration = Duration::from_secs(3);

/// The most machines a browse keeps.
pub const MAX_NEARBY: usize = 64;

/// Set only by the scenario harness: the address of the run's LAN, on
/// loopback (`127.0.0.1:40123`). A daemon given it announces and browses
/// there and nowhere else, and reports none of its own addresses when it
/// pairs.
pub const TEST_LAN_VAR: &str = "YORI_TEST_LAN";

/// The largest datagram on the harness's LAN.
pub const MAX_DATAGRAM: usize = 64 << 10;

/// How often an announcement is said again on the harness's LAN, which
/// forgets one not said for three times this.
pub const REFRESH: Duration = Duration::from_secs(2);

/// What a daemon announces: its name, fingerprint and port, and a key
/// code's tag while one is live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub port: u16,
    pub tag: Option<u16>,
}

impl Record {
    /// As mDNS TXT properties.
    pub fn properties(&self) -> Vec<(String, String)> {
        let mut p = vec![("n".to_string(), self.name.clone()), ("fp".to_string(), self.fingerprint.hex())];
        if let Some(tag) = self.tag {
            p.push(("t".to_string(), format!("{tag:04x}")));
        }
        p
    }

    /// One read back from its parts, if every part is one a daemon could
    /// have announced: anything else is ignored (`None`).
    pub fn read(name: &str, fingerprint: &str, port: u16, tag: Option<&str>) -> Option<Record> {
        let name = clean_name(name).filter(|n| n.chars().count() <= MAX_NAME && n == name)?;
        let fingerprint = fingerprint_of(fingerprint)?;
        let tag = match tag {
            None => None,
            Some(t) if t.len() == 4 && t.chars().all(|c| c.is_ascii_hexdigit()) => {
                Some(u16::from_str_radix(t, 16).ok()?)
            }
            Some(_) => return None,
        };
        (port != 0).then_some(Record { name, fingerprint, port, tag })
    }
}

/// A fingerprint from its 16 lower-case hex digits.
fn fingerprint_of(hex: &str) -> Option<Fingerprint> {
    if hex.len() != 16 || !hex.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
        return None;
    }
    let mut bytes = [0u8; 8];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(Fingerprint(bytes))
}

/// A machine a browse found: what it announced, and where to dial it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby {
    pub record: Record,
    pub addresses: Vec<SocketAddr>,
}

/// The machines a looking knows of now, by fingerprint: what every
/// [`Watch`] of it is told from.
type Known = BTreeMap<[u8; 8], Nearby>;

/// What a [`Watch`] tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// A machine was found, or what one found earlier announces changed
    /// (it replaces the one with its fingerprint).
    Found(Nearby),
    /// The machine with this fingerprint announces no longer.
    Gone(Fingerprint),
}

/// The machines announcing nearby, told as they come and go
/// ([`Lan::watch`]): the looking lasts while a watch of it is kept.
pub struct Watch {
    known: tokio::sync::watch::Receiver<Known>,
    /// What this watch has told: what `known` is compared with.
    told: Known,
    next: VecDeque<Seen>,
    me: Fingerprint,
    /// Nothing read yet: what is known already is told first.
    unread: bool,
    /// The harness's LAN: this watch's own asking, ended with it.
    _asking: Option<TestWatching>,
}

impl Watch {
    fn new(known: tokio::sync::watch::Receiver<Known>, me: Fingerprint, asking: Option<TestWatching>) -> Watch {
        Watch { known, told: Known::new(), next: VecDeque::new(), me, unread: true, _asking: asking }
    }

    /// The next machine found or gone, waiting for one: every machine
    /// known when the watch began first. `None` once the looking has
    /// ended by itself (its LAN is gone). Safe to drop while it waits.
    pub async fn next(&mut self) -> Option<Seen> {
        loop {
            if let Some(seen) = self.next.pop_front() {
                return Some(seen);
            }
            if !self.unread {
                self.known.changed().await.ok()?;
            }
            self.unread = false;
            let mut now = self.known.borrow_and_update().clone();
            now.remove(&self.me.0);
            for fp in self.told.keys().filter(|fp| !now.contains_key(*fp)) {
                self.next.push_back(Seen::Gone(Fingerprint(*fp)));
            }
            for (fp, n) in &now {
                if self.told.get(fp) != Some(n) {
                    self.next.push_back(Seen::Found(n.clone()));
                }
            }
            self.told = now;
        }
    }
}

/// Where a daemon announces and browses.
#[derive(Clone)]
pub struct Lan(Arc<Kind>);

enum Kind {
    Off,
    Mdns(Mdns),
    Test { at: SocketAddr, announcing: Mutex<Option<Announcing>> },
}

impl std::fmt::Debug for Lan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &*self.0 {
            Kind::Off => f.write_str("Lan(off)"),
            Kind::Mdns(_) => f.write_str("Lan(mdns)"),
            Kind::Test { at, .. } => write!(f, "Lan(test at {at})"),
        }
    }
}

/// An announcement on the harness's LAN, said again every [`REFRESH`].
struct Announcing {
    record: Record,
    task: tokio::task::AbortHandle,
}

impl Drop for Announcing {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Lan {
    /// Nowhere: nothing is announced, and a browse finds nothing.
    pub fn off() -> Lan {
        Lan(Arc::new(Kind::Off))
    }

    /// mDNS, on every interface the OS has: only for `yori daemon` on a
    /// real machine, never in a test.
    pub fn mdns() -> Lan {
        Lan(Arc::new(Kind::Mdns(Mdns::default())))
    }

    /// The harness's LAN at `at`, which must be on loopback.
    pub fn test(at: SocketAddr) -> Result<Lan> {
        if !at.ip().is_loopback() {
            bail!("{TEST_LAN_VAR} must be an address on loopback, not {at}");
        }
        Ok(Lan(Arc::new(Kind::Test { at, announcing: Mutex::new(None) })))
    }

    /// From [`TEST_LAN_VAR`] if it is set (refused unless it is a loopback
    /// address), else mDNS.
    pub fn from_env() -> Result<Lan> {
        match std::env::var(TEST_LAN_VAR) {
            Ok(v) => Lan::test(v.parse().with_context(|| format!("{TEST_LAN_VAR}={v:?} isn't an address"))?),
            Err(std::env::VarError::NotPresent) => Ok(Lan::mdns()),
            Err(_) => bail!("{TEST_LAN_VAR} isn't text"),
        }
    }

    pub fn is_off(&self) -> bool {
        matches!(*self.0, Kind::Off)
    }

    /// The harness's LAN: a machine reports no addresses of its own then.
    pub fn is_test(&self) -> bool {
        matches!(*self.0, Kind::Test { .. })
    }

    /// Announce `record` (in place of what was announced), or nothing.
    /// On the harness's LAN it needs a tokio runtime.
    pub fn announce(&self, record: Option<Record>) {
        match &*self.0 {
            Kind::Off => {}
            Kind::Mdns(m) => m.announce(record),
            Kind::Test { at, announcing } => {
                let mut now = announcing.lock().unwrap();
                if now.as_ref().map(|a| &a.record) == record.as_ref() {
                    return;
                }
                if let Some(old) = now.take() {
                    say(*at, LanMsg::Withdraw { fp: old.record.fingerprint.hex() });
                }
                if let Some(record) = record {
                    let (at, msg) = (*at, LanMsg::Announce(LanRecord::from(&record)));
                    // Said before this returns, then again every REFRESH: a
                    // browse sent after it (by someone this daemon answered
                    // since: a key code) finds it, never the one before.
                    say(at, msg.clone());
                    let task = tokio::spawn(async move {
                        loop {
                            tokio::time::sleep(REFRESH).await;
                            say(at, msg.clone());
                        }
                    })
                    .abort_handle();
                    *now = Some(Announcing { record, task });
                }
            }
        }
    }

    /// The machines announcing nearby, but `me`: at most [`MAX_NEARBY`],
    /// within [`BROWSE_TIME`].
    pub async fn browse(&self, me: Fingerprint) -> Result<Vec<Nearby>> {
        let mut found = match &*self.0 {
            Kind::Off => bail!("this daemon doesn't look for machines on the LAN (it runs inside another program)"),
            Kind::Mdns(m) => m.browse().await?,
            Kind::Test { at, .. } => test_browse(*at, me).await?,
        };
        found.retain(|n| n.record.fingerprint != me);
        let mut seen = std::collections::BTreeSet::new();
        found.retain(|n| seen.insert(n.record.fingerprint.0));
        found.truncate(MAX_NEARBY);
        Ok(found)
    }

    /// Watch the machines announcing nearby, but `me`: each told as it is
    /// found and as it goes ([`Watch::next`]), at most [`MAX_NEARBY`] at
    /// once, for as long as the watch is kept. Looking starts with the
    /// first watch and stops with the last. Needs a tokio runtime.
    pub fn watch(&self, me: Fingerprint) -> Result<Watch> {
        match &*self.0 {
            Kind::Off => bail!("this daemon doesn't look for machines on the LAN (it runs inside another program)"),
            Kind::Mdns(m) => Ok(Watch::new(m.watch()?, me, None)),
            Kind::Test { at, .. } => {
                let (known, asking) = test_watch(*at, me)?;
                Ok(Watch::new(known, me, Some(asking)))
            }
        }
    }
}

impl Drop for Kind {
    fn drop(&mut self) {
        if let Kind::Test { at, announcing } = self
            && let Some(a) = announcing.get_mut().unwrap().take()
        {
            say(*at, LanMsg::Withdraw { fp: a.record.fingerprint.hex() });
        }
    }
}

#[cfg(test)]
mod tests;
