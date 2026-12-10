//! A connection that came through the relay, cut off (#245; #231): its
//! last message, `LetInNoMore`, is acknowledged by the other end's pump
//! once the stream's end follows it, so the daemon closes it as soon as
//! it is delivered, never waiting for the other end to hang up; and while
//! it is on its way the daemon stays at its relay, though nobody else
//! needs the relay any more.

use crate::cut_off::Lossy;
use crate::home_relay::{listened_for, opens_a_window_for_anywhere, relay, written};
use crate::pairing::{Local, Machine, Scratch, WAIT, machine_in};
use crate::support::{eventually, holds};
use std::sync::Arc;
use tokio::time::timeout;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, Ended, RecvStream, SendStream, Through, Timers};
use yori_net::relay::OwnAddresses;
use yori_proto::relay::RelayAsk;
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};
use yori_relay_client::RelayAt;
use yori_relay_protocol::handshake::check::Check;
use yori_test_relay::TestRelay;

/// The longest idle timeout a machine may be set to: what a daemon waits
/// for a last message at most, past any test's patience.
const IDLE_MOST: u64 = 300;

/// How long what the relay sends the laptop takes to reach it, across a
/// network far longer than loopback.
const LONG_WAY: std::time::Duration = std::time::Duration::from_millis(100);

/// A machine at `relay` that waits the longest it may for a connection it
/// hears nothing on.
async fn idling_long_at(relay: &TestRelay) -> Machine {
    let home = Scratch::new();
    let relay = written(relay);
    let config =
        format!("[network]\nlisten = [\"127.0.0.1\"]\nlan = false\nrelay = \"{relay}\"\nidle_timeout = {IDLE_MOST}\n");
    std::fs::write(home.0.join("config.toml"), config).unwrap();
    machine_in(home, |_| {}).await
}

/// One connection's client end, said hello on.
struct Client {
    rd: proto::Reader<RecvStream>,
    wr: proto::Writer<SendStream>,
}

impl Client {
    /// Ask on channel 0: the answer, what came before it passed over.
    async fn ask(&mut self, msg: ClientMsg) -> ServerMsg {
        let id = msg.id().unwrap();
        proto::send_on(&mut self.wr, 0, &msg).await.unwrap();
        loop {
            let (_, m) = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd)).await.unwrap().unwrap().unwrap();
            if m.id() == Some(id) {
                return m;
            }
        }
    }

    /// Everything it is sent from now until its stream ends.
    async fn told_to_the_end(mut self) -> Vec<ServerMsg> {
        let mut told = Vec::new();
        while let Ok(Some((_, msg))) = proto::recv_on::<_, ServerMsg>(&mut self.rd).await {
            told.push(msg);
        }
        told
    }
}

/// `key` dialing the machine whose key is `studio` through `relay`,
/// reached at its own port or at `port` in front of it, said hello on. It
/// tells no address of its own, so the connection stays on the relay.
async fn dialed_through(relay: &TestRelay, port: u16, studio: [u8; 32], key: &DeviceKey) -> (Connection, Client) {
    let at = RelayAt { host: "127.0.0.1".into(), port, check: Check::Pinned(relay.pin()), udp_patience: WAIT };
    let through = Through { relay: Arc::new(at), key: yori_net::PublicKey::from_bytes(studio).unwrap() };
    let nowhere = std::env::temp_dir().join(format!("yori-tells-nothing-{}", std::process::id()));
    // Legacy's names, as 0.1.1 offers them. One through the relay can
    // move whichever name it agreed on: the connection this test is for.
    let dialer = Dialer::new(key.clone(), Timers::default()).telling(OwnAddresses::Listed(nowhere)).offering_legacy();
    let conn = dialer.dial_through("studio", &[], &through, ALPN).await.unwrap();
    assert!(conn.move_ticket().is_some(), "a connection that can move");
    greeted(conn).await
}

/// `key` dialing the machine whose key is `studio` at `address`, said
/// hello on.
async fn dialed_at(address: &str, studio: [u8; 32], key: &DeviceKey) -> (Connection, Client) {
    let expect = yori_net::tls::Expect::Key(yori_net::PublicKey::from_bytes(studio).unwrap());
    let dialer = Dialer::new(key.clone(), Timers::default()).offering_legacy();
    greeted(dialer.dial("studio", &[address.to_string()], expect, ALPN).await.unwrap()).await
}

