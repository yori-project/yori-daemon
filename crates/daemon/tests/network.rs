//! The daemon on the network: it
//! listens only once there is someone to let in, where `config.toml` says
//! (loopback here, always), and stops when nobody is left; a port in use is
//! said, never swapped for another; over QUIC a trusted device is Owner of
//! the machine (but for a restart), an unknown key is refused before
//! anything is served and told why, and `yori-pair` is refused while no
//! pairing window is open. Every socket is on 127.0.0.1, every home a
//! scratch one.

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, version};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, ALPN_PAIR, Dialer, Ended, Timers};
use yori_net::tls::Expect;
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, NetStatus, PROTOCOL_VERSION, PinEdit, ServerMsg};

use crate::support;
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

struct Scratch(PathBuf);

impl Scratch {
    fn new(config: &str) -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), config).unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const LOOPBACK: &str = "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n";

/// A daemon in `home`, listening on the network as `yori daemon` does, on
/// ports the OS picks unless `any_port` is false.
async fn daemon_in(home: &Path, any_port: bool) -> (Arc<Daemon>, yori_daemon::network::OnTheNetwork) {
    daemon_with(home, any_port, |_| {}).await
}

/// [`daemon_in`], its config changed by `set` first.
async fn daemon_with(
    home: &Path,
    any_port: bool,
    set: impl FnOnce(&mut Config),
) -> (Arc<Daemon>, yori_daemon::network::OnTheNetwork) {
    let mut config = Config::new(Some(home.into()), None, version::info("network"), Launch::InProcess);
    config.any_port = any_port;
    set(&mut config);
    let daemon = Daemon::start(config).await.unwrap();
    let on = daemon.listen_on_the_network();
    (daemon, on)
}

/// A local-socket connection, said hello on.
struct Local {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
}

impl Local {
    async fn new(daemon: &Arc<Daemon>) -> Local {
        Local::with(daemon, Grant::Machine).await
    }

    async fn with(daemon: &Arc<Daemon>, grant: Grant) -> Local {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve(r, w, grant)));
        let (r, w) = tokio::io::split(ours);
        let mut c = Local { rd: proto::reader(r), wr: proto::writer(w), next: 0 };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "alice".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        c
    }

    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        self.next += 1;
        let id = self.next;
        proto::send_on(&mut self.wr, 0, &msg(id)).await.unwrap();
        loop {
            let (_, m) = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd)).await.unwrap().unwrap().unwrap();
            if m.id() == Some(id) {
                return m;
            }
        }
    }

    /// Subscribe, and wait for the snapshot.
    async fn subscribes(&mut self) {
        let reply = self.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
        assert!(matches!(reply, ServerMsg::Snapshot { .. }), "{reply:?}");
    }

    /// How many `Change::Machines` events this owner's subscription has
    /// been sent since it last asked. An `EditPins` is answered only once
    /// the subscription has been sent every change made before it, so
    /// everything changed so far comes before its answer. (Pinning `/`
    /// and unpinning it again changes nothing of the machines.)
    async fn machines_events(&mut self) -> usize {
        let mut n = 0;
        let pin = self.next + 1;
        for edit in [PinEdit::Pin { pin, path: "/".into(), before: None }, PinEdit::Unpin { item: pin }] {
            self.next += 1;
            let id = self.next;
            proto::send_on(&mut self.wr, 0, &ClientMsg::EditPins { id, edit }).await.unwrap();
            loop {
                let (_, m) =
                    timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd)).await.unwrap().unwrap().unwrap();
                match m {
                    ServerMsg::Event { change: proto::Change::Machines, .. } => n += 1,
                    ServerMsg::Done { id: done } if done == id => break,
                    m if m.id() == Some(id) => panic!("{m:?}"),
                    _ => {}
                }
            }
        }
        n
    }

    /// Whether a `Change::Machines` event comes before nothing more has
    /// come for a while: for a member, which can't edit pins. Only its
    /// absence is checked, which a short wait can't fail.
    async fn told_of_machines(&mut self) -> bool {
        while let Ok(read) = timeout(Duration::from_millis(300), proto::recv_on::<_, ServerMsg>(&mut self.rd)).await {
            if let Some((_, ServerMsg::Event { change: proto::Change::Machines, .. })) = read.unwrap() {
                return true;
            }
        }
        false
    }

    async fn net(&mut self) -> NetStatus {
        match self.ask(|id| ClientMsg::Net { id }).await {
            ServerMsg::Net { net, .. } => net,
            other => panic!("{other:?}"),
        }
    }

    async fn trust(&mut self, key: &DeviceKey, name: &str) {
        let key = *key.public().as_bytes();
        let reply = self.ask(|id| ClientMsg::TrustAdd { id, key, name: name.into() }).await;
        assert!(matches!(reply, ServerMsg::Trusted { .. }), "{reply:?}");
    }

    async fn server_key(&mut self) -> yori_net::PublicKey {
        match self.ask(|id| ClientMsg::Key { id, new: false }).await {
            ServerMsg::Key { key, .. } => yori_net::PublicKey::from_bytes(key.key).unwrap(),
            other => panic!("{other:?}"),
        }
    }
}

