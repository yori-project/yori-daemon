//! A machine's home relay through the client crate: a client of another machine
//! passes on to its home what that machine told it of its relay, and
//! `Client::set_relay` turns the relay on for the machine at both ends. Real
//! daemons on loopback, and the relay program, started for the test with a
//! certificate made for it.

use crate::support::{Machine, eventually, holds, within};
use std::time::Duration;
use yori_client::{Client, DirectPaths, JoinFrom, MachineState, Path, Role};
use yori_test_relay::TestRelay;

const WAIT: Duration = Duration::from_secs(30);

/// A relay on 127.0.0.1, on a port the OS picks: the relay program,
/// started for the test (`yori_test_relay`).
async fn relay() -> TestRelay {
    TestRelay::start().await
}

/// A machine whose home relay is `written`.
fn machine_at(written: &str) -> Machine {
    let machine = Machine::new();
    let config = format!("[network]\nlisten = [\"127.0.0.1\"]\nlan = false\nrelay = \"{written}\"\n");
    std::fs::write(machine.home.join("config.toml"), config).unwrap();
    machine
}

fn key_of(machine: &Machine) -> String {
    let json: serde_json::Value = serde_json::from_str(&machine.yori(&["key", "--json"])).unwrap();
    json["key"].as_str().unwrap().to_string()
}

/// What `home` keeps of studio's relay, as `yori machines --json` lists it.
fn relay_listed(home: &Machine) -> serde_json::Value {
    let listed: serde_json::Value = serde_json::from_str(&home.yori(&["machines", "--json", "--no-check"])).unwrap();
    listed[0]["relay"].clone()
}

async fn listened_for(relay: &TestRelay, keys: u64) {
    let seen = eventually(WAIT, async || holds(relay.counts().await.listening == keys)).await;
    assert!(seen.is_ok(), "{} keys are listened for at the relay, not {keys}", relay.counts().await.listening);
}

#[tokio::test]
async fn a_machines_relay_is_kept_as_it_tells_it_and_turned_on_and_off_at_both_ends() {
    let relay = relay().await;
    let written = format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin());
    let (laptop, studio) = (machine_at(&written), machine_at(&written));
    // As the SSH bootstrap leaves them: studio trusts the laptop, and the
    // laptop dials studio at its address. Nothing was said of a relay.
    let (_here, _bob) = (laptop.connect("alice").await, studio.connect("bob").await);
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]);
    assert_eq!(relay_listed(&laptop), serde_json::Value::Null);

    // Studio tells its owner's client its home relay; the client tells
    // the laptop's daemon, which keeps it, off.
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let off = serde_json::json!({"relay": written, "on": false});
    let kept = eventually(WAIT, async || holds(relay_listed(&laptop) == off)).await;
    assert!(kept.is_ok(), "the laptop keeps {} of studio's relay", relay_listed(&laptop));
    let told = remote.home_relay().expect("an owner is told the home relay").expect("it has one");
    assert_eq!((told.relay.as_str(), told.address), (written.as_str(), format!("y1:{}@{written}", key_of(&studio))));
    assert_eq!(relay.counts().await.connections, 0, "nobody needs the relay yet");

    // On: studio is at its relay, and the laptop dials it through it.
    within("turning the relay on", remote.set_relay(true)).await.unwrap();
    listened_for(&relay, 1).await;
    assert_eq!(relay_listed(&laptop), serde_json::json!({"relay": written, "on": true}));
    // A client made now reaches studio whichever way answers first.
    let again = within("reaching studio again", Client::connect_to_with(laptop.options("alice"), "studio")).await;
    assert!(again.is_ok(), "{:?}", again.err());

    // Off again: studio leaves its relay, and the laptop dials only its
    // address.
    within("turning the relay off", remote.set_relay(false)).await.unwrap();
    listened_for(&relay, 0).await;
    assert_eq!(relay_listed(&laptop), off);

    // Asked of this machine's own daemon, there is no machine to turn it
    // on for.
    let here = laptop.connect("alice").await;
    let refused = within("asking this machine", here.set_relay(true)).await.unwrap_err();
    assert!(refused.to_string().contains("a machine this home dials"), "{refused}");
}

