//! Local loopback TCP forwards held in-process by a daemonless [`LocalHome`].
//!
//! Each forward listens on `127.0.0.1` and `::1` (when available) at the same
//! port as the remote Linux machine when free (or an OS-picked port), and
//! carries every TCP connection over a yielding `yori_net::quic::forward`
//! connection to that machine — identical wire framing and congestion
//! behaviour to `yori daemon`. Forwards end cleanly when stopped or when the
//! app exits.

use super::LocalHome;
use crate::forwards::{Forward, Forwarded};
use crate::{Error, Fingerprint};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{AbortHandle, JoinSet};
use yori_net::PublicKey;
use yori_net::quic::forward::{Refusal, STREAMS, carry};
use yori_net::quic::{ALPN_FORWARD_1, Connection, Timers};

type At = (PublicKey, u16);

const PICKS: usize = 8;
const ACCEPT_BACKOFF: Duration = Duration::from_millis(250);

/// All forwards held by a [`LocalHome`].
pub(crate) struct LocalForwards {
    held: Mutex<BTreeMap<At, Held>>,
    machines: Mutex<BTreeMap<PublicKey, Arc<ToMachine>>>,
    told: watch::Sender<Option<Vec<Forward>>>,
}

struct Held {
    local: u16,
    listening: Arc<Listening>,
    serving: AbortHandle,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

struct Listening(AtomicBool);

impl Listening {
    fn new() -> Arc<Listening> {
        Arc::new(Listening(AtomicBool::new(true)))
    }

    fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn set(&self, listening: bool) -> bool {
        self.0.swap(listening, Ordering::SeqCst) != listening
    }
}

struct ToMachine {
    dialed: AsyncMutex<Option<Result<Arc<Connection>, String>>>,
    dials: AtomicU64,
    room: Arc<Semaphore>,
}

impl ToMachine {
    fn new() -> Arc<ToMachine> {
        Arc::new(ToMachine {
            dialed: AsyncMutex::new(None),
            dials: AtomicU64::new(0),
            room: Arc::new(Semaphore::new(STREAMS as usize)),
        })
    }

    async fn room(&self) -> OwnedSemaphorePermit {
        self.room.clone().acquire_owned().await.expect("never closed")
    }