/// A connection over QUIC as the holder of `key`, said hello on: its
/// greeting, and the connection (its reader and writer with it).
async fn remote(
    at: &str,
    server: yori_net::PublicKey,
    key: &DeviceKey,
    alpn: &[u8],
) -> (yori_net::quic::Connection, Result<(proto::Reader<QRecv>, proto::Writer<QSend>), String>) {
    let dialer = Dialer::new(key.clone(), Timers::default());
    let conn = dialer.dial("studio", &[at.to_string()], Expect::Key(server), alpn).await.unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "says-it-is-alice".into() }).await.unwrap();
    let greeted = match timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap() {
        Ok(Some(Greeting::Welcome(_))) => Ok((rd, wr)),
        Ok(Some(Greeting::Refused(why))) => Err(why),
        _ => Err(match timeout(WAIT, conn.closed()).await.unwrap() {
            Ended::Refused(why) => why,
            other => format!("{other:?}"),
        }),
    };
    (conn, greeted)
}

type QRecv = yori_net::quic::RecvStream;
type QSend = yori_net::quic::SendStream;

#[tokio::test]
async fn it_listens_only_while_someone_may_be_let_in_and_only_where_it_is_told() {
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let net = local.net().await;
    assert!(net.listening.is_empty(), "{net:?}");
    assert!(net.not_listening.as_deref().unwrap().starts_with("nothing to let in"), "{net:?}");

    // Trusting a device opens the port before the request is answered.
    let laptop = DeviceKey::generate().unwrap();
    local.trust(&laptop, "laptop").await;
    let net = local.net().await;
    let [at] = net.listening.as_slice() else { panic!("{net:?}") };
    let addr: std::net::SocketAddr = at.parse().unwrap();
    assert!(addr.ip().is_loopback() && addr.port() != 0, "{at}");
    assert_eq!(net.not_listening, None);

    // Nobody left to let in: closed again.
    let reply = local.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    assert!(matches!(reply, ServerMsg::Untrusted { .. }), "{reply:?}");
    let net = local.net().await;
    assert!(net.listening.is_empty(), "{net:?}");
}

#[tokio::test]
async fn a_port_in_use_is_said_and_never_swapped_for_another() {
    let taken = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let home = Scratch::new(&format!("{LOOPBACK}port = {port}\n"));
    let (daemon, _on) = daemon_in(&home.0, false).await;
    let mut local = Local::new(&daemon).await;
    local.trust(&DeviceKey::generate().unwrap(), "laptop").await;
    let net = local.net().await;
    assert!(net.listening.is_empty(), "{net:?}");
    assert_eq!(net.not_listening.as_deref(), Some(format!("UDP port {port} on 127.0.0.1 is in use").as_str()));
    // Once it is free, it is taken (tried again every 2 s).
    drop(taken);
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let net = local.net().await;
        if net.listening == [format!("127.0.0.1:{port}")] {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{net:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_device_is_owner_over_quic_but_for_a_restart_and_is_listed_by_where_it_is() {
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let laptop = DeviceKey::generate().unwrap();
    local.trust(&laptop, "laptop").await;
    let at = local.net().await.listening[0].clone();
    let server = local.server_key().await;
    let (_conn, greeted) = remote(&at, server, &laptop, ALPN).await;
    let (mut rd, mut wr) = greeted.unwrap();
    let mut ask = async |msg: ClientMsg| {
        let id = msg.id();
        proto::send_on(&mut wr, 0, &msg).await.unwrap();
        loop {
            let (_, m) = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut rd)).await.unwrap().unwrap().unwrap();
            if m.id() == id {
                return m;
            }
        }
    };
    assert!(matches!(ask(ClientMsg::Status { id: 1 }).await, ServerMsg::Status { .. }));
    let build = version::info("network");
    let refused = ask(ClientMsg::Handover { id: 2, successor: build, force: false, check: true }).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("never over the network")),
        "{refused:?}"
    );
    let key = [7; 32];
    let refused = ask(ClientMsg::TrustAdd { id: 3, key, name: "x".into() }).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("never over the network")),
        "{refused:?}"
    );
    let refused = ask(ClientMsg::MachineAdd {
        id: 4,
        key,
        name: "x".into(),
        addresses: vec!["dev".into()],
        gives: yori_proto::Gives::Owner,
        let_in_by: None,
    })
    .await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("never over the network")),
        "{refused:?}"
    );
    let refused = ask(ClientMsg::MachineReached { id: 5, key, refused: Some("no".into()) }).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("never over the network")),
        "{refused:?}"
    );
    // An SSH address is set only here too.
    let ssh = Some(proto::SshAddress { address: "alice@build".into(), port: None });
    let refused = ask(ClientMsg::MachineSsh { id: 6, who: "x".into(), ssh }).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("never over the network")),
        "{refused:?}"
    );

    // `yori net` lists it under its trust entry's name (never its Hello's),
    // by fingerprint, from where it is, with a round trip.
    let net = local.net().await;
    let [c] = net.connections.as_slice() else { panic!("{net:?}") };
    assert_eq!((c.name.as_str(), c.fingerprint, c.owner), ("laptop", laptop.public().fingerprint(), true));
    assert!(c.address.parse::<std::net::SocketAddr>().unwrap().ip().is_loopback(), "{c:?}");
    assert!(c.rtt_us > 0, "{c:?}");
}

