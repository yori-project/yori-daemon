//! A daemon and its home relay, between
//! daemons on loopback and the relay program, started for the test with a
//! certificate made for it (`yori_test_relay`): a daemon is at its relay only while someone needs
//! the relay to reach it; two machines pair by a `y1:` address through
//! it and keep dialing each other through it; a machine paired from the
//! LAN is dialed without the relay until its owner turns it on; and a
//! connection through the relay goes direct only once its key is let in.

use crate::pairing::{Local, Machine, Scratch, WAIT, machine_in};
use crate::support::{eventually, holds};
use std::sync::Arc;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use yori_daemon::Grant;
use yori_proto::DirectPaths;
use yori_proto::relay::{MachineRelay, MachineRelayChange, NoRelay, RelayAsk};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PairEnd, Role, ServerMsg};
use yori_test_relay::TestRelay;

/// A relay on 127.0.0.1, on a port the OS picks: the relay program,
/// started for the test (`yori_test_relay`).
pub(crate) async fn relay() -> TestRelay {
    TestRelay::start().await
}

/// `relay`, as `network.relay` and a `y1:` address write it.
pub(crate) fn written(relay: &TestRelay) -> String {
    format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin())
}

/// A machine whose `network.relay` is `relay` (as `config.toml` says it).
pub(crate) async fn machine_at(relay: &str) -> Machine {
    machine_in(at_relay_home(relay), |_| {}).await
}

/// A home whose `config.toml` says its `network.relay` is `relay`.
fn at_relay_home(relay: &str) -> Scratch {
    let home = Scratch::new();
    let config = format!("[network]\nlisten = [\"127.0.0.1\"]\nlan = false\nrelay = \"{relay}\"\n");
    std::fs::write(home.0.join("config.toml"), config).unwrap();
    home
}

/// Wait until `relay` has `keys` keys listened for.
pub(crate) async fn listened_for(relay: &TestRelay, keys: u64) {
    let seen = eventually(WAIT, async || holds(relay.counts().await.listening == keys)).await;
    assert!(seen.is_ok(), "{} keys are listened for at the relay, not {keys}", relay.counts().await.listening);
}

/// Open a window for someone anywhere: its channel and the `y1:` address.
pub(crate) async fn opens_a_window_for_anywhere(owner: &mut Local) -> (u16, String) {
    match owner.ask(|id| ClientMsg::Relay(RelayAsk::PairOpen { id })).await {
        (channel, ServerMsg::Pairing { pairing, .. }) if channel != 0 => {
            (channel, pairing.anywhere.expect("a window for anywhere says its y1: address"))
        }
        other => panic!("expected a window: {other:?}"),
    }
}

/// Both people say yes to the pairing on `window` and `dial`.
async fn both_say_yes(window: (&mut Local, u16), dial: (&mut Local, u16)) -> String {
    let shown = window.0.code_on(window.1).await;
    dial.0.code_on(dial.1).await;
    window.0.answers(window.1, true).await;
    dial.0.answers(dial.1, true).await;
    assert!(matches!(window.0.ended_on(window.1).await, PairEnd::Paired { .. }));
    assert!(matches!(dial.0.ended_on(dial.1).await, PairEnd::Paired { .. }));
    shown.peer.address
}

fn log_of(machine: &Machine) -> String {
    machine.log.lock().unwrap().join("\n")
}

#[tokio::test]
async fn a_daemon_is_at_its_relay_only_while_someone_needs_the_relay_to_reach_it() {
    let relay = relay().await;
    let studio = machine_at(&written(&relay)).await;
    let mut owner = Local::new(&studio).await;

    // A window for the LAN: it listens, and is at no relay.
    let (window, ServerMsg::Pairing { pairing, .. }) = owner.ask(|id| ClientMsg::PairOpen { id }).await else {
        panic!("no window")
    };
    assert_eq!(pairing.anywhere, None);
    assert!(!owner.listening().await.is_empty());
    owner.send(window, ClientMsg::Close).await;
    let closed = eventually(WAIT, async || holds(owner.listening().await.is_empty())).await;
    assert!(closed.is_ok(), "the window closed and it still listens");
    assert!(!log_of(&studio).contains("the relay"), "at a relay for a window on the LAN:\n{}", log_of(&studio));
    assert_eq!(relay.counts().await.connections, 0, "nothing of it is at the relay");

    // A window for anywhere: at its relay while it lasts, and gone after.
    let (window, address) = opens_a_window_for_anywhere(&mut owner).await;
    let key = yori_net::PublicKey::from_bytes(owner.key().await.key).unwrap();
    assert_eq!(address, format!("y1:{key}@{}", written(&relay)));
    listened_for(&relay, 1).await;
    owner.send(window, ClientMsg::Close).await;
    listened_for(&relay, 0).await;
    assert!(owner.listening().await.is_empty(), "nobody to let in: no port open either");
}