/// A client of studio made while its relay was off, which the app keeps
/// for as long as it runs, dials studio through its relay from its next
/// dial once the relay is on: it reads again how its home lists studio.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_client_made_while_the_relay_was_off_dials_through_it_from_its_next_dial() {
    let relay = relay().await;
    let written = format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin());
    let (laptop, studio) = (machine_at(&written), machine_at(&written));
    let (_here, _bob) = (laptop.connect("alice").await, studio.connect("bob").await);
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at: std::net::SocketAddr = net["listening"][0].as_str().unwrap().parse().unwrap();
    // The laptop reaches studio's address through a stand-in for the
    // network between them, which can go.
    let network = crate::support::forwarder::Forwarder::to(at).await;
    laptop.yori(&["machines", "add", "studio", &network.at.to_string(), "--key", &key_of(&studio)]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    within("turning the relay on", remote.set_relay(true)).await.unwrap();
    listened_for(&relay, 1).await;
    assert_eq!(relay.counts().await.packets, 0, "nothing was dialed through the relay yet");

    // Studio's address answers that nothing listens there: the client
    // dials studio again, and finds it through its relay.
    network.refuses(true);
    let through = eventually(WAIT, async || holds(relay.counts().await.packets > 0)).await;
    assert!(through.is_ok(), "the client dialed studio again only at its address: {:?}", relay.counts().await);
}

/// Whether `machine` lets some key in through its home relay, as its
/// trust store keeps it.
fn lets_a_key_in_through_its_relay(machine: &Machine) -> bool {
    let kept = std::fs::read_to_string(machine.home.join("trust.json")).unwrap();
    kept.contains("\"through_relay\": true")
}

#[tokio::test]
async fn the_home_decides_first_so_a_home_that_cant_answer_leaves_the_machine_as_it_was() {
    let relay = relay().await;
    let written = format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin());
    let (laptop, studio) = (machine_at(&written), machine_at(&written));
    let (_here, _bob) = (laptop.connect("alice").await, studio.connect("bob").await);
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let off = serde_json::json!({"relay": written, "on": false});
    let kept = eventually(WAIT, async || holds(relay_listed(&laptop) == off)).await;
    assert!(kept.is_ok(), "the laptop keeps {} of studio's relay", relay_listed(&laptop));

    // The laptop's daemon is gone: it can't take the relay on, so studio
    // is never asked to let the laptop in through it.
    laptop.kill_daemon();
    let refused = within("turning the relay on", remote.set_relay(true)).await.unwrap_err();
    assert!(!lets_a_key_in_through_its_relay(&studio), "studio was changed first: {refused}");
}

/// The relay turned off from a client that reaches studio through it:
/// the laptop's home takes it off first, studio refuses (it would leave
/// that client no way there), and the home is put back as it was.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_machine_that_refuses_puts_its_home_back_as_it_was() {
    let relay = relay().await;
    let written = format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin());
    let (laptop, studio) = (machine_at(&written), machine_at(&written));
    let (_here, _bob) = (laptop.connect("alice").await, studio.connect("bob").await);
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at: std::net::SocketAddr = net["listening"][0].as_str().unwrap().parse().unwrap();
    let network = crate::support::forwarder::Forwarder::to(at).await;
    laptop.yori(&["machines", "add", "studio", &network.at.to_string(), "--key", &key_of(&studio)]);
    let first = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    within("turning the relay on", first.set_relay(true)).await.unwrap();
    listened_for(&relay, 1).await;
    let on = serde_json::json!({"relay": written, "on": true});
    assert_eq!(relay_listed(&laptop), on);

    // A client that reaches studio through its relay alone.
    network.refuses(true);
    let through = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let refused = within("turning the relay off", through.set_relay(false)).await.unwrap_err();
    assert!(refused.to_string().contains("reaches this machine through its relay now"), "{refused}");
    assert_eq!(relay_listed(&laptop), on, "the home was left off while studio kept its relay on");
}