#[tokio::test]
async fn an_unknown_key_is_refused_before_anything_is_served_and_pairing_while_no_window_is_open() {
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let laptop = DeviceKey::generate().unwrap();
    local.trust(&laptop, "laptop").await;
    let at = local.net().await.listening[0].clone();
    let server = local.server_key().await;
    let stranger = DeviceKey::generate().unwrap();
    let (_c, greeted) = remote(&at, server, &stranger, ALPN).await;
    let Err(why) = greeted else { panic!("let in") };
    assert_eq!(why, format!("this machine doesn't trust your key {}", stranger.public().fingerprint().short()));
    let (_c, greeted) = remote(&at, server, &laptop, ALPN_PAIR).await;
    let Err(why) = greeted else { panic!("let in") };
    assert!(why.starts_with("nobody is pairing with that machine now"), "{why}");
    assert!(local.net().await.connections.is_empty(), "nothing was served to either");
}

#[tokio::test]
async fn a_key_removed_while_connected_is_closed_saying_so_even_when_nothing_is_left_to_listen_for() {
    // The close itself says why, so the client of a member
    // removed knows at once (its app drops what it had there), though the
    // daemon, with nobody left to let in, stops listening as it does.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let laptop = DeviceKey::generate().unwrap();
    local.trust(&laptop, "laptop").await;
    let at = local.net().await.listening[0].clone();
    let server = local.server_key().await;
    let (conn, greeted) = remote(&at, server, &laptop, ALPN).await;
    assert!(greeted.is_ok(), "{greeted:?}");
    let reply = local.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    assert!(matches!(reply, ServerMsg::Untrusted { .. }), "{reply:?}");
    match timeout(WAIT, conn.closed()).await.unwrap() {
        Ended::Refused(why) => assert!(why.contains("your key"), "{why}"),
        other => panic!("closed without saying why: {other:?}"),
    }
    assert!(local.net().await.listening.is_empty(), "nobody is left to let in");
    // One that simply hangs up, its key still trusted, is closed plainly.
    let desk = DeviceKey::generate().unwrap();
    local.trust(&desk, "desk").await;
    let at = local.net().await.listening[0].clone();
    let (conn, greeted) = remote(&at, server, &desk, ALPN).await;
    let (_rd, wr) = greeted.unwrap();
    drop(wr);
    let ended = timeout(WAIT, conn.closed()).await.unwrap();
    assert!(!matches!(ended, Ended::Refused(_)), "{ended:?}");
}

#[tokio::test]
async fn what_a_machine_said_when_it_refused_this_home_is_kept_until_something_changes() {
    // A client of this home told that a
    // machine refused its key says so to its own daemon, which keeps it
    // with the machine, so every client says it and none dials it again.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let kai = *DeviceKey::generate().unwrap().public().as_bytes();
    let add = |id| ClientMsg::MachineAdd {
        id,
        key: kai,
        name: "kai-box".into(),
        addresses: vec!["127.0.0.1:4712".into()],
        gives: yori_proto::Gives::Owner,
        let_in_by: None,
    };
    assert!(matches!(local.ask(add).await, ServerMsg::MachineAdded { .. }));
    async fn refused(local: &mut Local) -> Option<yori_proto::MachineRefused> {
        match local.ask(|id| ClientMsg::Machines { id }).await {
            ServerMsg::Machines { machines, .. } => machines[0].refused.clone(),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(refused(&mut local).await, None);
    let why = "this machine no longer trusts your key 4f2c…a91e";
    let told = local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some(why.into()) }).await;
    assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
    let kept = refused(&mut local).await.expect("kept");
    assert_eq!(kept.why, why);
    // Told again: kept as it was, since the first.
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some(why.into()) }).await;
    assert_eq!(refused(&mut local).await, Some(kept.clone()));
    // Let in again: forgotten.
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: None }).await;
    assert_eq!(refused(&mut local).await, None);
    // Recorded again (a pairing, a join, `yori machines add`): forgotten too.
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some(why.into()) }).await;
    assert!(refused(&mut local).await.is_some());
    assert!(matches!(local.ask(add).await, ServerMsg::MachineAdded { .. }));
    assert_eq!(refused(&mut local).await, None);
    // A machine this home doesn't dial: refused, nothing recorded.
    let stranger = [9; 32];
    let reply = local.ask(|id| ClientMsg::MachineReached { id, key: stranger, refused: Some(why.into()) }).await;
    assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains("doesn't dial")), "{reply:?}");
    // Kept across a restart: it is in the trust store.
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some(why.into()) }).await;
    let file = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    assert!(file.contains("\"refused\"") && file.contains("no longer trusts your key"), "{file}");
}

