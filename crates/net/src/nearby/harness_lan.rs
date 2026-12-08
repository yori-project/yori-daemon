//! The harness's LAN: what a daemon says to it and asks of it, as JSON
//! datagrams on loopback, for the scenario harness only.

use super::{BROWSE_TIME, Known, MAX_DATAGRAM, MAX_NEARBY, Nearby, REFRESH, Record};
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use yori_proto::Fingerprint;

/// A watch's asking on the harness's LAN: said again every [`REFRESH`],
/// and taken back when the watch is dropped.
pub(super) struct TestWatching {
    at: SocketAddr,
    id: u64,
    task: tokio::task::AbortHandle,
}

impl Drop for TestWatching {
    fn drop(&mut self) {
        self.task.abort();
        say(self.at, LanMsg::Unwatch { id: self.id });
    }
}

/// A record as the harness's LAN carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanRecord {
    pub name: String,
    pub fp: String,
    pub port: u16,
    #[serde(default)]
    pub tag: Option<String>,
}

impl From<&Record> for LanRecord {
    fn from(r: &Record) -> LanRecord {
        LanRecord {
            name: r.name.clone(),
            fp: r.fingerprint.hex(),
            port: r.port,
            tag: r.tag.map(|t| format!("{t:04x}")),
        }
    }
}

impl LanRecord {
    pub fn read(&self) -> Option<Record> {
        Record::read(&self.name, &self.fp, self.port, self.tag.as_deref())
    }
}

/// A datagram on the harness's LAN (JSON): a daemon's announcement, its
/// withdrawal, a browse (saying who browses, so the harness answers with
/// the addresses the run's network gives that machine), and the answer;
/// a watch (a browse answered again, to where it came from, whenever the
/// answer changes, while it is said again every [`REFRESH`]: `id` is the
/// watch's own) and its end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanMsg {
    Announce(LanRecord),
    Withdraw {
        fp: String,
    },
    Browse {
        fp: String,
    },
    Nearby(Vec<LanNearby>),
    Watch {
        fp: String,
        id: u64,
    },
    Unwatch {
        id: u64,
    },
    /// To a watch, from the LAN: it tells this watch no more (a stand-in
    /// for the responder going, which ends a looking by itself).
    Stopped,
}

/// One machine in the harness's answer to a browse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanNearby {
    pub record: LanRecord,
    pub address: String,
}

impl LanMsg {
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a LAN message is always JSON")
    }

    pub fn decode(bytes: &[u8]) -> Option<LanMsg> {
        if bytes.len() > MAX_DATAGRAM {
            return None;
        }
        serde_json::from_slice(bytes).ok()
    }
}

/// One datagram to the harness's LAN, from a loopback socket of its own.
pub(super) fn say(at: SocketAddr, msg: LanMsg) {
    let from: SocketAddr = match at.ip() {
        IpAddr::V4(_) => "127.0.0.1:0".parse().expect("an address"),
        IpAddr::V6(_) => "[::1]:0".parse().expect("an address"),
    };
    if let Ok(s) = std::net::UdpSocket::bind(from) {
        let _ = s.send_to(&msg.encode(), at);
    }
}

/// Ask the harness's LAN who is nearby, as `me`.
pub(super) async fn test_browse(at: SocketAddr, me: Fingerprint) -> Result<Vec<Nearby>> {
    let from = if at.is_ipv4() { "127.0.0.1:0" } else { "[::1]:0" };
    let socket = tokio::net::UdpSocket::bind(from).await?;
    socket.send_to(&LanMsg::Browse { fp: me.hex() }.encode(), at).await?;
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let deadline = tokio::time::Instant::now() + BROWSE_TIME;
    loop {
        let (n, from) = match tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await {
            Ok(r) => r?,
            Err(_) => return Ok(Vec::new()),
        };
        if from != at {
            continue;
        }
        let Some(LanMsg::Nearby(list)) = LanMsg::decode(&buf[..n]) else { continue };
        return Ok(test_nearby(&list));
    }
}

/// The machines in an answer of the harness's LAN: each one a daemon
/// could have announced, at a loopback address (it only ever gives those).
fn test_nearby(list: &[LanNearby]) -> Vec<Nearby> {
    list.iter()
        .filter_map(|n| {
            let record = n.record.read()?;
            let address: SocketAddr = n.address.parse().ok()?;
            address.ip().is_loopback().then(|| Nearby { record, addresses: vec![address] })
        })
        .collect()
}

/// Watch the harness's LAN as `me`: ask it, again every [`REFRESH`] (it
/// forgets a watch not said again, as it does an announcement), and keep
/// what it answers, each time its answer changes.
pub(super) fn test_watch(
    at: SocketAddr,
    me: Fingerprint,
) -> Result<(tokio::sync::watch::Receiver<Known>, TestWatching)> {
    let socket = watch_socket(at)?;
    let id = watch_id()?;
    let (known, watching) = tokio::sync::watch::channel(Known::new());
    let ask = LanMsg::Watch { fp: me.hex(), id }.encode();
    let task = tokio::spawn(keep_watching(socket, at, ask, known)).abort_handle();
    Ok((watching, TestWatching { at, id, task }))
}

/// A loopback socket of the watch's own, of `at`'s family.
fn watch_socket(at: SocketAddr) -> Result<tokio::net::UdpSocket> {
    let from = if at.is_ipv4() { "127.0.0.1:0" } else { "[::1]:0" };
    let socket = std::net::UdpSocket::bind(from).context("watching the harness's LAN")?;
    socket.set_nonblocking(true)?;
    Ok(tokio::net::UdpSocket::from_std(socket)?)
}

/// A watch's own id, at random.
fn watch_id() -> Result<u64> {
    let mut id = [0u8; 8];
    getrandom::fill(&mut id).map_err(|e| anyhow::anyhow!("no random number for a watch: {e}"))?;
    Ok(u64::from_le_bytes(id))
}

/// Say `ask` to the LAN at `at` every [`REFRESH`], and keep in `known`
/// each answer from it, until it says it tells this watch no more.
async fn keep_watching(
    socket: tokio::net::UdpSocket,
    at: SocketAddr,
    ask: Vec<u8>,
    known: tokio::sync::watch::Sender<Known>,
) {
    let mut again = tokio::time::interval(REFRESH);
    let mut buf = vec![0u8; MAX_DATAGRAM];
    loop {
        tokio::select! {
            _ = again.tick() => {
                let _ = socket.send_to(&ask, at).await;
            }
            got = socket.recv_from(&mut buf) => {
                let Ok((n, from)) = got else { continue };
                if from != at {
                    continue;
                }
                match LanMsg::decode(&buf[..n]) {
                    Some(LanMsg::Nearby(list)) => keep(&known, known_of(&list)),
                    // The LAN tells this watch no more: it ends.
                    Some(LanMsg::Stopped) => return,
                    _ => {}
                }
            }
        }
    }
}

/// The machines in an answer, by fingerprint: at most [`MAX_NEARBY`], the
/// first of each.
fn known_of(list: &[LanNearby]) -> Known {
    let mut now = Known::new();
    for n in test_nearby(list) {
        if now.len() < MAX_NEARBY {
            now.entry(n.record.fingerprint.0).or_insert(n);
        }
    }
    now
}

/// Keep `now` in `known`, telling its watches only if it changed.
fn keep(known: &tokio::sync::watch::Sender<Known>, now: Known) {
    known.send_if_modified(|known| {
        let changed = *known != now;
        if changed {
            *known = now;
        }
        changed
    });
}