#[tokio::test]
async fn a_daemon_whose_networks_can_t_be_read_is_at_its_relay_all_the_same_and_says_direct_paths_are_off() {
    let relay = relay().await;
    let home = Scratch::new();
    let config = format!("[network]\nlisten = [\"127.0.0.1\"]\nlan = false\nrelay = \"{}\"\n", written(&relay));
    std::fs::write(home.0.join("config.toml"), config).unwrap();
    // Where its networks are read from is a folder: they can't be.
    let unreadable = home.0.join("addresses");
    std::fs::create_dir(&unreadable).unwrap();
    let networks = yori_net::relay::SystemNetworks::listed_in(unreadable, Arc::new(|_| {}));
    let studio = machine_in(home, |config| config.networks = Some(networks)).await;
    let mut owner = Local::new(&studio).await;
    let (_net, ServerMsg::Net { net, .. }) = owner.ask(|id| ClientMsg::Net { id }).await else { panic!("no net") };
    assert_eq!(net.direct_paths, DirectPaths::On, "off before anything looked");
    let _window = opens_a_window_for_anywhere(&mut owner).await;
    listened_for(&relay, 1).await;
    let (_net, ServerMsg::Net { net, .. }) = owner.ask(|id| ClientMsg::Net { id }).await else { panic!("no net") };
    assert_eq!(net.direct_paths, DirectPaths::OffNetworksUnreadable);
}

#[tokio::test]
async fn a_machine_that_uses_no_relay_opens_nothing_for_anywhere_and_says_why() {
    let studio = machine_at("off").await;
    let mut owner = Local::new(&studio).await;
    let (_, ServerMsg::Error { message, .. }) = owner.ask(|id| ClientMsg::Relay(RelayAsk::PairOpen { id })).await
    else {
        panic!("a machine with no relay opened a window for anywhere")
    };
    assert!(message.starts_with("this machine uses no relay: `network.relay = \"off\"`"), "{message}");
    assert!(owner.listening().await.is_empty(), "the refused window left it listening");
}

#[tokio::test]
async fn who_may_ask_for_anywhere_is_asked_before_anything_is_said_of_the_relay() {
    let studio = machine_at("off").await;
    let mut member = Local::with(&studio, Grant::sessions([(7, Role::Editor)])).await;
    let asks: [fn(u64) -> RelayAsk; 2] = [
        |id| RelayAsk::PairOpen { id },
        |id| RelayAsk::Invite { id, session: "pair".into(), role: Role::Viewer, expires: 600 },
    ];
    for ask in asks {
        let (_, ServerMsg::Error { message, .. }) = member.ask(|id| ClientMsg::Relay(ask(id))).await else {
            panic!("a member was let open something for anywhere")
        };
        assert!(message.starts_with("only an owner of this machine can"), "{message}");
    }
}

#[tokio::test]
async fn two_machines_pair_by_a_y1_address_through_the_relay_and_dial_each_other_through_it_from_then_on() {
    pair_by_a_y1_address(None).await;
}

#[tokio::test]
async fn a_machine_that_speaks_legacy_alone_pairs_by_a_y1_address_through_the_relay_as_well() {
    pair_by_a_y1_address(Some(crate::pairing::LEGACY_PAIRING)).await;
}

#[tokio::test]
async fn a_y1_address_nobody_listens_for_is_said_unreached_with_its_relay_named_once_pairing_and_joining() {
    use yori_net::code::KeyCode;
    use yori_net::join::Joining;
    use yori_net::quic::{Dialer, Through, Timers};
    let relay = relay().await;
    let laptop = machine_at(&written(&relay)).await;
    let mut l = Local::new(&laptop).await;
    let nobody = yori_net::DeviceKey::generate().unwrap().public();
    let unreached =
        format!("can't reach the machine with key {} at the relay 127.0.0.1 (", nobody.fingerprint().short());
    let said_once = |why: &str| {
        assert!(why.contains(&unreached), "{why}");
        assert_eq!(why.matches("the relay 127.0.0.1").count(), 1, "{why}");
    };

    // Pairing at its `y1:` address, through this machine's daemon.
    let dial = l.dials(&format!("y1:{nobody}@{}", written(&relay)), true).await;
    let ended = l.ended_on(dial).await;
    let PairEnd::Refused(why) = ended else { panic!("not refused: {ended:?}") };
    said_once(&why);

    // Joining at it, as `yori join` does.
    let through = Through { relay: Arc::new(relay_at(&relay)), key: nobody };
    let dialer = Dialer::new(yori_net::DeviceKey::generate().unwrap(), Timers::default());
    let joining = Joining::begin_through(&dialer, &through, &KeyCode::generate().unwrap(), "kai").await;
    let Err(failed) = joining else { panic!("joined a machine nobody listens for") };
    said_once(&format!("{failed:#}"));
}