#[tokio::test]
async fn a_machine_reached_through_its_relay_says_so_with_the_relay_it_goes_through() {
    let relay = relay().await;
    let written = format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin());
    let (laptop, studio) = (machine_at(&written), machine_at(&written));
    let (_here, _bob) = (laptop.connect("alice").await, studio.connect("bob").await);
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at: std::net::SocketAddr = net["listening"][0].as_str().unwrap().parse().unwrap();
    let network = crate::support::forwarder::Forwarder::to(at).await;
    laptop.yori(&["machines", "add", "studio", &network.at.to_string(), "--key", &key_of(&studio)]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    // Straight to its address first: on no LAN (loopback isn't private).
    let mut state = remote.state();
    let direct = within("online, direct", async {
        loop {
            if let MachineState::Online { path: Path::Direct { at, lan }, .. } = state.now() {
                break (at, lan);
            }
            state.next().await;
        }
    })
    .await;
    assert_eq!(direct, (network.at, false));
    within("turning the relay on", remote.set_relay(true)).await.unwrap();
    listened_for(&relay, 1).await;

    // Its address goes: it is dialed again, and reached through its relay,
    // which is shown as a person reads it, never with its pin.
    network.refuses(true);
    let shown = format!("127.0.0.1:{}", relay.udp_addr().port());
    let relayed = within("online, through the relay", async {
        loop {
            if let MachineState::Online { path: path @ Path::Relayed { .. }, .. } = state.now() {
                break path;
            }
            state.next().await;
        }
    })
    .await;
    assert_eq!(relayed, Path::Relayed { relay: shown });
}

#[tokio::test]
async fn this_machine_s_client_is_told_its_relay_and_makes_invites_and_windows_for_anywhere() {
    let relay = relay().await;
    let written = format!("127.0.0.1:{}#{}", relay.udp_addr().port(), relay.pin());
    let studio = machine_at(&written);
    let here = studio.connect("bob").await;
    let address = format!("y1:{}@{written}", key_of(&studio));
    let told = eventually(WAIT, async || holds(here.home_relay().is_some())).await;
    assert!(told.is_ok(), "this machine's client is told its home relay");
    assert_eq!(here.home_relay().and_then(Result::ok).map(|home| home.address), Some(address.clone()));
    assert_eq!(here.direct_paths().now(), DirectPaths::On);

    // A window for anywhere carries the address the other machine pairs with.
    let asked = std::time::Instant::now();
    let window = within("a window for anywhere", here.open_pairing_anywhere()).await.unwrap();
    assert_eq!(window.anywhere(), Some(address.as_str()));
    // It ends by the daemon's own time left: its 5 minutes from when it opened.
    let ends = window.ends().expect("a window says when it ends");
    assert!(ends > asked + Duration::from_secs(290) && ends <= std::time::Instant::now() + Duration::from_secs(300));
    listened_for(&relay, 1).await;
    drop(window);
    let local = within("a window for its networks", here.open_pairing()).await.unwrap();
    assert_eq!(local.anywhere(), None);
    drop(local);

    // So does an invite for anywhere; one for its networks doesn't.
    let started = here
        .start(yori_client::StartTerminal {
            session: None,
            folder: None,
            command: Some(vec!["/bin/cat".into()]),
            size: yori_client::Size { cols: 80, rows: 24 },
            keep: Some(false),
            conversation: None,
        })
        .await
        .unwrap();
    let ten = Duration::from_secs(600);
    let anywhere = here.invite(&started.session, Role::Viewer, ten, JoinFrom::Anywhere).await.unwrap();
    assert_eq!(anywhere.invite().anywhere.as_deref(), Some(address.as_str()));
    let networks = here.invite(&started.session, Role::Viewer, ten, JoinFrom::Networks).await.unwrap();
    assert_eq!(networks.invite().anywhere, None);
}

#[tokio::test]
async fn a_machine_that_uses_no_relay_makes_nothing_for_anywhere_and_says_why() {
    let studio = machine_at("off");
    let here = studio.connect("bob").await;
    let refused = within("a window for anywhere", here.open_pairing_anywhere()).await.err().expect("refused");
    assert!(refused.to_string().contains("uses no relay"), "{refused}");
}

#[tokio::test]
async fn a_machine_left_at_the_unnamed_hosted_relay_says_it_has_none_and_why() {
    // The default is no relay, told as
    // that, and nothing for anywhere is made.
    let studio = Machine::new();
    let here = studio.connect("bob").await;
    let told = eventually(WAIT, async || holds(here.home_relay().is_some())).await;
    assert!(told.is_ok(), "this machine's client is told why it has no relay");
    assert_eq!(here.home_relay(), Some(Err(yori_client::NoRelay::Unnamed)));
    let refused = within("a window for anywhere", here.open_pairing_anywhere()).await.err().expect("refused");
    assert!(refused.to_string().contains("has no relay yet"), "{refused}");
}