/// `conn`'s stream, said hello on.
async fn greeted(conn: Connection) -> (Connection, Client) {
    let (send, recv) = conn.open_stream().await.unwrap();
    let mut client = Client { rd: proto::reader(recv), wr: proto::writer(send) };
    proto::send_hello(&mut client.wr, &Hello { version: PROTOCOL_VERSION, name: "laptop".into() }).await.unwrap();
    let greeted = timeout(WAIT, proto::recv_greeting(&mut client.rd)).await.unwrap().unwrap();
    assert!(matches!(greeted, Some(Greeting::Welcome(_))), "{greeted:?}");
    (conn, client)
}

/// `owner`'s machine trusts `key` as a device called "laptop", and is at
/// its relay for a pairing window for anywhere: the machine's key, and the
/// window's channel.
async fn trusting_a_laptop_at_its_relay(relay: &TestRelay, owner: &mut Local, key: &DeviceKey) -> ([u8; 32], u16) {
    let (window, _) = opens_a_window_for_anywhere(owner).await;
    listened_for(relay, 1).await;
    let trusted = owner.ask(|id| ClientMsg::TrustAdd { id, key: *key.public().as_bytes(), name: "laptop".into() });
    assert!(matches!(trusted.await.1, ServerMsg::Trusted { .. }));
    (owner.key().await.key, window)
}

async fn untrusts_the_laptop(owner: &mut Local) {
    let untrusted = owner.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false });
    assert!(matches!(untrusted.await.1, ServerMsg::Untrusted { .. }));
}

fn is_told_why(told: &[ServerMsg]) -> bool {
    matches!(told.last(), Some(ServerMsg::LetInNoMore { why }) if why.contains("your key"))
}

#[tokio::test]
async fn a_device_cut_off_through_the_relay_is_closed_once_its_last_message_is_delivered() {
    // Before #245 the daemon knew a last message on a connection that can
    // move was delivered only once the other end hung up, which this one
    // never does, and so waited out its idle time.
    let relay = relay().await;
    let studio = idling_long_at(&relay).await;
    let mut owner = Local::new(&studio).await;
    let laptop = DeviceKey::generate().unwrap();
    let (key, _window) = trusting_a_laptop_at_its_relay(&relay, &mut owner, &laptop).await;
    let (conn, laptops) = dialed_through(&relay, relay.udp_addr().port(), key, &laptop).await;
    let reading = tokio::spawn(laptops.told_to_the_end());
    untrusts_the_laptop(&mut owner).await;
    let told = timeout(WAIT, reading).await.expect("its stream never ended").unwrap();
    assert!(is_told_why(&told), "{told:?}");
    let ended = timeout(WAIT, conn.closed()).await.expect("closed only once the laptop hangs up");
    assert!(matches!(&ended, Ended::Refused(why) if why.contains("your key")), "{ended:?}");
}

#[tokio::test]
async fn a_relay_nobody_needs_any_more_is_left_only_once_a_last_message_through_it_is_delivered() {
    // Before #245 the daemon left its relay as soon as the change to its
    // trust store that cut the laptop off was done, taking with it the
    // last message still on its way through the relay.
    let relay = relay().await;
    let studio = idling_long_at(&relay).await;
    let mut owner = Local::new(&studio).await;
    let laptop = DeviceKey::generate().unwrap();
    let trusted = owner.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() });
    assert!(matches!(trusted.await.1, ServerMsg::Trusted { .. }));
    let key = owner.key().await.key;
    // The laptop turns the relay on for itself from studio's network: from
    // then on it alone needs the relay, and studio is at it for it.
    let address = owner.listening().await[0].clone();
    let (_direct, mut on_the_lan) = dialed_at(&address, key, &laptop).await;
    let reached = on_the_lan.ask(ClientMsg::Relay(RelayAsk::ReachMe { id: 1, on: true })).await;
    assert!(matches!(reached, ServerMsg::Done { .. }), "{reached:?}");
    listened_for(&relay, 1).await;
    // What reaches the laptop takes a while, so what was lost is sent
    // again well after studio could have left the relay.
    let front = Lossy::delaying(relay.udp_addr(), LONG_WAY).await;
    let (_conn, laptops) = dialed_through(&relay, front.at.port(), key, &laptop).await;

    // Its last message is lost on the way, as is whatever studio sends
    // after the change that cut it off, until something is: then the
    // network is back.
    front.loses(true);
    untrusts_the_laptop(&mut owner).await;
    let lost = front.lost();
    let more_lost = eventually(WAIT, async || holds(front.lost() > lost)).await;
    assert!(more_lost.is_ok(), "studio sent nothing more to the laptop");
    front.loses(false);
    let told = timeout(WAIT, laptops.told_to_the_end()).await.expect("its stream never ended");
    assert!(is_told_why(&told), "its last message was lost with the relay: {told:?}");
    listened_for(&relay, 0).await;
}