/// Where `relay` is, known by its pin, as a dial through it is given it.
fn relay_at(relay: &TestRelay) -> yori_relay_client::RelayAt {
    yori_relay_client::RelayAt {
        host: "127.0.0.1".into(),
        port: relay.udp_addr().port(),
        check: yori_relay_protocol::handshake::check::Check::Pinned(relay.pin()),
        udp_patience: WAIT,
    }
}

/// Studio and the laptop, both at one relay, pair both ways by studio's
/// `y1:` address, the laptop's pairing dials offering `offers` alone if
/// given; then each dials the other through the relay.
async fn pair_by_a_y1_address(offers: Option<&'static [&'static [u8]]>) {
    let relay = relay().await;
    let studio = machine_at(&written(&relay)).await;
    let laptop = machine_in(at_relay_home(&written(&relay)), |config| config.pairing_offers = offers).await;
    let (mut s, mut l) = (Local::new(&studio).await, Local::new(&laptop).await);
    let (window, address) = opens_a_window_for_anywhere(&mut s).await;
    listened_for(&relay, 1).await;
    // Both ways: each records the other as a device and as a machine.
    let dial = l.dials(&address, true).await;
    let came_from = both_say_yes((&mut s, window), (&mut l, dial)).await;
    assert_eq!(came_from, "", "a dialer that came through the relay has no address");

    // Each dials the other through the relay, at no address (only the
    // relay reaches it, each listing says); and each is let in through
    // it, so both stay at the relay with the window closed.
    let on = Some(Ok(MachineRelay { relay: written(&relay), on: true, relay_only: true }));
    let (studios, laptops) = (s.machines().await, l.machines().await);
    assert_eq!((studios.len(), laptops.len()), (1, 1));
    assert_eq!((studios[0].addresses.len(), studios[0].relay.clone()), (0, on.clone()));
    assert_eq!((laptops[0].addresses.len(), laptops[0].relay.clone()), (0, on));
    listened_for(&relay, 2).await;
    for home in [&studio._home.0, &laptop._home.0] {
        let kept = std::fs::read_to_string(home.join("trust.json")).unwrap();
        assert!(kept.contains("\"through_relay\": true"), "{kept}");
    }

    // The addresses studio tells a client of the laptop's inside a
    // connection through its relay are kept by the laptop's home, an
    // owner of studio, and studio is dialed at them too.
    let (who, told) = (laptops[0].name.clone(), MachineRelayChange::Told(vec!["192.0.2.7:4710".into()]));
    let asked =
        l.ask(|id| ClientMsg::Relay(RelayAsk::MachineRelay { id, who: who.clone(), change: told.clone() })).await;
    assert!(matches!(asked.1, ServerMsg::Done { .. }), "{asked:?}");
    let listed = l.machines().await;
    assert_eq!(listed[0].addresses, ["192.0.2.7:4710"]);
    let relay_only = listed[0].relay_at().map(|relay| relay.relay_only);
    assert_eq!(relay_only, Some(true), "what it told is no address of its own here");
}

#[tokio::test]
async fn an_owner_on_this_machine_is_told_its_home_relay_and_whether_it_goes_direct_as_that_changes() {
    let relay = relay().await;
    let home = Scratch::new();
    let config = format!("[network]\nlisten = [\"127.0.0.1\"]\nlan = false\nrelay = \"{}\"\n", written(&relay));
    std::fs::write(home.0.join("config.toml"), config).unwrap();
    // Where its networks are read from is a folder: they can't be.
    let unreadable = home.0.join("addresses");
    std::fs::create_dir(&unreadable).unwrap();
    let networks = yori_net::relay::SystemNetworks::listed_in(unreadable, Arc::new(|_| {}));
    let studio = machine_in(home, |config| config.networks = Some(networks)).await;
    let mut owner = Local::new(&studio).await;
    let key = owner_key(&mut owner).await;
    // Before its first answer: its relay, and direct paths on, as nothing
    // has looked at the networks yet.
    let told = owner.kept(0);
    let address = format!("y1:{key}@{}", written(&relay));
    let home_relay = proto::relay::HomeRelay { relay: written(&relay), address, custom: false };
    assert!(told.contains(&ServerMsg::HomeRelay { relay: Ok(home_relay) }), "{told:?}");
    assert!(told.contains(&ServerMsg::DirectPaths { direct_paths: DirectPaths::On }), "{told:?}");
    // A window for anywhere looks at them: off, told as it changes.
    let _window = opens_a_window_for_anywhere(&mut owner).await;
    let off = ServerMsg::DirectPaths { direct_paths: DirectPaths::OffNetworksUnreadable };
    let seen = eventually(WAIT, async || {
        owner.key().await;
        holds(owner.kept(0).contains(&off))
    })
    .await;
    assert!(seen.is_ok(), "never told direct paths are off: {:?}", owner.kept(0));
}