#[tokio::test]
async fn a_reach_told_after_a_refusal_forgets_it_only_when_a_client_got_in() {
    // S-035's cli kind, and two clients of one home: one client is refused just
    // as another's connection, which got in before, ends or still answers. Told
    // after the refusal, that reach must not forget it: only a client that got
    // in now does. An older client, which can't say the kind, keeps today's
    // meaning.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut refused_one = Local::new(&daemon).await;
    let mut other = Local::new(&daemon).await;
    let kai = *DeviceKey::generate().unwrap().public().as_bytes();
    add_machine(&mut refused_one, kai, "kai-box").await;
    let why = "this machine no longer trusts your key 4f2c…a91e";
    async fn refuse(local: &mut Local, key: [u8; 32], why: &str) -> ServerMsg {
        local.ask(|id| ClientMsg::MachineReached { id, key, refused: Some(why.into()) }).await
    }
    let told = refuse(&mut refused_one, kai, why).await;
    assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
    let reach = |kind| move |id| ClientMsg::ReachedMachine { id, key: kai, kind };
    // The other client's connection ended, then one still answers: told
    // after the refusal, neither forgets it, nor is kept as a reach.
    for kind in [proto::ReachKind::Ended, proto::ReachKind::Answering] {
        let told = other.ask(reach(kind)).await;
        assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
        let now = listed(&mut other).await;
        assert_eq!(now[0].refused.as_ref().map(|r| r.why.as_str()), Some(why), "{kind:?} after the refusal");
        assert_eq!(now[0].seen_ago, None, "a refused machine's last reach is the refusal ({kind:?})");
    }
    // A client that got in now: forgotten, and kept as reached.
    other.ask(reach(proto::ReachKind::GotIn)).await;
    let now = listed(&mut other).await;
    assert!(now[0].refused.is_none() && now[0].seen_ago.is_some(), "{:?}", now[0]);
    // With no refusal kept, a connection that still answers, or ended, is
    // a reach as before.
    for kind in [proto::ReachKind::Answering, proto::ReachKind::Ended] {
        let told = other.ask(reach(kind)).await;
        assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
        assert!(listed(&mut other).await[0].refused.is_none());
    }
    // An older client says `MachineReached` with no refusal for every
    // kind: as it always did, that forgets a refusal.
    refuse(&mut refused_one, kai, why).await;
    assert!(listed(&mut other).await[0].refused.is_some());
    other.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: None }).await;
    assert!(listed(&mut other).await[0].refused.is_none(), "an older client's reach, as before");
    // Only an Owner on this machine's socket, as `MachineReached`; a
    // machine this home doesn't dial is refused.
    let stranger = other.ask(|id| ClientMsg::ReachedMachine { id, key: [9; 32], kind: proto::ReachKind::GotIn }).await;
    assert!(matches!(&stranger, ServerMsg::Error { message, .. } if message.contains("doesn't dial")), "{stranger:?}");
}

/// The machines this home dials, as `Machines` lists them.
async fn listed(local: &mut Local) -> Vec<proto::MachineInfo> {
    match local.ask(|id| ClientMsg::Machines { id }).await {
        ServerMsg::Machines { machines, .. } => machines,
        other => panic!("{other:?}"),
    }
}

/// Add `key` as machine `name`, dialed at one address.
async fn add_machine(local: &mut Local, key: [u8; 32], name: &str) {
    let add = |id| ClientMsg::MachineAdd {
        id,
        key,
        name: name.into(),
        addresses: vec!["127.0.0.1:4712".into()],
        gives: yori_proto::Gives::Owner,
        let_in_by: None,
    };
    let added = local.ask(add).await;
    assert!(matches!(&added, ServerMsg::MachineAdded { machine, .. } if machine.seen_ago.is_none()), "{added:?}");
}

/// Which file `trust.json` is now: each write puts a new one in its place.
fn trust_file_written(home: &Path) -> (u64, std::time::SystemTime) {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::metadata(home.join("trust.json")).unwrap();
    (meta.ino(), meta.modified().unwrap())
}