    async fn connection<F>(&self, dial: impl FnOnce() -> F) -> Result<Arc<Connection>, String>
    where
        F: Future<Output = Result<Connection, String>>,
    {
        let dials_before = self.dials.load(Ordering::Acquire);
        let mut dialed = self.dialed.lock().await;
        match dialed.as_ref() {
            Some(Ok(open)) if open.ended().is_none() => return Ok(open.clone()),
            Some(Err(why)) if self.dials.load(Ordering::Acquire) != dials_before => return Err(why.clone()),
            _ => {}
        }
        let result = dial().await.map(Arc::new);
        *dialed = Some(result.clone());
        self.dials.fetch_add(1, Ordering::Release);
        result
    }
}

impl Drop for ToMachine {
    fn drop(&mut self) {
        if let Some(Ok(conn)) = self.dialed.get_mut().take() {
            conn.close();
        }
    }
}

impl LocalForwards {
    pub(crate) fn new() -> Arc<LocalForwards> {
        Arc::new(LocalForwards {
            held: Mutex::default(),
            machines: Mutex::default(),
            told: watch::channel(Some(Vec::new())).0,
        })
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Option<Vec<Forward>>> {
        self.told.subscribe()
    }

    pub(crate) fn list(&self, home: &LocalHome) -> Vec<Forward> {
        let trust = home.trust.lock().unwrap();
        let held = self.held.lock().unwrap();
        held.iter()
            .map(|((key, port), h)| {
                let machine = trust.machine(key).map_or_else(|| key.fingerprint().short(), |m| m.name.clone());
                Forward {
                    machine,
                    fingerprint: Fingerprint(key.fingerprint().0),
                    port: *port,
                    local: h.local,
                    listening: h.listening.get(),
                }
            })
            .collect()
    }

    pub(crate) fn republish(&self, home: &LocalHome) {
        let list = self.list(home);
        let _ = self.told.send(Some(list));
    }

    /// Open (or return an already-held) forward to `port` on `machine`.
    pub(crate) async fn open(
        self: &Arc<Self>,
        home: &Arc<LocalHome>,
        machine: &str,
        port: u16,
        local: Option<u16>,
    ) -> Result<Forwarded, Error> {
        if port == 0 {
            return Err(Error::Refused("port 0 can't be forwarded".into()));
        }
        let info = home.find_machine_info(machine)?;
        let key = PublicKey::from_bytes(info.key).map_err(|e| Error::Refused(format!("{e:#}")))?;
        let at = (key, port);
        if let Some(existing) = self.existing(home, at) {
            return Ok(Forwarded { forward: existing, elsewhere: None });
        }
        let wanted = match local {
            Some(p) => Wanted::Exactly(p),
            None => Wanted::Preferably(port),
        };
        let bound = bind_loopback(wanted).map_err(Error::Refused)?;
        let listening = Listening::new();
        let to = self.to_machine(key);
        let serving = spawn_serving(Arc::downgrade(home), at, bound.listeners, listening.clone(), to);
        let forward = Forward {
            machine: info.name,
            fingerprint: Fingerprint(key.fingerprint().0),
            port,
            local: bound.port,
            listening: true,
        };
        self.held.lock().unwrap().insert(at, Held { local: bound.port, listening, serving });
        self.republish(home);
        Ok(Forwarded { forward, elsewhere: bound.elsewhere })
    }

    /// Stop the forward to `port` on `machine`.
    pub(crate) fn stop(&self, home: &LocalHome, machine: &str, port: u16) -> Result<(), Error> {
        let info = home.find_machine_info(machine)?;
        let key = PublicKey::from_bytes(info.key).map_err(|e| Error::Refused(format!("{e:#}")))?;
        let removed = self.held.lock().unwrap().remove(&(key, port));
        if removed.is_none() {
            return Err(Error::Refused(format!("{}:{port} isn't forwarded", info.name)));
        }
        self.prune_machine(&key);
        self.republish(home);
        Ok(())
    }

    /// Stop every forward held for `key` (called when a machine is forgotten).
    pub(crate) fn drop_machine(&self, home: &LocalHome, key: &PublicKey) {
        self.held.lock().unwrap().retain(|(k, _), _| k != key);
        self.machines.lock().unwrap().remove(key);
        self.republish(home);
    }

    fn existing(&self, home: &LocalHome, at: At) -> Option<Forward> {
        let held = self.held.lock().unwrap();
        let h = held.get(&at)?;
        let machine =
            home.trust.lock().unwrap().machine(&at.0).map_or_else(|| at.0.fingerprint().short(), |m| m.name.clone());
        Some(Forward {
            machine,
            fingerprint: Fingerprint(at.0.fingerprint().0),
            port: at.1,
            local: h.local,
            listening: h.listening.get(),
        })
    }

    fn to_machine(&self, key: PublicKey) -> Arc<ToMachine> {
        self.machines.lock().unwrap().entry(key).or_insert_with(ToMachine::new).clone()
    }

    fn prune_machine(&self, key: &PublicKey) {
        let still_held = self.held.lock().unwrap().keys().any(|(k, _)| k == key);
        if !still_held {
            self.machines.lock().unwrap().remove(key);
        }
    }
}

async fn accept_any(listeners: &[TcpListener]) -> std::io::Result<(TcpStream, SocketAddr)> {
    match listeners {
        [one] => one.accept().await,
        [first, second, ..] => tokio::select! {
            r = first.accept() => r,
            r = second.accept() => r,
        },
        [] => std::future::pending().await,
    }
}

fn spawn_serving(
    home: Weak<LocalHome>,
    at: At,
    listeners: Vec<TcpListener>,
    listening: Arc<Listening>,
    to: Arc<ToMachine>,
) -> AbortHandle {
    tokio::spawn(async move {
        let mut carrying = JoinSet::new();
        loop {
            let room = to.room().await;
            let accepted = accept_any(&listeners).await;
            while carrying.try_join_next().is_some() {}
            let tcp = match accepted {
                Ok((tcp, _)) => tcp,
                Err(_) => {
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                    continue;
                }
            };
            let home = home.clone();
            let to = to.clone();
            let listening = listening.clone();
            carrying.spawn(async move {
                let _room = room;
                carry_one(home, at, to, listening, tcp).await;
            });
        }
    })
    .abort_handle()
}

async fn carry_one(home: Weak<LocalHome>, at: At, to: Arc<ToMachine>, listening: Arc<Listening>, tcp: TcpStream) {
    let conn = match to.connection(|| dial_forward(home.clone(), at.0)).await {
        Ok(c) => c,
        Err(_) => return reset(tcp),
    };
    let stream = match conn.open_forward(at.1).await {
        Ok(s) => s,
        Err(_) => return reset(tcp),
    };
    let stream = stream.telling_its_answer(move |answer| {
        let now = !matches!(answer, Err(Refusal::NotListening));
        if listening.set(now)
            && let Some(home) = home.upgrade()
        {
            home.forwards().republish(&home);
        }
    });
    let _ = carry(tcp, stream).await;
}

async fn dial_forward(home: Weak<LocalHome>, key: PublicKey) -> Result<Connection, String> {
    let home = home.upgrade().ok_or_else(|| "the home has closed".to_string())?;
    let info = home.machine_info_of(&key).ok_or_else(|| "this home no longer dials that machine".to_string())?;
    let reach = yori_relay_client::Dialed::of(&info).map_err(|e| format!("{e:#}"))?;
    let dialer = home.dials().dialer(home.device_key().clone(), Timers::default());
    reach.dial(&dialer, ALPN_FORWARD_1).await.map_err(|e| e.to_string())
}

fn reset(tcp: TcpStream) {
    let _ = tcp.set_zero_linger();
    drop(tcp);
}

#[derive(Clone, Copy)]
enum Wanted {
    Exactly(u16),
    Preferably(u16),
}

struct Bound {
    port: u16,
    listeners: Vec<TcpListener>,
    elsewhere: Option<String>,
}

fn bind_loopback(wanted: Wanted) -> Result<Bound, String> {
    let addresses = [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)];
    match wanted {
        Wanted::Exactly(port) => bind_at(&addresses, port).map_err(|e| taken(port, e)),
        Wanted::Preferably(port) => bind_at(&addresses, port).or_else(|e| {
            let bound = bind_picked(&addresses)?;
            Ok(Bound { elsewhere: Some(taken(port, e)), ..bound })
        }),
    }
}

fn bind_picked(addresses: &[IpAddr]) -> Result<Bound, String> {
    let mut last = None;
    for _ in 0..PICKS {
        match bind_at(addresses, 0) {
            Ok(bound) => return Ok(bound),
            Err(e) => last = Some(e),
        }
    }
    let why = last.map_or_else(|| "no address to listen at".to_string(), |e| e.to_string());
    Err(format!("no port is free here at every loopback address: {why}"))
}

fn bind_at(addresses: &[IpAddr], port: u16) -> std::io::Result<Bound> {
    let mut bound = Bound { port, listeners: Vec::new(), elsewhere: None };
    for ip in addresses {
        match listen(SocketAddr::new(*ip, bound.port)) {
            Ok(listener) => {
                bound.port = listener.local_addr()?.port();
                bound.listeners.push(listener);
            }
            Err(e) if e.kind() == ErrorKind::AddrNotAvailable => continue,
            Err(e) => return Err(e),
        }
    }
    if bound.listeners.is_empty() {
        return Err(std::io::Error::new(ErrorKind::AddrNotAvailable, "no loopback address to listen at"));
    }
    Ok(bound)
}

fn listen(at: SocketAddr) -> std::io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(at)?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

fn taken(port: u16, e: std::io::Error) -> String {
    match e.kind() {
        ErrorKind::AddrInUse => format!("port {port} is taken here: {e}"),
        _ => format!("port {port} can't be listened at here: {e}"),
    }
}