#[tokio::test]
async fn whether_it_goes_direct_is_told_to_an_owner_on_this_machine_alone() {
    let relay = relay().await;
    let studio = machine_at(&written(&relay)).await;
    let laptop = yori_net::DeviceKey::generate().unwrap().public();
    let mut s = Local::new(&studio).await;
    let trusted = s.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
    // An owner on another machine: its own machine's networks are its app's.
    let (mut read, mut write) = from_another_machine(&studio, *laptop.as_bytes()).await;
    proto::send_on(&mut write, 0, &ClientMsg::Key { id: 7, new: false }).await.unwrap();
    loop {
        match proto::recv_on::<_, ServerMsg>(&mut read).await.unwrap().unwrap().1 {
            ServerMsg::DirectPaths { .. } => panic!("told to an owner on another machine"),
            ServerMsg::Key { id: 7, .. } => break,
            _ => {}
        }
    }
    // A member's session client on this machine isn't an owner.
    let mut member = Local::with(&studio, Grant::sessions([(1, Role::Viewer)])).await;
    let _ = member.ask(|id| ClientMsg::Key { id, new: false }).await;
    assert!(!member.kept(0).iter().any(|m| matches!(m, ServerMsg::DirectPaths { .. })), "told to a member");
}

/// A connection to `machine` as the device with `key` on another machine,
/// as the transport hands one over: what it is sent, and where it asks.
async fn from_another_machine(
    machine: &Machine,
    key: [u8; 32],
) -> (proto::Reader<ReadHalf<DuplexStream>>, proto::Writer<WriteHalf<DuplexStream>>) {
    let admission = machine.daemon.admit(&yori_net::PublicKey::from_bytes(key).unwrap()).unwrap();
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (read, write) = tokio::io::split(theirs);
    drop(tokio::spawn(machine.daemon.clone().serve_admitted(read, write, admission)));
    let (read, write) = tokio::io::split(ours);
    let (mut read, mut write) = (proto::reader(read), proto::writer(write));
    proto::send_hello(&mut write, &Hello { version: proto::PROTOCOL_VERSION, name: "laptop".into() }).await.unwrap();
    assert!(matches!(proto::recv_greeting(&mut read).await.unwrap(), Some(Greeting::Welcome(_))));
    (read, write)
}

