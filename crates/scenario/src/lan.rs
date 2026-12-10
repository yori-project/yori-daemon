//! The run's LAN: where its machines
//! announce themselves and find each other, in place of mDNS.
//!
//! One UDP socket on loopback, at a port the OS picks, per run. Every
//! machine's daemon is given its address (`YORI_TEST_LAN` for a process
//! machine, its `Config` for an in-process one), so it announces there and
//! browses there, and nowhere else: nothing is ever multicast, and nothing
//! reaches a real network. It takes datagrams only from loopback, and
//! answers a browse only from one of the run's machines (known by its key's
//! fingerprint), listing only the run's other machines that announced
//! themselves, each at the address **the run's network** gives the browser
//! for it ([`crate::Link::address_of`]): a machine found nearby is dialed
//! through the run's link, never around it. A machine's own addresses are
//! never used. A watch (a daemon telling the machines nearby as it finds
//! them) is a browse answered again, to
//! where it came from, as soon as its answer changes: when a machine
//! announces or withdraws, with nothing waited for, and within a second
//! of one that only stopped saying it is there.

use crate::Machine;
use crate::net::Net;
use anyhow::{Context as _, Result};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use yori_net::nearby::{LanMsg, LanNearby, LanRecord, MAX_DATAGRAM, MAX_NEARBY, REFRESH};

/// An announcement not said again for this long is forgotten.
const FORGET: Duration = Duration::from_secs(3 * REFRESH.as_secs());

/// The most announcements kept at once.
const MAX_ANNOUNCED: usize = 64;

/// The most watches kept at once.
const MAX_WATCHES: usize = 64;

/// How often the watches' answers are worked out again with nothing
/// said: an announcement forgotten, or a machine that had announced
/// before it listened.
const SETTLE: Duration = Duration::from_secs(1);

/// A watch: who watches, where its answers go, when it last asked, and
/// what it was answered last (the announcements that answer was worked
/// out from, and whether each of them was placed).
struct Watching {
    fp: String,
    from: SocketAddr,
    heard: Instant,
    sent: Option<Vec<LanNearby>>,
    settled: Option<Vec<LanRecord>>,
}

/// The run's LAN. Cheap to clone; closed when the run ends.
#[derive(Clone)]
pub(crate) struct Lan(Arc<Inner>);

