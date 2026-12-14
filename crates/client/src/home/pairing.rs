//! Outgoing pairing and LAN nearby discovery for a daemonless [`LocalHome`].
//!
//! Uses `yori_net::nearby` (`Lan::mdns()` in production, `Lan::test()` when
//! `YORI_TEST_LAN` is set in tests) and `yori_net::pair` + `yori_net::quic`
//! directly in-process. Incoming pairing windows (`open_pairing`) are
//! refused cleanly because a daemonless home binds no inbound listener.

use super::{LocalHome, PairedRecord};
use crate::{Error, Fingerprint, Nearby, NearbyEvent, PairWith};
use std::sync::Arc;
use tokio::sync::mpsc;
use yori_net::nearby::{Lan, Nearby as NetNearby, Seen};
use yori_net::pair::{self, Hello, Msg, Purpose, Session, Side, Welcome, Wire};
use yori_net::quic::{self, ALPN_PAIR, Connection, Dialer, Ended, PORT, Through, Timers};
use yori_net::relay::{KeyAddress, RelayAddress};
use yori_net::tls::Expect;
use yori_net::{DeviceKey, PublicKey};
use yori_proto::relay::JoinedAt;
use yori_proto::{Code, PairCode, PairEnd, PairPeer, ServerMsg};
use yori_relay_client::RelayAt;

type PairResult<T> = std::result::Result<T, String>;

fn err_str(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

fn lan_from_env() -> Result<Lan, Error> {
    Lan::from_env().map_err(|e| Error::NotAnswered(format!("LAN discovery unavailable: {e:#}")))
}

fn convert_nearby(n: NetNearby) -> Nearby {
    Nearby {
        name: n.record.name,
        fingerprint: Fingerprint(n.record.fingerprint.0),
        addresses: n.addresses.into_iter().map(|a| a.to_string()).collect(),
    }
}

/// One-shot LAN browse for nearby machines.
pub(crate) async fn nearby(home: &LocalHome) -> Result<Vec<Nearby>, Error> {
    let lan = lan_from_env()?;
    let own = home.device_key().public().fingerprint();
    let found = lan.browse(own).await.map_err(|e| Error::NotAnswered(format!("{e:#}")))?;
    Ok(found.into_iter().map(convert_nearby).collect())
}

/// Live LAN watch for Add a machine's card.
pub(crate) async fn watch_nearby(home: Arc<LocalHome>, told: mpsc::Sender<NearbyEvent>) {
    let lan = match lan_from_env() {
        Ok(lan) => lan,
        Err(e) => {
            let _ = told.send(NearbyEvent::Ended(e.to_string())).await;
            return;
        }
    };
    let own = home.device_key().public().fingerprint();
    let mut watch = match lan.watch(own) {
        Ok(w) => w,
        Err(e) => {
            let _ = told.send(NearbyEvent::Ended(format!("{e:#}"))).await;
            return;
        }
    };
    if told.send(NearbyEvent::Watching).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            _ = told.closed() => return,
            event = watch.next() => match event {
                Some(Seen::Found(n)) => {
                    if told.send(NearbyEvent::Found(convert_nearby(n))).await.is_err() {
                        return;
                    }
                }
                Some(Seen::Gone(fp)) => {
                    if told.send(NearbyEvent::Gone(Fingerprint(fp.0))).await.is_err() {
                        return;
                    }
                }
                None => {
                    let _ = told.send(NearbyEvent::Ended("nearby watch ended".into())).await;
                    return;
                }
            }
        }
    }
}

/// Where an outgoing pairing dials: a direct address or a `y1:` relay address.
enum PairAt {
    Address(String),
    Key(KeyAddress),
}

impl PairAt {
    fn read_with(text: &str, given: Option<[u8; 32]>) -> PairResult<(PairAt, Option<[u8; 32]>)> {
        let text = text.trim();
        let at = if let Some(by_key) = KeyAddress::read(text) {
            PairAt::Key(by_key.map_err(err_str)?)
        } else {
            yori_net::address::parse(text, PORT).map_err(err_str)?;
            PairAt::Address(text.to_string())
        };
        let key = match (&at, given) {
            (PairAt::Key(by_key), Some(g)) if g != *by_key.key.as_bytes() => {
                return Err("that key isn't the one in the `y1:` address".into());
            }
            (PairAt::Key(by_key), _) => Some(*by_key.key.as_bytes()),
            (PairAt::Address(_), g) => g,
        };
        Ok((at, key))
    }