#[tokio::test]
async fn a_machine_paired_from_the_lan_is_dialed_without_the_relay_until_its_owner_turns_it_on() {
    let relay = relay().await;
    let (studio, laptop) = (machine_at(&written(&relay)).await, machine_at(&written(&relay)).await);
    let (mut s, mut l) = (Local::new(&studio).await, Local::new(&laptop).await);
    let (window, ServerMsg::Pairing { .. }) = s.ask(|id| ClientMsg::PairOpen { id }).await else { panic!("no window") };
    let at = s.listening().await[0].clone();
    let dial = l.dials(&at, false).await;
    both_say_yes((&mut s, window), (&mut l, dial)).await;

    // The exchange told the laptop studio's home relay: kept, and off.
    let off = Some(Ok(MachineRelay { relay: written(&relay), on: false, relay_only: false }));
    let listed = l.machines().await;
    assert_eq!((listed[0].addresses.clone(), listed[0].relay.clone()), (vec![at], off));
    assert_eq!(relay.counts().await.connections, 0, "paired on the LAN: nobody is at the relay");

    // Its owner turns the relay on: studio is asked, from the laptop, to
    // let the laptop in through it, and is told its home relay first.
    let (mut read, mut write) = from_another_machine(&studio, l.key().await.key).await;
    proto::send_on(&mut write, 0, &ClientMsg::Relay(RelayAsk::ReachMe { id: 7, on: true })).await.unwrap();
    let mut told = None;
    loop {
        match proto::recv_on::<_, ServerMsg>(&mut read).await.unwrap().unwrap().1 {
            ServerMsg::HomeRelay { relay } => told = relay.ok(),
            ServerMsg::Done { id: 7 } => break,
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    let studio_key = yori_net::PublicKey::from_bytes(s.key().await.key).unwrap();
    let told = told.expect("an owner on another machine is told the home relay");
    assert_eq!((told.relay, told.address), (written(&relay), format!("y1:{studio_key}@{}", written(&relay))));
    listened_for(&relay, 1).await;
    // And the laptop's home dials studio through it from then on.
    let who = listed[0].name.clone();
    let dial_through = |id, on| {
        ClientMsg::Relay(RelayAsk::MachineRelay { id, who: who.clone(), change: MachineRelayChange::Dial(on) })
    };
    assert!(matches!(l.ask(|id| dial_through(id, true)).await.1, ServerMsg::Done { .. }));
    assert_eq!(
        l.machines().await[0].relay,
        Some(Ok(MachineRelay { relay: written(&relay), on: true, relay_only: false }))
    );

    // Turned off again: studio leaves the relay, and the laptop dials it
    // at its address alone.
    proto::send_on(&mut write, 0, &ClientMsg::Relay(RelayAsk::ReachMe { id: 8, on: false })).await.unwrap();
    listened_for(&relay, 0).await;
    assert!(matches!(l.ask(|id| dial_through(id, false)).await.1, ServerMsg::Done { .. }));
    assert_eq!(l.machines().await[0].relay_at().map(|relay| relay.on), Some(false));
}

/// Dial `studio` through `relay` on the client protocol as the holder of
/// `key`: how many datagrams of its own the connection heard, once it
/// heard one or ended.
async fn datagrams_heard_dialing(relay: &TestRelay, studio: [u8; 32], key: yori_net::DeviceKey) -> u64 {
    use yori_net::quic::{ALPN, Dialer, Through, Timers};
    let through = Through { relay: Arc::new(relay_at(relay)), key: yori_net::PublicKey::from_bytes(studio).unwrap() };
    let conn = Dialer::new(key, Timers::default()).dial_through("studio", &[], &through, ALPN).await.unwrap();
    let heard = || conn.path().stats().frame_rx.datagram;
    let _ = eventually(WAIT, async || holds(heard() > 0 || conn.ended().is_some())).await;
    heard()
}

#[tokio::test]
async fn a_connection_through_the_relay_tells_its_addresses_only_once_its_key_is_let_in() {
    let relay = relay().await;
    let studio = machine_at(&written(&relay)).await;
    let mut s = Local::new(&studio).await;
    opens_a_window_for_anywhere(&mut s).await;
    listened_for(&relay, 1).await;
    let studio_key = s.key().await.key;

    // A key studio doesn't trust is refused, and is told nothing.
    let stranger = yori_net::DeviceKey::generate().unwrap();
    assert_eq!(datagrams_heard_dialing(&relay, studio_key, stranger).await, 0);
    // One it trusts is let in, and studio tells it its addresses.
    let laptop = yori_net::DeviceKey::generate().unwrap();
    let trusted = s.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
    assert!(datagrams_heard_dialing(&relay, studio_key, laptop).await > 0);
}

/// A runtime for a daemon's process: it runs only while a test drives
/// it, so nothing of the daemon runs once it has let go and the runtime
/// is dropped, as at an exit or an exec.
fn process() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// A daemon at `relay`, in `process`, listening there for a window for
/// anywhere: the machine, and its owner's client.
fn at_its_relay(process: &tokio::runtime::Runtime, relay: &TestRelay, home: Option<Scratch>) -> (Machine, Local) {
    process.block_on(async {
        let studio = match home {
            Some(home) => machine_in(home, |_| {}).await,
            None => machine_at(&written(relay)).await,
        };
        let mut owner = Local::new(&studio).await;
        opens_a_window_for_anywhere(&mut owner).await;
        listened_for(relay, 1).await;
        (studio, owner)
    })
}

#[test]
fn a_daemon_that_stops_leaves_no_place_waiting_at_its_relay() {
    // The relay is a program of its own, on no runtime of the test's.
    let relay = TestRelay::start_blocking();
    let there = process();
    let (studio, owner) = at_its_relay(&there, &relay, None);

    there.block_on(studio.daemon.let_go_of_the_network());
    drop(there);
    let counts = relay.counts_blocking();
    assert_eq!((counts.connections, counts.listening, counts.quiet, counts.left), (0, 0, 0, 1), "{counts:?}");
    drop((owner, studio));
}

#[test]
fn a_daemon_restarted_in_place_is_listening_at_its_relay_again_at_once() {
    let relay = TestRelay::start_blocking();
    let there = process();
    let (studio, mut owner) = at_its_relay(&there, &relay, None);
    let key = there.block_on(owner_key(&mut owner));

    // It restarts in place: the old process lets go and is gone, and the
    // next daemon in its home listens at the relay.
    there.block_on(studio.daemon.let_go_of_the_network_to_restart());
    drop(there);
    let next = process();
    drop(owner);
    let (_next, _owner) = at_its_relay(&next, &relay, Some(studio.gone()));

    // What listens there is the new daemon: a dial to its key is answered.
    let at = yori_relay_client::RelayAt {
        host: "127.0.0.1".into(),
        port: relay.udp_addr().port(),
        check: yori_relay_protocol::handshake::check::Check::Pinned(relay.pin()),
        udp_patience: WAIT,
    };
    let answered = next.block_on(async {
        let (dialer, _events) =
            yori_relay_client::connect(&at, &yori_net::DeviceKey::generate().unwrap()).await.unwrap();
        tokio::time::timeout(WAIT, dialer.dial(key)).await
    });
    assert!(matches!(answered, Ok(Ok(_))), "the new daemon isn't what listens at the relay: {answered:?}");
}

/// The key a machine's owner's client sees it prove.
async fn owner_key(owner: &mut Local) -> yori_net::PublicKey {
    yori_net::PublicKey::from_bytes(owner.key().await.key).unwrap()
}

/// What an owner on another machine is told by `studio` before its first
/// ask (`Key`) is answered: each `HomeRelay`, in order.
async fn home_relays_told(studio: &Machine, owner: [u8; 32]) -> Vec<Told> {
    let (mut read, mut write) = from_another_machine(studio, owner).await;
    proto::send_on(&mut write, 0, &ClientMsg::Key { id: 7, new: false }).await.unwrap();
    let mut told = Vec::new();
    loop {
        match proto::recv_on::<_, ServerMsg>(&mut read).await.unwrap().unwrap().1 {
            ServerMsg::HomeRelay { relay } => told.push(relay),
            ServerMsg::Key { id: 7, .. } => return told,
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
}

/// A home relay, or why there is none, as a daemon tells it.
type Told = Result<proto::relay::HomeRelay, NoRelay>;

#[tokio::test]
async fn a_relay_setting_that_cant_be_read_is_never_told_as_no_relay() {
    let laptop = yori_net::DeviceKey::generate().unwrap().public();
    let off: Vec<Told> = vec![Err(NoRelay::Off)];
    for (written, told) in [("off", off), ("on", Vec::new()), ("https://relay.example.org", Vec::new())] {
        let studio = machine_at(written).await;
        let mut s = Local::new(&studio).await;
        let trusted = s.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() }).await;
        assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
        assert_eq!(home_relays_told(&studio, *laptop.as_bytes()).await, told, "relay = {written:?}");
    }
}

#[tokio::test]
async fn a_machine_left_at_the_unnamed_hosted_relay_has_none_says_so_and_refuses_anything_for_anywhere() {
    // The default, and the placeholder
    // written by hand, are no relay, told as that to every owner.
    let laptop = yori_net::DeviceKey::generate().unwrap().public();
    for studio in [machine_in(Scratch::new(), |_| {}).await, machine_at("relay.yori.invalid").await] {
        let mut s = Local::new(&studio).await;
        let trusted = s.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() }).await;
        assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
        let unnamed: Vec<Told> = vec![Err(NoRelay::Unnamed)];
        assert_eq!(home_relays_told(&studio, *laptop.as_bytes()).await, unnamed, "to an owner on another machine");
        let _ = s.key().await;
        assert!(s.kept(0).contains(&ServerMsg::HomeRelay { relay: Err(NoRelay::Unnamed) }), "to one on this machine");
        // A window or an invite for anywhere is refused, saying why.
        let (_, refused) = s.ask(|id| ClientMsg::Relay(RelayAsk::PairOpen { id })).await;
        let ServerMsg::Error { message, .. } = refused else { panic!("{refused:?}") };
        assert!(message.starts_with("this machine has no relay yet: Yori's hosted relay has no name yet"), "{message}");
    }
}