#[tokio::test]
async fn when_a_machine_was_last_reached_is_kept_once_a_client_says_so_and_never_for_a_refusal() {
    // A client of this home that reached
    // a machine (said hello there) says so (`MachineReached`, no refusal);
    // the daemon keeps when, by its clock, and lists how long ago that is.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let mut owner = Local::new(&daemon).await;
    owner.subscribes().await;
    let (build, kai) =
        (*DeviceKey::generate().unwrap().public().as_bytes(), *DeviceKey::generate().unwrap().public().as_bytes());
    add_machine(&mut local, build, "build").await;
    add_machine(&mut local, kai, "kai-box").await;
    assert_eq!(owner.machines_events().await, 2, "added");
    assert!(listed(&mut local).await.iter().all(|m| m.seen_ago.is_none()), "never reached");
    // A refusal is no reach: it said no.
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some("no".into()) }).await;
    assert_eq!(listed(&mut local).await[1].seen_ago, None, "refused, not reached");
    assert_eq!(owner.machines_events().await, 1, "a refusal kept");
    // Reached: kept at once, a moment ago by the daemon's clock (no longer
    // ago than this test has taken since, in whole seconds, and one more).
    let reached = std::time::Instant::now();
    let told = local.ask(|id| ClientMsg::MachineReached { id, key: build, refused: None }).await;
    assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
    let now = listed(&mut local).await;
    let most = reached.elapsed().as_secs() + 1;
    assert!(now[0].seen_ago.is_some_and(|ago| ago <= most), "{:?}, {most} s at most", now[0]);
    assert_eq!(now[1].seen_ago, None, "only the machine reached");
    // Only when it was reached changed: nobody is told (as a device's last
    // connection isn't), so no client reads the list again for it.
    assert_eq!(owner.machines_events().await, 0, "a reach alone is no news");
    // Let in again after a refusal: forgotten, kept as reached, and told
    // (the refusal is news).
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: None }).await;
    let now = listed(&mut local).await;
    assert!(now[1].refused.is_none() && now[1].seen_ago.is_some(), "{:?}", now[1]);
    assert_eq!(owner.machines_events().await, 1, "let in again");
    let file = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    assert!(file.starts_with("{\n  \"format\": 1,") && file.matches("\"last_seen\"").count() == 2, "{file}");
}

#[tokio::test]
async fn a_machines_reach_said_again_and_again_is_written_once_in_30_seconds() {
    // Every client that keeps a machine
    // says it once a minute, and as it reaches it again: the trust store
    // is written for it at most once every 30 s, however many say it.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let build = *DeviceKey::generate().unwrap().public().as_bytes();
    add_machine(&mut local, build, "build").await;
    local.ask(|id| ClientMsg::MachineReached { id, key: build, refused: None }).await;
    let written = trust_file_written(&home.0);
    let kept = std::fs::read(home.0.join("trust.json")).unwrap();
    let mut other = Local::new(&daemon).await;
    for _ in 0..50 {
        let told = other.ask(|id| ClientMsg::MachineReached { id, key: build, refused: None }).await;
        assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
    }
    assert_eq!(trust_file_written(&home.0), written, "not written again");
    assert_eq!(std::fs::read(home.0.join("trust.json")).unwrap(), kept);
    // A machine this home doesn't dial: refused, nothing written.
    let reply = local.ask(|id| ClientMsg::MachineReached { id, key: [9; 32], refused: None }).await;
    assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains("doesn't dial")), "{reply:?}");
    assert_eq!(trust_file_written(&home.0), written);
}

#[tokio::test]
async fn when_a_machine_was_last_reached_outlives_a_restart_and_a_crash_and_its_age_is_the_daemons() {
    // It is in the trust store, written
    // before the client is answered, so a daemon started after a planned
    // restart or a crash lists it; its age is by that daemon's clock.
    let home = Scratch::new(LOOPBACK);
    let (first, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&first).await;
    let (build, kai) =
        (*DeviceKey::generate().unwrap().public().as_bytes(), *DeviceKey::generate().unwrap().public().as_bytes());
    add_machine(&mut local, build, "build").await;
    add_machine(&mut local, kai, "kai-box").await;
    // How long ago is by the daemon's clock: no longer than this test has
    // taken since, in whole seconds, and one more.
    let reached = std::time::Instant::now();
    local.ask(|id| ClientMsg::MachineReached { id, key: build, refused: None }).await;
    // A crash: the first daemon is never stopped, and writes nothing more.
    let (crashed, _on2) = daemon_in(&home.0, true).await;
    let mut after = Local::new(&crashed).await;
    let read = listed(&mut after).await;
    let most = reached.elapsed().as_secs() + 1;
    assert!(read[0].seen_ago.is_some_and(|ago| ago <= most), "{:?}, {most} s at most", read[0]);
    assert_eq!(read[1].seen_ago, None);
    first.stop_writing();
    // Reached two days ago, as a store written then says: a daemon started
    // on it (a planned restart) says 2 days, by its own clock.
    crashed.stop_writing();
    let written = std::time::Instant::now();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let file = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    let mut store: serde_json::Value = serde_json::from_str(&file).unwrap();
    store["machines"][1]["last_seen"] = serde_json::json!(now - 2 * 86_400);
    std::fs::write(home.0.join("trust.json"), serde_json::to_vec_pretty(&store).unwrap()).unwrap();
    let (restarted, _on3) = daemon_in(&home.0, true).await;
    let mut again = Local::new(&restarted).await;
    let read = listed(&mut again).await;
    let ago = read[1].seen_ago.expect("kept");
    let most = 2 * 86_400 + written.elapsed().as_secs() + 1;
    assert!((2 * 86_400..=most).contains(&ago), "{ago}, {most} at most");
    assert!(read[0].seen_ago.is_some(), "the other kept too");
    restarted.stop_writing();
}