    fn address(&self) -> Option<&str> {
        match self {
            PairAt::Address(a) => Some(a),
            PairAt::Key(_) => None,
        }
    }

    fn relay(&self) -> Option<RelayAddress> {
        match self {
            PairAt::Address(_) => None,
            PairAt::Key(by_key) => Some(by_key.relay.clone()),
        }
    }

    async fn dial(&self, dialer: &Dialer, expect: Expect) -> Result<Connection, quic::DialError> {
        match self {
            PairAt::Address(address) => {
                let dialed = dialer.dial("the machine", std::slice::from_ref(address), expect, ALPN_PAIR).await;
                dialed.map_err(|e| e.at(address))
            }
            PairAt::Key(by_key) => {
                let through = Through { relay: Arc::new(RelayAt::of(&by_key.relay)), key: by_key.key };
                dialer.dial_through(&through.machine_by_key(), &[], &through, ALPN_PAIR).await
            }
        }
    }
}

/// Channels and task handle returned by [`start_pair`].
pub(crate) struct StartedPair {
    pub(crate) inbox: mpsc::UnboundedReceiver<ServerMsg>,
    pub(crate) answers: mpsc::UnboundedSender<(u64, bool)>,
    pub(crate) task: tokio::task::AbortHandle,
}

/// Start an outgoing pairing task against `address`, returning the inbox of
/// pairing events, the channel for user confirmations `(attempt, yes)`, and
/// the task's abort handle.
pub(crate) fn start_pair(home: Arc<LocalHome>, address: String, with: PairWith) -> Result<StartedPair, Error> {
    let given_key = match &with.key {
        Some(k) => Some(*PublicKey::parse(k).map_err(|e| Error::NotAnswered(format!("{e:#}")))?.as_bytes()),
        None => None,
    };
    let (at, key) = PairAt::read_with(&address, given_key).map_err(Error::Refused)?;
    let me = home.device_key().clone();
    let fp = with.fingerprint.map(|f| yori_proto::Fingerprint(f.0));
    let expect = expected_peer(&me, key, fp).map_err(Error::Refused)?;
    let (tx, inbox) = mpsc::unbounded_channel();
    let (answers_tx, answers_rx) = mpsc::unbounded_channel();
    let mut job = PairJob { home, me, at, expect, custom_name: with.name, tx: tx.clone(), answers: answers_rx };
    let task = tokio::spawn(async move {
        let outcome = job.run().await;
        let (end, why) = match outcome {
            Ok((name, fingerprint, let_in_by)) => (
                PairEnd::Paired { name: name.clone(), fingerprint, let_in_by: Some(let_in_by) },
                format!("paired with {name}"),
            ),
            Err(why) => (PairEnd::Refused(why.clone()), why),
        };
        let _ = tx.send(ServerMsg::PairEnded(end));
        let _ = tx.send(ServerMsg::PairClosed { why });
    });
    Ok(StartedPair { inbox, answers: answers_tx, task: task.abort_handle() })
}

fn expected_peer(me: &DeviceKey, key: Option<[u8; 32]>, fp: Option<yori_proto::Fingerprint>) -> PairResult<Expect> {
    match (key, fp) {
        (Some(k), _) => {
            let k = PublicKey::from_bytes(k).map_err(err_str)?;
            if k == me.public() {
                return Err("that is this machine's own key: a machine never pairs with itself".into());
            }
            if fp.is_some_and(|f| f != k.fingerprint()) {
                return Err("that key doesn't have the fingerprint given with it".into());
            }
            Ok(Expect::Key(k))
        }
        (None, Some(f)) => {
            if f == me.public().fingerprint() {
                return Err("that is this machine's own fingerprint: a machine never pairs with itself".into());
            }
            Ok(Expect::Fingerprint(f))
        }
        (None, None) => Ok(Expect::Any),
    }
}