/// What a member home (a viewer of one session) is given by the machine
/// it joined.
fn a_viewer() -> proto::Gives {
    proto::Gives::Sessions(vec![proto::MemberSession { session: 7, name: Some("api".into()), role: Role::Viewer }])
}

/// How the home `owner` is connected to lists the machine with `key`.
async fn listed(owner: &mut Local, key: [u8; 32]) -> proto::MachineInfo {
    match owner.ask(|id| ClientMsg::Machines { id }).await {
        (_, ServerMsg::Machines { machines, .. }) => machines.into_iter().find(|m| m.key == key).expect("listed"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_machine_joined_at_an_address_is_recorded_with_its_relay_off_in_one_ask() {
    // #240: the join's own add keeps
    // the relay it was told, dialed at the address it was joined at.
    let home = machine_at("off").await;
    let mut owner = Local::new(&home).await;
    let studio = *yori_net::DeviceKey::generate().unwrap().public().as_bytes();
    let add = |id| {
        ClientMsg::Relay(RelayAsk::MachineAdd {
            id,
            key: studio,
            name: "studio".into(),
            addresses: vec!["192.0.2.7:4710".into()],
            gives: a_viewer(),
            relay: "relay.example.org".into(),
            let_in_by: None,
            joined_at: proto::relay::JoinedAt::Addresses,
        })
    };
    let added = owner.ask(add).await;
    assert!(matches!(added.1, ServerMsg::MachineAdded { .. }), "{added:?}");
    let machine = listed(&mut owner, studio).await;
    let kept = MachineRelay { relay: "relay.example.org".into(), on: false, relay_only: false };
    assert_eq!((machine.relay, machine.addresses), (Some(Ok(kept)), vec!["192.0.2.7:4710".to_string()]));
}

#[tokio::test]
async fn the_home_relay_of_a_machine_this_home_isnt_an_owner_of_is_refused_and_nothing_changes() {
    // #240: a machine tells its home
    // relay to its owners alone, so only an owner's home keeps it, as it
    // does what the machine told (`Told`).
    let home = machine_at("off").await;
    let mut owner = Local::new(&home).await;
    let studio = *yori_net::DeviceKey::generate().unwrap().public().as_bytes();
    let add = |id| ClientMsg::MachineAdd {
        id,
        key: studio,
        name: "studio".into(),
        addresses: vec!["192.0.2.7:4710".into()],
        gives: a_viewer(),
        let_in_by: None,
    };
    assert!(matches!(owner.ask(add).await.1, ServerMsg::MachineAdded { .. }));
    let change = MachineRelayChange::Home(Ok("relay.example.org".into()));
    let told = owner.ask(|id| ClientMsg::Relay(RelayAsk::MachineRelay { id, who: "studio".into(), change })).await;
    let refused = matches!(&told.1, ServerMsg::Error { message, .. } if message.contains("an owner of studio"));
    assert!(refused, "{told:?}");
    assert_eq!(listed(&mut owner, studio).await.relay, None, "kept all the same");
}

#[tokio::test]
async fn a_daemon_with_hosted_relays_probes_them_picks_a_reachable_region_and_tells_owners() {
    let live = relay().await;
    let live_addr = yori_net::relay::RelayAddress::parse(&written(&live)).unwrap();
    // An unreachable loopback port alongside the live relay proves probing
    // skips dead regions and selects the reachable one automatically.
    let dead_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dead_addr = yori_net::relay::RelayAddress::parse(&format!("127.0.0.1:{dead_port}#{}", live.pin())).unwrap();

    let studio = machine_in(Scratch::new(), move |config| {
        config.hosted_relays = vec![dead_addr, live_addr.clone()];
    })
    .await;
    let mut owner = Local::new(&studio).await;

    let selected = eventually(WAIT, async || {
        let _ = owner.key().await;
        let told = owner.kept(0);
        holds(told.iter().any(|m| matches!(m, ServerMsg::HomeRelay { relay: Ok(h) } if h.relay == written(&live))))
    })
    .await;
    assert!(selected.is_ok(), "owner was never told the selected hosted relay; log:\n{}", log_of(&studio));

    let (_window, address) = opens_a_window_for_anywhere(&mut owner).await;
    let key = yori_net::PublicKey::from_bytes(owner.key().await.key).unwrap();
    assert_eq!(address, format!("y1:{key}@{}", written(&live)));
    listened_for(&live, 1).await;
}

/// Minimal major-1 client over a duplex stream for testing major-1-only
/// messages (`SetHomeRelay`) and `HomeRelay.custom` end to end.
struct M1 {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
    kept: Vec<ServerMsg>,
}

impl M1 {
    async fn connect(machine: &Machine, grant: Grant) -> Self {
        use tokio::io::AsyncWriteExt as _;
        use yori_proto::m1;
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(machine.daemon.clone().serve(r, w, grant)));
        let (mut r, mut w) = tokio::io::split(ours);
        w.write_all(&proto::settle::preamble::encode_preamble(proto::major::SPOKEN_AFTER_LEGACY)).await.unwrap();
        let heard = tokio::time::timeout(WAIT, proto::settle::answer::read_answer(&mut r)).await.unwrap().unwrap();
        assert_eq!(heard, proto::settle::answer::Heard::Answer(proto::settle::answer::Answer::Chosen(1)));
        let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
        let hello = m1::Hello {
            name: "owner".into(),
            capabilities: vec![proto::capability::RELAY.into(), proto::capability::HOME_RELAY_SETTING.into()],
        };
        proto::send_frame(&mut wr, bytes::Bytes::from(m1::encode_hello(&hello))).await.unwrap();
        let frame = tokio::time::timeout(WAIT, proto::recv_frame(&mut rd)).await.unwrap().unwrap().unwrap();
        assert!(matches!(m1::decode_greeting(&frame).unwrap(), m1::Greeting::Welcome(_)));
        Self { rd, wr, next: 0, kept: Vec::new() }
    }

    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        use yori_proto::m1;
        self.next += 1;
        let id = self.next;
        let frame = m1::encode_client(0, &msg(id)).expect("major 1 encodes");
        proto::send_frame(&mut self.wr, bytes::Bytes::from(frame)).await.unwrap();
        loop {
            let raw = tokio::time::timeout(WAIT, proto::recv_frame(&mut self.rd)).await.unwrap().unwrap().unwrap();
            let m1::Told::Message { msg, .. } = m1::decode_told(&raw).unwrap() else { continue };
            if msg.id() == Some(id) {
                return msg;
            }
            self.kept.push(msg);
        }
    }
}

#[tokio::test]
async fn an_owner_can_set_and_reset_home_relay_live_and_persists_to_config_toml() {
    let custom = relay().await;
    let hosted = relay().await;
    let hosted_addr = yori_net::relay::RelayAddress::parse(&written(&hosted)).unwrap();

    // Boot with a custom relay AND a hosted candidate configured.
    let studio = machine_in(at_relay_home(&written(&custom)), move |config| {
        config.hosted_relays = vec![hosted_addr.clone()];
    })
    .await;
    let mut owner = M1::connect(&studio, Grant::Machine).await;
    let _ = owner.ask(|id| ClientMsg::Key { id, new: false }).await;
    assert!(
        owner
            .kept
            .iter()
            .any(|m| matches!(m, ServerMsg::HomeRelay { relay: Ok(h) } if h.relay == written(&custom) && h.custom)),
        "expected initial custom home relay: {:?}",
        owner.kept
    );

    // A non-owner member is refused.
    let mut member = M1::connect(&studio, Grant::sessions([(1, Role::Editor)])).await;
    let refused = member.ask(|id| ClientMsg::Relay(RelayAsk::SetHomeRelay { id, relay: None })).await;
    assert!(matches!(&refused, ServerMsg::Error { message, .. } if message.contains("only an owner")), "{refused:?}");

    // An invalid relay address is refused without touching config.toml.
    let bad = owner.ask(|id| ClientMsg::Relay(RelayAsk::SetHomeRelay { id, relay: Some("https://nope".into()) })).await;
    assert!(matches!(&bad, ServerMsg::Error { message, .. } if message.contains("must be a relay")), "{bad:?}");

    // Turning relay off persists to config.toml and pushes Err(NoRelay::Off) live.
    let off_reply = owner.ask(|id| ClientMsg::Relay(RelayAsk::SetHomeRelay { id, relay: Some("off".into()) })).await;
    assert!(matches!(off_reply, ServerMsg::Done { .. }), "{off_reply:?}");
    let config = std::fs::read_to_string(studio._home.0.join("config.toml")).unwrap();
    assert!(config.contains("relay = \"off\""), "{config}");
    let saw_off = eventually(WAIT, async || {
        let _ = owner.ask(|id| ClientMsg::Key { id, new: false }).await;
        holds(owner.kept.contains(&ServerMsg::HomeRelay { relay: Err(NoRelay::Off) }))
    })
    .await;
    assert!(saw_off.is_ok(), "never received Off notice: {:?}", owner.kept);

    // Resetting to default removes network.relay from config.toml, wakes the
    // dormant region picker, probes the hosted relay, and pushes custom == false.
    let reset_reply = owner.ask(|id| ClientMsg::Relay(RelayAsk::SetHomeRelay { id, relay: None })).await;
    assert!(matches!(reset_reply, ServerMsg::Done { .. }), "{reset_reply:?}");
    let config = std::fs::read_to_string(studio._home.0.join("config.toml")).unwrap();
    assert!(!config.contains("relay ="), "{config}");

    let saw_hosted =
        eventually(WAIT, async || {
            let _ = owner.ask(|id| ClientMsg::Key { id, new: false }).await;
            holds(owner.kept.iter().any(
                |m| matches!(m, ServerMsg::HomeRelay { relay: Ok(h) } if h.relay == written(&hosted) && !h.custom),
            ))
        })
        .await;
    assert!(saw_hosted.is_ok(), "never switched to hosted relay: {:?}", owner.kept);

    let mut local = Local::new(&studio).await;
    let (_window, address) = opens_a_window_for_anywhere(&mut local).await;
    let key = yori_net::PublicKey::from_bytes(local.key().await.key).unwrap();
    assert_eq!(address, format!("y1:{key}@{}", written(&hosted)));
    listened_for(&hosted, 1).await;
}