struct Inner {
    at: SocketAddr,
    machines: Mutex<Vec<Machine>>,
    announced: Mutex<BTreeMap<String, (LanRecord, Instant)>>,
    watches: Mutex<BTreeMap<u64, Watching>>,
    /// Something a watch's answer depends on changed.
    changed: Arc<tokio::sync::Notify>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl Lan {
    /// A LAN for the run whose network is `net`.
    pub(crate) async fn start(net: Net) -> Result<Lan> {
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.context("the run's LAN")?;
        let at = socket.local_addr()?;
        let lan = Lan(Arc::new(Inner {
            at,
            machines: Mutex::new(Vec::new()),
            announced: Mutex::new(BTreeMap::new()),
            watches: Mutex::new(BTreeMap::new()),
            changed: Arc::new(tokio::sync::Notify::new()),
            tasks: Mutex::new(Vec::new()),
        }));
        let socket = Arc::new(socket);
        let serving = tokio::spawn(serve(Arc::downgrade(&lan.0), socket.clone(), net.clone())).abort_handle();
        let telling = tokio::spawn(tell_watches(Arc::downgrade(&lan.0), socket, net)).abort_handle();
        lan.0.tasks.lock().unwrap().extend([serving, telling]);
        Ok(lan)
    }

    /// Where the run's machines announce and browse.
    pub(crate) fn address(&self) -> SocketAddr {
        self.0.at
    }

    /// `m` is one of the run's machines: it may browse, and be found.
    pub(crate) fn add(&self, m: &Machine) {
        self.0.machines.lock().unwrap().push(m.clone());
    }

    /// The machines announcing themselves now, by name.
    #[cfg(test)]
    pub(crate) fn announced(&self) -> Vec<String> {
        let now = Instant::now();
        let a = self.0.announced.lock().unwrap();
        a.values().filter(|(_, at)| now.duration_since(*at) < FORGET).map(|(r, _)| r.name.clone()).collect()
    }

    /// Stop its tasks. Never panics on a lock a panicking thread left
    /// poisoned: it runs from destructors.
    pub(crate) fn close(&self) {
        for t in self.0.tasks.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            t.abort();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        for t in self.tasks.get_mut().unwrap_or_else(PoisonError::into_inner).drain(..) {
            t.abort();
        }
    }
}

/// The run's machine whose key has `fingerprint` (16 hex digits).
fn machine_of(machines: &[Machine], fingerprint: &str) -> Option<Machine> {
    machines.iter().find(|m| m.device_key().is_ok_and(|k| k.public().fingerprint().hex() == fingerprint)).cloned()
}

async fn serve(lan: std::sync::Weak<Inner>, socket: Arc<tokio::net::UdpSocket>, net: Net) {
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let mut errors = 0u32;
    loop {
        let (n, from) = match socket.recv_from(&mut buf).await {
            Ok(r) => {
                errors = 0;
                r
            }
            Err(_) => {
                errors += 1;
                if errors > 64 {
                    return;
                }
                continue;
            }
        };
        if !from.ip().is_loopback() {
            continue;
        }
        let Some(lan) = lan.upgrade() else { return };
        match LanMsg::decode(&buf[..n]) {
            Some(LanMsg::Announce(r)) if r.read().is_some() => {
                let mut a = lan.announced.lock().unwrap();
                let now = Instant::now();
                a.retain(|_, (_, at)| now.duration_since(*at) < FORGET);
                if a.len() < MAX_ANNOUNCED || a.contains_key(&r.fp) {
                    a.insert(r.fp.clone(), (r, now));
                }
                lan.changed.notify_one();
            }
            Some(LanMsg::Withdraw { fp }) => {
                lan.announced.lock().unwrap().remove(&fp);
                lan.changed.notify_one();
            }
            Some(LanMsg::Watch { fp, id }) => {
                let mut w = lan.watches.lock().unwrap();
                let now = Instant::now();
                w.retain(|_, w| now.duration_since(w.heard) < FORGET);
                let room = w.len() < MAX_WATCHES;
                match w.get_mut(&id) {
                    // Said again: kept, and answered only when its answer changes.
                    Some(known) if known.fp == fp && known.from == from => known.heard = now,
                    Some(_) => {}
                    None if room => {
                        w.insert(id, Watching { fp, from, heard: now, sent: None, settled: None });
                        lan.changed.notify_one();
                    }
                    None => {}
                }
            }
            Some(LanMsg::Unwatch { id }) => {
                lan.watches.lock().unwrap().remove(&id);
            }
            Some(LanMsg::Browse { fp }) => {
                let machines = lan.machines.lock().unwrap().clone();
                let now = Instant::now();
                let announced: Vec<LanRecord> = lan
                    .announced
                    .lock()
                    .unwrap()
                    .values()
                    .filter(|(r, at)| now.duration_since(*at) < FORGET && r.fp != fp)
                    .map(|(r, _)| r.clone())
                    .take(MAX_NEARBY)
                    .collect();
                let (socket, net) = (socket.clone(), net.clone());
                // Answered in a task of its own: learning where each machine
                // listens asks its daemon.
                tokio::spawn(async move {
                    let list = match machine_of(&machines, &fp) {
                        Some(browser) => nearby_for(&browser, &machines, announced, &net).await.0,
                        // Not one of the run's machines: nobody is nearby for it.
                        None => Vec::new(),
                    };
                    let _ = socket.send_to(&LanMsg::Nearby(list).encode(), from).await;
                });
            }
            _ => {}
        }
    }
}

/// Answer each watch whose answer changed: as soon as something it
/// depends on does (`changed`), and every [`SETTLE`] besides. One at a
/// time, so a watch's answers arrive in the order they were worked out.
async fn tell_watches(lan: std::sync::Weak<Inner>, socket: Arc<tokio::net::UdpSocket>, net: Net) {
    let Some(changed) = lan.upgrade().map(|l| l.changed.clone()) else { return };
    let mut settle = tokio::time::interval(SETTLE);
    settle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = changed.notified() => {}
            _ = settle.tick() => {}
        }
        let Some(lan) = lan.upgrade() else { return };
        let now = Instant::now();
        let watches: Vec<(u64, String, SocketAddr, Option<Vec<LanRecord>>)> = {
            let mut w = lan.watches.lock().unwrap();
            w.retain(|_, w| now.duration_since(w.heard) < FORGET);
            w.iter().map(|(id, w)| (*id, w.fp.clone(), w.from, w.settled.clone())).collect()
        };
        if watches.is_empty() {
            continue;
        }
        let machines = lan.machines.lock().unwrap().clone();
        for (id, fp, from, settled) in watches {
            let announced: Vec<LanRecord> = lan
                .announced
                .lock()
                .unwrap()
                .values()
                .filter(|(r, at)| now.duration_since(*at) < FORGET && r.fp != fp)
                .map(|(r, _)| r.clone())
                .take(MAX_NEARBY)
                .collect();
            // Worked out from these already, each one placed: the same answer.
            if settled.as_ref() == Some(&announced) {
                continue;
            }
            let (list, placed) = match machine_of(&machines, &fp) {
                Some(watcher) => nearby_for(&watcher, &machines, announced.clone(), &net).await,
                // Not one of the run's machines: nobody is nearby for it.
                None => (Vec::new(), true),
            };
            let tell = {
                let mut w = lan.watches.lock().unwrap();
                let Some(w) = w.get_mut(&id) else { continue };
                w.settled = placed.then_some(announced);
                let tell = w.sent.as_ref() != Some(&list);
                if tell {
                    w.sent = Some(list.clone());
                }
                tell
            };
            if tell {
                let _ = socket.send_to(&LanMsg::Nearby(list).encode(), from).await;
            }
        }
    }
}