/// State owned by one outgoing pairing task.
struct PairJob {
    home: Arc<LocalHome>,
    me: DeviceKey,
    at: PairAt,
    expect: Expect,
    custom_name: Option<String>,
    tx: mpsc::UnboundedSender<ServerMsg>,
    answers: mpsc::UnboundedReceiver<(u64, bool)>,
}

impl PairJob {
    async fn run(&mut self) -> PairResult<(String, yori_proto::Fingerprint, [u8; 32])> {
        let dialer = self.home.dials().dialer(self.me.clone(), Timers::default()).patience(pair::message_time());
        let conn = self.at.dial(&dialer, self.expect).await.map_err(|e| e.to_string())?;
        let result = self.on_conn(&conn).await;
        let result = match (result, conn.ended()) {
            (Err(_), Some(Ended::Refused(why) | Ended::Busy(why))) => Err(why),
            (r, _) => r,
        };
        tokio::spawn(async move { conn.close_within(std::time::Duration::from_millis(500)).await });
        result
    }

    async fn on_conn(&mut self, conn: &Connection) -> PairResult<(String, yori_proto::Fingerprint, [u8; 32])> {
        let session = Session::of(conn, Side::Dialer, self.me.public()).map_err(err_str)?;
        let peer = conn.peer();
        self.home.trust.lock().unwrap().has_room_for(&peer, false).map_err(err_str)?;
        let mut wire = open_wire(conn).await?;
        let (welcome, told_relay) = say_hello(&self.home, &mut wire).await?;
        let code = pair::exchange(Side::Dialer, &session, &mut wire).await.map_err(err_str)?;

        let theirs = yori_net::name::usable_name(&welcome.name).unwrap_or_else(|| "unnamed".into());
        let attempt = 1u64;
        self.send_code(attempt, &peer, &welcome, code.digits());

        confirm_both(&mut wire, attempt, &self.tx, &mut self.answers).await?;
        let let_in_by = recv_paired(&mut wire, &theirs).await?;
        let recorded = self.record_peer(conn, &welcome, told_relay, let_in_by).await?;
        Ok((recorded, peer.fingerprint(), let_in_by))
    }

    fn send_code(&self, attempt: u64, peer: &PublicKey, welcome: &Welcome, digits: String) {
        let shown = PairPeer {
            name: yori_net::name::usable_name(&welcome.name).unwrap_or_else(|| "unnamed".into()),
            user: yori_net::name::peer_text(&welcome.user),
            fingerprint: peer.fingerprint(),
            key: *peer.as_bytes(),
            address: self.at.address().unwrap_or_default().to_string(),
        };
        let _ = self.tx.send(ServerMsg::PairCode(PairCode { attempt, peer: shown, both: false, code: Code(digits) }));
    }

    async fn record_peer(
        &mut self,
        conn: &Connection,
        welcome: &Welcome,
        told_relay: Option<RelayAddress>,
        let_in_by: [u8; 32],
    ) -> PairResult<String> {
        let theirs = yori_net::name::usable_name(&welcome.name).unwrap_or_else(|| "unnamed".into());
        let record = PairedRecord {
            key: conn.peer(),
            name: self.custom_name.take().unwrap_or(theirs),
            addresses: collect_addresses(&self.at, welcome),
            relay: peer_relay_of(conn, told_relay, &self.at),
            letter: PublicKey::from_bytes(let_in_by).map_err(err_str)?,
        };
        self.home.record_paired(record).await.map_err(|e| e.to_string())
    }
}

async fn open_wire(conn: &Connection) -> PairResult<Wire> {
    let (send, recv) = conn.open_stream().await.map_err(err_str)?;
    Ok(Wire::new(pair::major_of(conn).map_err(err_str)?, recv, send))
}