#[tokio::test]
async fn a_trust_store_from_before_a_machines_last_reach_is_read_with_none_and_keeps_one_once_reached() {
    // A home written by a build from before a machine's last reach was kept:
    // no machine has `last_seen`. Once one is reached it has, in the same
    // format, which that build still reads.
    let home = Scratch::new(LOOPBACK);
    let build = DeviceKey::generate().unwrap().public();
    let store = serde_json::json!({
        "format": 1,
        "devices": [],
        "members": [],
        "machines": [{
            "key": build.to_string(),
            "name": "build",
            "addresses": ["127.0.0.1:4712"],
            "gives": "owner",
            "since": 7,
        }],
        "invites": [],
    });
    std::fs::write(home.0.join("trust.json"), serde_json::to_vec_pretty(&store).unwrap()).unwrap();
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let read = listed(&mut local).await;
    assert_eq!((read.len(), read[0].name.as_str(), read[0].since, read[0].seen_ago), (1, "build", 7, None));
    let key = *build.as_bytes();
    local.ask(|id| ClientMsg::MachineReached { id, key, refused: None }).await;
    let file = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    assert!(file.starts_with("{\n  \"format\": 1,") && file.contains("\"last_seen\""), "{file}");
    assert!(listed(&mut local).await[0].seen_ago.is_some());
    daemon.stop_writing();
}

#[tokio::test]
async fn a_client_before_the_machines_last_reach_is_listed_them_in_its_own_shape() {
    // `MachineInfo::seen_ago` came with `MACHINE_SEEN_SINCE`: a client of
    // the version before reads the list as it always did.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let build = *DeviceKey::generate().unwrap().public().as_bytes();
    add_machine(&mut local, build, "build").await;
    local.ask(|id| ClientMsg::MachineReached { id, key: build, refused: None }).await;
    let older = proto::MACHINE_SEEN_SINCE - 1;
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    drop(tokio::spawn(daemon.clone().serve(r, w, Grant::Machine)));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    proto::send_hello(&mut wr, &Hello { version: older, name: "alice".into() }).await.unwrap();
    assert!(matches!(proto::recv_greeting(&mut rd).await.unwrap(), Some(Greeting::Welcome(_))));
    proto::send_on(&mut wr, 0, &ClientMsg::Machines { id: 1 }).await.unwrap();
    let frame = timeout(WAIT, proto::recv_frame(&mut rd)).await.unwrap().unwrap().unwrap();
    match proto::decode_server_on(&frame, older).unwrap() {
        (0, ServerMsg::Machines { machines, .. }) => assert_eq!(machines[0].seen_ago, None),
        other => panic!("{other:?}"),
    }
    // Read in this version's shape, it is a byte short: it was left out.
    assert!(proto::decode_server_on(&frame, proto::MACHINE_SEEN_SINCE).is_err());
}

#[tokio::test]
async fn a_member_leaving_for_good_is_answered_before_a_daemon_left_with_nobody_stops_listening() {
    // The last member's key gives up its only role. With
    // nobody left to let in the daemon stops listening, which closes every
    // network connection at once, and with each what the transport hadn't
    // sent yet: so it goes on listening until the one that asked has
    // ended, answered, and only then stops.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let folder = home.0.to_str().unwrap().to_string();
    let command = Some(vec!["cat".to_string()]);
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command,
        cwd: Some(folder),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal, .. } = local.ask(create).await else { panic!("not created") };
    let pair = terminal.split('/').next().unwrap().to_string();
    let kai = DeviceKey::generate().unwrap();
    daemon.trust_member(&kai.public(), "kai", daemon.session_id(&pair).unwrap(), proto::Role::Viewer).await.unwrap();
    let at = local.net().await.listening[0].clone();
    let server = local.server_key().await;
    let (conn, greeted) = remote(&at, server, &kai, ALPN).await;
    let (mut rd, mut wr) = greeted.unwrap();
    proto::send_on(&mut wr, 0, &ClientMsg::LeaveForGood { id: 7, session: pair.clone() }).await.unwrap();
    loop {
        let got = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut rd)).await.unwrap();
        match got.unwrap() {
            Some((0, ServerMsg::Done { id: 7 })) => break,
            Some((0, ServerMsg::Error { id: Some(7), message })) => panic!("refused: {message}"),
            Some(_) => {}
            None => panic!("closed before it was answered"),
        }
    }
    assert!(!local.net().await.listening.is_empty(), "stopped listening while the one answered was still open");
    // Once it has closed, nobody is left to let in.
    conn.close();
    eventually(WAIT, async || holds(local.net().await.listening.is_empty()))
        .await
        .expect("still listening after the one answered closed");
    let reply = local.ask(|id| ClientMsg::KillAll { id, session: pair }).await;
    assert!(matches!(reply, ServerMsg::Done { .. }), "{reply:?}");
}