/// What `browser` finds nearby: each of `announced` that is one of the
/// run's machines, at the address the run's link gives `browser` for it;
/// and whether each of them was placed (false while one that announced
/// doesn't listen yet, or has no link: asked again, it may be).
async fn nearby_for(
    browser: &Machine,
    machines: &[Machine],
    announced: Vec<LanRecord>,
    net: &Net,
) -> (Vec<LanNearby>, bool) {
    let mut list = Vec::new();
    let mut placed = true;
    for record in announced {
        let Some(m) = machine_of(machines, &record.fp) else { continue };
        if m.name() == browser.name() {
            continue;
        }
        let address = match m.learns_its_endpoint().await {
            Ok(Some(_)) => net.between(browser, &m).and_then(|link| link.address_of(&m)).ok(),
            _ => None,
        };
        match address {
            Some(address) => list.push(LanNearby { record, address: address.to_string() }),
            None => placed = false,
        }
    }
    (list, placed)
}

/// On process machines: the LAN's rule (one run's machines only) doesn't
/// depend on how a daemon runs, and the core runs no daemon of its own.
#[cfg(test)]
mod tests {
    use crate::World;
    use crate::client::Reply;
    use crate::wait::CHECK_TIMEOUT;
    use yori_net::nearby::Record;
    use yori_proto::{ClientMsg, Fingerprint, Role, ServerMsg};