async fn say_hello(home: &LocalHome, wire: &mut Wire) -> PairResult<(Welcome, Option<RelayAddress>)> {
    let hello = Hello {
        purpose: Purpose::Pair { both: false },
        name: home.machine_name().to_string(),
        user: home.user_name().to_string(),
        addresses: Vec::new(),
        capabilities: pair::own_capabilities(),
    };
    wire.send(&Msg::Hello(hello)).await.map_err(err_str)?;
    wire.send_home_relay(None).await.map_err(err_str)?;
    let welcome = match wire.recv().await.map_err(err_str)? {
        Msg::Welcome(w) => w,
        Msg::Refused(why) => return Err(yori_net::name::peer_text(&why)),
        other => return Err(format!("unexpected {} while starting pairing", other.kind())),
    };
    let relay = wire.recv_home_relay().await.map_err(err_str)?;
    Ok((welcome, relay))
}

async fn confirm_both(
    wire: &mut Wire,
    attempt: u64,
    tx: &mpsc::UnboundedSender<ServerMsg>,
    answers: &mut mpsc::UnboundedReceiver<(u64, bool)>,
) -> PairResult<()> {
    let deadline = tokio::time::Instant::now() + pair::people_time();
    let mut we_said_yes = false;
    let mut peer_said_yes = false;
    while !(we_said_yes && peer_said_yes) {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                let _ = wire.send(&Msg::Refused("timed out waiting for confirmation".into())).await;
                return Err("timed out waiting for confirmation".into());
            }
            ans = answers.recv(), if !we_said_yes => {
                we_said_yes = handle_user_answer(ans, attempt, wire).await?;
            }
            msg = wire.recv(), if !peer_said_yes => {
                peer_said_yes = handle_peer_confirm(msg.map_err(err_str)?, tx)?;
            }
        }
    }
    Ok(())
}

async fn handle_user_answer(ans: Option<(u64, bool)>, attempt: u64, wire: &mut Wire) -> PairResult<bool> {
    match ans {
        Some((id, true)) if id == attempt => {
            wire.send(&Msg::Confirm(true)).await.map_err(err_str)?;
            Ok(true)
        }
        Some((id, false)) if id == attempt => {
            let _ = wire.send(&Msg::Confirm(false)).await;
            Err("pairing cancelled".into())
        }
        Some(_) => Ok(false),
        None => {
            let _ = wire.send(&Msg::Confirm(false)).await;
            Err("pairing cancelled".into())
        }
    }
}

fn handle_peer_confirm(msg: Msg, tx: &mpsc::UnboundedSender<ServerMsg>) -> PairResult<bool> {
    match msg {
        Msg::Confirm(true) => {
            let _ = tx.send(ServerMsg::PairConfirmed);
            Ok(true)
        }
        Msg::Confirm(false) => Err("the other side said the codes didn't match".into()),
        Msg::Refused(why) => Err(format!("{}: nothing was paired", yori_net::name::peer_text(&why))),
        other => Err(format!("unexpected {} while waiting for confirmation", other.kind())),
    }
}

async fn recv_paired(wire: &mut Wire, theirs: &str) -> PairResult<[u8; 32]> {
    match wire.recv().await {
        Ok(Msg::Paired { let_in_by }) => Ok(let_in_by),
        Ok(Msg::Refused(why)) => Err(format!("{}: nothing was paired", yori_net::name::peer_text(&why))),
        Ok(other) => Err(format!("{theirs} sent {} where Paired was due", other.kind())),
        Err(e) => Err(err_str(e)),
    }
}

fn collect_addresses(at: &PairAt, welcome: &Welcome) -> Vec<String> {
    let told = welcome.addresses.iter().filter(|a| yori_net::address::parse(a, PORT).is_ok());
    at.address().into_iter().map(str::to_string).chain(told.cloned()).collect()
}

fn peer_relay_of(conn: &Connection, told: Option<RelayAddress>, at: &PairAt) -> Option<(RelayAddress, JoinedAt)> {
    let addr = told.or_else(|| at.relay())?;
    let how = if matches!(conn.via(), quic::Via::Relayed) || at.relay().is_some() {
        JoinedAt::Relay
    } else {
        JoinedAt::Addresses
    };
    Some((addr, how))
}