#[tokio::test]
async fn every_change_to_the_machines_this_home_dials_is_one_event_to_its_owners_and_none_to_a_member() {
    // Added, renamed, a refusal kept and cleared, removed:
    // one `Change::Machines` each to a subscription of an Owner of the
    // machine; nothing for what changes nothing of them, and nothing ever
    // to a member's subscription.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let mut owner = Local::new(&daemon).await;
    owner.subscribes().await;
    let mut member = Local::with(&daemon, Grant::sessions([])).await;
    member.subscribes().await;
    let kai = *DeviceKey::generate().unwrap().public().as_bytes();
    let add = |id| ClientMsg::MachineAdd {
        id,
        key: kai,
        name: "kai-box".into(),
        addresses: vec!["127.0.0.1:4712".into()],
        gives: yori_proto::Gives::Owner,
        let_in_by: None,
    };
    assert!(matches!(local.ask(add).await, ServerMsg::MachineAdded { .. }));
    assert_eq!(owner.machines_events().await, 1, "added");
    // Added again as it is: nothing of it changed.
    assert!(matches!(local.ask(add).await, ServerMsg::MachineAdded { .. }));
    assert_eq!(owner.machines_events().await, 0, "added again, unchanged");
    let renamed = local.ask(|id| ClientMsg::MachineName { id, who: "kai-box".into(), name: "kai".into() }).await;
    assert!(matches!(renamed, ServerMsg::Done { .. }), "{renamed:?}");
    assert_eq!(owner.machines_events().await, 1, "renamed");
    let why = "this machine no longer trusts your key 4f2c…a91e";
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some(why.into()) }).await;
    assert_eq!(owner.machines_events().await, 1, "a refusal kept");
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: Some(why.into()) }).await;
    assert_eq!(owner.machines_events().await, 0, "the same refusal again");
    local.ask(|id| ClientMsg::MachineReached { id, key: kai, refused: None }).await;
    assert_eq!(owner.machines_events().await, 1, "let in again");
    // Trusting a device changes who may connect here, not who this home dials.
    local.trust(&DeviceKey::generate().unwrap(), "desk").await;
    assert_eq!(owner.machines_events().await, 0, "a device trusted");
    let removed = local.ask(|id| ClientMsg::MachineRemove { id, who: "kai".into() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    assert_eq!(owner.machines_events().await, 1, "removed");
    assert!(!member.told_of_machines().await, "a member is never told");
}

#[tokio::test]
async fn an_ssh_address_is_set_shown_kept_and_cleared_here_only_and_a_bad_one_changes_nothing() {
    // `MachineSsh`, on this machine's own socket, by an
    // Owner of it; shown in `Machines`; one event each time it changes; kept in
    // the trust store, so across a restart.
    let home = Scratch::new(LOOPBACK);
    let (daemon, _on) = daemon_in(&home.0, true).await;
    let mut local = Local::new(&daemon).await;
    let mut owner = Local::new(&daemon).await;
    owner.subscribes().await;
    let build = *DeviceKey::generate().unwrap().public().as_bytes();
    let add = |id| ClientMsg::MachineAdd {
        id,
        key: build,
        name: "build".into(),
        addresses: vec!["127.0.0.1:4712".into()],
        gives: yori_proto::Gives::Owner,
        let_in_by: None,
    };
    let ServerMsg::MachineAdded { machine, .. } = local.ask(add).await else { panic!("not added") };
    assert_eq!(machine.ssh, None, "none until one is set");
    assert_eq!(owner.machines_events().await, 1, "added");
    async fn ssh(local: &mut Local) -> Option<proto::SshAddress> {
        match local.ask(|id| ClientMsg::Machines { id }).await {
            ServerMsg::Machines { machines, .. } => machines[0].ssh.clone(),
            other => panic!("{other:?}"),
        }
    }
    let at = proto::SshAddress { address: "alice@build".into(), port: Some(2222) };
    let set = local.ask(|id| ClientMsg::MachineSsh { id, who: "build".into(), ssh: Some(at.clone()) }).await;
    assert!(matches!(set, ServerMsg::Done { .. }), "{set:?}");
    assert_eq!(ssh(&mut local).await, Some(at.clone()));
    assert_eq!(owner.machines_events().await, 1, "given an address");
    local.ask(|id| ClientMsg::MachineSsh { id, who: "build".into(), ssh: Some(at.clone()) }).await;
    assert_eq!(owner.machines_events().await, 0, "the same again changes nothing");
    // Recorded again (`yori connect` runs `MachineAdd` first): kept.
    assert!(matches!(local.ask(add).await, ServerMsg::MachineAdded { .. }));
    assert_eq!(ssh(&mut local).await, Some(at.clone()));
    // Refused saying why, nothing changed: what ssh would read as an
    // option, a space, past 255 bytes, port 0; a machine not dialed; and
    // anyone but an Owner of this machine.
    for (bad, why) in [
        (proto::SshAddress { address: "-oProxyCommand=sh".into(), port: None }, "a dash"),
        (proto::SshAddress { address: "alice@build box".into(), port: None }, "spaces"),
        (proto::SshAddress { address: "h".repeat(256), port: None }, "255 bytes"),
        (proto::SshAddress { address: "alice@build".into(), port: Some(0) }, "1 to 65535"),
    ] {
        let reply = local.ask(|id| ClientMsg::MachineSsh { id, who: "build".into(), ssh: Some(bad) }).await;
        assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains(why)), "{reply:?}");
        assert_eq!(ssh(&mut local).await, Some(at.clone()));
    }
    let reply = local.ask(|id| ClientMsg::MachineSsh { id, who: "kai".into(), ssh: None }).await;
    assert!(
        matches!(&reply, ServerMsg::Error { message, .. } if message.contains("no machine is called")),
        "{reply:?}"
    );
    let mut member = Local::with(&daemon, Grant::sessions([])).await;
    let reply = member.ask(|id| ClientMsg::MachineSsh { id, who: "build".into(), ssh: None }).await;
    assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains("only an owner")), "{reply:?}");
    assert_eq!(owner.machines_events().await, 0, "nothing changed");
    // Kept in the trust store: what a daemon started on this home reads.
    let (kept, _) = yori_daemon::identity::Identity::load(Some(&home.0));
    let read = kept.read(|t| t.machines[0].ssh.clone()).unwrap();
    let other = Default::default();
    assert_eq!(read, Some(yori_net::trust::Ssh { address: "alice@build".into(), port: Some(2222), other }));
    // Cleared: none, and one event.
    let cleared = local.ask(|id| ClientMsg::MachineSsh { id, who: "build".into(), ssh: None }).await;
    assert!(matches!(cleared, ServerMsg::Done { .. }), "{cleared:?}");
    assert_eq!(ssh(&mut local).await, None);
    assert_eq!(owner.machines_events().await, 1, "cleared");
    let file = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    assert!(!file.contains("\"ssh\""), "{file}");
}