    #[tokio::test]
    async fn the_lan_is_shared_by_one_runs_machines_only() {
        crate::end_hooks::as_the_cores_tests();
        let mut w = World::new("the run's LAN").unwrap();
        let studio = w.machine("studio").await.unwrap();
        let laptop = w.machine("laptop").await.unwrap();
        let lan = w.lan().unwrap().clone();
        assert!(lan.address().ip().is_loopback());
        // Someone who isn't one of the run's machines announces itself there.
        let stranger = yori_net::nearby::Lan::test(lan.address()).unwrap();
        let theirs = Fingerprint([9; 8]);
        stranger.announce(Some(Record { name: "stranger".into(), fingerprint: theirs, port: 4710, tag: None }));
        // Nothing announces studio until it listens: its pairing window.
        let bob = studio.connect("bob", Role::Owner).await.unwrap();
        let opened = bob.request(|id| ClientMsg::PairOpen { id }, CHECK_TIMEOUT).await.unwrap();
        assert!(matches!(opened, Some(Reply::Answer(ref a)) if matches!(**a, ServerMsg::Pairing { .. })), "{opened:?}");
        // Each announces every few seconds: a deadline in seconds, not a
        // count of tries.
        let _ = crate::wait::poll(CHECK_TIMEOUT, || async {
            let now = lan.announced();
            if now.contains(&"studio".to_string()) && now.contains(&"stranger".to_string()) { Ok(()) } else { Err(()) }
        })
        .await;
        assert!(lan.announced().contains(&"studio".to_string()), "{:?}", lan.announced());

        // The laptop finds studio only, at the address the run's link gives
        // it, never studio's own; the stranger isn't one of the run's.
        let alice = laptop.connect("alice", Role::Owner).await.unwrap();
        let found = match alice.request(|id| ClientMsg::Nearby { id }, CHECK_TIMEOUT).await.unwrap() {
            Some(Reply::Answer(a)) => match *a {
                ServerMsg::Nearby { machines, .. } => machines,
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        let link = w.net().between(&laptop, &studio).unwrap();
        let names: Vec<(&str, &str)> = found.iter().map(|m| (m.name.as_str(), m.addresses[0].as_str())).collect();
        let via = link.address_of(&studio).unwrap().to_string();
        assert_eq!(names, [("studio", via.as_str())]);
        assert_ne!(found[0].addresses[0].parse().ok(), studio.endpoint());
        // And a browse by someone who isn't one of the run's finds nobody.
        assert!(stranger.browse(theirs).await.unwrap().is_empty());
        bob.close();
        alice.close();
        w.finish().await.unwrap();
    }

    /// A daemon that watches is told each
    /// of the run's machines as it announces and as it withdraws, with
    /// nothing asked again.
    #[tokio::test]
    async fn a_watch_on_the_runs_lan_is_told_a_machine_as_it_announces_and_as_it_withdraws() {
        crate::end_hooks::as_the_cores_tests();
        let mut w = World::new("a watch on the run's LAN").unwrap();
        let studio = w.machine("studio").await.unwrap();
        let laptop = w.machine("laptop").await.unwrap();
        // The laptop watches before anyone announces: nobody is nearby.
        let alice = laptop.connect("alice", Role::Owner).await.unwrap();
        let watching = alice.request(|id| ClientMsg::WatchNearby { id }, CHECK_TIMEOUT).await.unwrap();
        let told = matches!(watching, Some(Reply::Answer(ref a)) if matches!(**a, ServerMsg::WatchingNearby { .. }));
        assert!(told, "{watching:?}");
        assert!(alice.with(|v| v.nearby.is_empty()));
        // Studio opens its pairing window, so it announces: the laptop is
        // told, at the address the run's link gives it, having asked nothing.
        let asked = alice.mark();
        let bob = studio.connect("bob", Role::Owner).await.unwrap();
        let opened = bob.request(|id| ClientMsg::PairOpen { id }, CHECK_TIMEOUT).await.unwrap();
        assert!(matches!(opened, Some(Reply::Answer(ref a)) if matches!(**a, ServerMsg::Pairing { .. })), "{opened:?}");
        let names = || alice.with(|v| v.nearby.iter().map(|m| (m.name.clone(), m.addresses.clone())).collect());
        let found: Result<Vec<(String, Vec<String>)>, ()> = crate::wait::poll(CHECK_TIMEOUT, || async {
            let now: Vec<(String, Vec<String>)> = names();
            if now.is_empty() { Err(()) } else { Ok(now) }
        })
        .await;
        let via = w.net().between(&laptop, &studio).unwrap().address_of(&studio).unwrap().to_string();
        assert_eq!(found, Ok(vec![("studio".to_string(), vec![via])]));
        // The window closes (its connection ends): studio withdraws, and is gone.
        bob.close();
        let gone =
            crate::wait::poll(CHECK_TIMEOUT, || async { if names().is_empty() { Ok(()) } else { Err(()) } }).await;
        assert_eq!(gone, Ok(()), "{:?}", names());
        assert_eq!(alice.mark(), asked, "told, with nothing asked and answered meanwhile");
        alice.close();
        w.finish().await.unwrap();
    }
}