/// A daemon that lets go of the network (as it does handing over,
/// restarting in place and exiting) has told every other machine
/// connected that it has gone before that returns: its process may end at
/// once after, and none of them is left hearing nothing until its idle
/// timeout, seeing it "isn't answering".
#[test]
fn a_daemon_letting_go_of_the_network_has_told_every_machine_before_its_process_ends() {
    assert_eq!(told_as_a_daemon_lets_go(false), Ended::Closed, "told at once, well within the idle timeout (30 s)");
}

/// One that lets go to restart (a
/// handover, or a restart in place) says so, so no machine takes the
/// moment nothing listens there for it being offline.
#[test]
fn a_daemon_letting_go_of_the_network_to_restart_says_so() {
    assert_eq!(told_as_a_daemon_lets_go(true), Ended::Restarting);
}

/// How a connection from another machine ended when the daemon it went to
/// let go of the network, to restart or for good, and its process ended
/// at once.
fn told_as_a_daemon_lets_go(to_restart: bool) -> Ended {
    let home = Scratch::new(LOOPBACK);
    // The daemon's process: it runs only while this thread drives it, so
    // nothing of it runs once it has let go.
    let there = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let laptop = DeviceKey::generate().unwrap();
    let (daemon, on, local, at, server) = there.block_on(async {
        // Its wait for the closes to go out is long, so a loaded machine
        // can't end it before they have: it ends as soon as they have gone,
        // and a daemon that didn't wait for them would leave the laptop
        // hearing nothing until its idle timeout, past WAIT.
        let (daemon, on) = daemon_with(&home.0, true, |c| c.let_go_wait = WAIT).await;
        let mut local = Local::new(&daemon).await;
        local.trust(&laptop, "laptop").await;
        let at = local.net().await.listening[0].clone();
        let server = local.server_key().await;
        (daemon, on, local, at, server)
    });
    // The other machine, on a thread of its own, let in.
    let dialing = std::thread::spawn(move || {
        let here = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (conn, greeted) = here.block_on(remote(&at, server, &laptop, ALPN));
        (here, conn, greeted.unwrap())
    });
    there.block_on(eventually(WAIT, async || holds(dialing.is_finished()))).expect("the other machine never got in");
    let (here, conn, _streams) = dialing.join().unwrap();
    match to_restart {
        true => there.block_on(daemon.let_go_of_the_network_to_restart()),
        false => there.block_on(daemon.let_go_of_the_network()),
    }
    // Its process ends at once.
    drop(there);
    let ended = here.block_on(async { timeout(WAIT, conn.closed()).await });
    drop((on, local, daemon));
    ended.expect("told at once, well within the idle timeout (30 s)")
}
