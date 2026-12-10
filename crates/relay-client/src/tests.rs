//! A connection to a relay by hand, in either protocol major the relay
//! settles: each test speaks the major [`opened`] gives, and those that
//! hold what differs between majors run in each.
//!
//! A connection taken over while its place's dials go on. The relay says
//! `Proved` on the stream and passes the place's packets in datagrams, which
//! the stream doesn't wait for, so a machine may read packets of its dials
//! before it reads `Proved`. A relay by hand on an in-memory stream writes them
//! in that order. And a take-over whose connection is lost before its `Proved`
//! comes leaves the connection going, for the next to take the place over with
//! the secret before.

use super::open::Opened;
use super::prove::proven;
use super::task::{Incoming, Request, ask, taken_over};
use super::{Again, Connection, Event, Events, NotTakenOver, RelayAt, Transport, UDP_PATIENCE, start};
use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use yori_net::DeviceKey;
use yori_net::relay::{Why, Words};
use yori_relay_protocol::frame::{
    Coded as _, Decoded, DialId, FromRelay, KEEPS_PLACE_LEAST, KEEPS_PLACE_MOST, MAX_PLACE_DIALS, PLACE_DIALS,
    PlaceDial, ToRelay, Wire,
};
use yori_relay_protocol::handshake::check::Check;
use yori_relay_protocol::handshake::exchange::TakingOver;
use yori_relay_protocol::link::{self, codec_by_hand};
use yori_relay_protocol::major::{Major, SPOKEN};
use yori_relay_protocol::proof::Exported;
use yori_relay_protocol::proof::{EXPORTED, KnownAs};
use yori_relay_protocol::take_over::{Claim, Secret};

mod legacy_bytes;
mod majors;
mod unknown_kinds;

const HOST: &str = "relay.test";

/// What every connection here exports for the key proof.
const EXPORTED_BYTES: [u8; EXPORTED] = [5; EXPORTED];

/// The relay's end of an in-memory connection, written frame by frame in
/// exactly the order given, in the protocol major the connection settled.
struct RelayByHand {
    read: FramedRead<ReadHalf<DuplexStream>, LengthDelimitedCodec>,
    write: FramedWrite<WriteHalf<DuplexStream>, LengthDelimitedCodec>,
    major: Major,
}

impl RelayByHand {
    async fn says(&mut self, frame: Wire<FromRelay>) {
        let bytes = FromRelay::encode(frame, self.major).expect("a frame the major has words for");
        self.says_bytes(bytes).await;
    }

    /// Say `bytes` as one frame, whatever they are.
    async fn says_bytes(&mut self, bytes: impl Into<Bytes>) {
        self.write.send(bytes.into()).await.unwrap();
    }

    async fn packet(&mut self, dial: u32, packet: &'static [u8]) {
        self.says(Wire::Packet { dial: DialId(dial), packet: Bytes::from_static(packet) }).await;
    }

    async fn heard(&mut self) -> Wire<ToRelay> {
        heard_in(&self.read.next().await.unwrap().unwrap(), self.major)
    }

    /// The next frame the machine says that isn't a ping.
    async fn heard_but_pings(&mut self) -> Wire<ToRelay> {
        loop {
            match self.heard().await {
                Wire::Control(ToRelay::Ping) => {}
                frame => return frame,
            }
        }
    }

    /// Challenge the machine and hear its proof: with it, the claim of
    /// the take-over it makes, if it makes one.
    async fn challenges(&mut self) -> Option<Claim> {
        self.says(Wire::Control(FromRelay::Challenge { nonce: [1; 32], capabilities: Default::default() })).await;
        match self.heard().await {
            Wire::Control(ToRelay::Prove { takes_over, .. }) => takes_over,
            other => panic!("no proof: {other:?}"),
        }
    }

    async fn proves(&mut self, secret: Secret) {
        self.proves_keeping(secret, 90).await;
    }

    /// Take the proof, saying the relay keeps a quiet place `keeps_place`
    /// seconds.
    async fn proves_keeping(&mut self, secret: Secret, keeps_place: u16) {
        let address = SocketAddr::from(([192, 0, 2, 7], 4000));
        self.says(Wire::Control(FromRelay::Proved { address, secret, keeps_place })).await;
    }
}

/// What the machine said in `frame`, read in `major`.
fn heard_in(frame: &[u8], major: Major) -> Wire<ToRelay> {
    match ToRelay::decode(frame, major) {
        Decoded::Frame(frame) => frame,
        other => panic!("the machine said {other:?} in {major:?}"),
    }
}

/// A connection to a relay by hand, not yet proved, in major 1, which a
/// relay of 0.2.0 or later settles: the machine's end and the relay's.
fn opened() -> (Opened, RelayByHand) {
    opened_in(Major::One)
}

/// [`opened`], in `major`.
fn opened_in(major: Major) -> (Opened, RelayByHand) {
    opened_holding(1 << 16, major)
}

/// [`opened_in`], its stream holding at most `bytes` each way that the
/// other end hasn't read.
fn opened_holding(bytes: usize, major: Major) -> (Opened, RelayByHand) {
    let (machine, relay) = tokio::io::duplex(bytes);
    let (machine_read, machine_write) = tokio::io::split(machine);
    let (relay_read, relay_write) = tokio::io::split(relay);
    let link = link::over(machine_read, machine_write, None, major);
    let opened =
        Opened { link, exported: Exported::new(EXPORTED_BYTES), transport: Transport::Tcp, cut: None, from: None };
    let relay = RelayByHand {
        read: FramedRead::new(relay_read, codec_by_hand()),
        write: FramedWrite::new(relay_write, codec_by_hand()),
        major,
    };
    (opened, relay)
}

/// The next event that isn't the word that the relay isn't answering: a
/// relay by hand that says nothing for a while is heard as one that
/// stopped answering.
async fn next_heard(events: &mut Events) -> Option<Event> {
    loop {
        match events.next().await {
            Some(Event::Unanswered) => {}
            event => return event,
        }
    }
}

fn again(key: &DeviceKey) -> Again {
    let at = RelayAt { host: HOST.to_string(), port: 1, check: Check::Web, udp_patience: UDP_PATIENCE };
    Again { at, key: key.clone(), outgoing: std::sync::Mutex::new(None), cached: Default::default() }
}

/// A connection proved to a relay by hand, with no place taken over:
/// the connection, its events, the relay's end, and its secret there.
async fn connected(key: &DeviceKey) -> (Connection, Events, RelayByHand, Secret) {
    connected_keeping(key, 90).await
}

/// [`connected`] to a relay that says it keeps a quiet place
/// `keeps_place` seconds.
async fn connected_keeping(key: &DeviceKey, keeps_place: u16) -> (Connection, Events, RelayByHand, Secret) {
    connected_in(key, keeps_place, Major::One).await
}

/// [`connected_keeping`], in `major`.
async fn connected_in(key: &DeviceKey, keeps_place: u16, major: Major) -> (Connection, Events, RelayByHand, Secret) {
    let (first, mut relay) = opened_in(major);
    let secret = Secret::new().unwrap();
    let known = KnownAs::Name(HOST.to_string());
    let (proved, ()) = tokio::join!(proven(first, key, None, &known), async {
        assert_eq!(relay.challenges().await, None);
        relay.proves_keeping(secret, keeps_place).await;
    });
    let (incoming, now) = proved.unwrap_or_else(|failed| panic!("not proved: {:?}", failed.why));
    let (connection, events) = start(incoming, now, again(key));
    (connection, events, relay, secret)
}

fn exported() -> Exported {
    Exported::new(EXPORTED_BYTES)
}

#[tokio::test]
async fn a_take_over_whose_packets_come_ahead_of_its_proof_is_taken_in_either_major_from_either() {
    // A take-over's claim is bytes from TLS and a MAC, the same in every
    // major: a place held in one is taken over in the other.
    let majors = SPOKEN.into_iter().flat_map(|from| SPOKEN.map(|to| (from, to)));
    for (from, major) in majors {
        let key = DeviceKey::generate().unwrap();
        let (connection, mut events, _old, secret) = connected_in(&key, 90, from).await;

        let (second, mut new) = opened_in(major);
        let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(second) }), async {
            let claim = new.challenges().await.expect("no take-over");
            assert!(secret.proved_by(&claim.proof, &exported()));
            new.packet(3, b"ahead of its proof").await;
            new.proves(Secret::new().unwrap()).await;
            new.packet(3, b"after it").await;
        });
        taken.unwrap();
        for packet in [&b"ahead of its proof"[..], b"after it"] {
            let heard = next_heard(&mut events).await;
            let packet = Some(Event::Packet { dial: DialId(3), packet: Bytes::from(packet) });
            assert_eq!(heard, packet, "from {from:?} to {major:?}");
        }
    }
}

#[tokio::test]
async fn a_take_over_lost_before_its_proved_leaves_the_connection_going_and_the_next_proves_the_secret_before() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, old, secret) = connected(&key).await;

    // The relay hands the place to the take-over and hangs the old
    // connection up, and the take-over's connection is lost before its
    // `Proved` comes.
    let (lost, mut relay_lost) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(lost) }), async move {
        assert_eq!(relay_lost.challenges().await.expect("no take-over").number, 1);
        drop(old);
        drop(relay_lost);
    });
    assert!(matches!(taken, Err(NotTakenOver::Unreached(_))), "{taken:?}");

    // The connection goes on: the next take-over proves the secret it
    // holds, the one before, as a later number, and says it holds the
    // one it is given.
    let (next, mut relay_next) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(next) }), async {
        let claim = relay_next.challenges().await.expect("no take-over");
        assert_eq!(claim.number, 2);
        assert!(secret.proved_by(&claim.proof, &exported()));
        relay_next.proves(Secret::new().unwrap()).await;
        assert_eq!(relay_next.heard().await, Wire::Control(ToRelay::HoldsSecret));
        relay_next.packet(3, b"through the next").await;
    });
    taken.unwrap();
    let packet = Bytes::from_static(b"through the next");
    assert_eq!(next_heard(&mut events).await, Some(Event::Packet { dial: DialId(3), packet }));
}

#[tokio::test]
async fn a_connection_whose_old_transport_ends_after_a_take_over_was_given_up_waits_for_the_next() {
    let key = DeviceKey::generate().unwrap();
    let (connection, _events, _old, _secret) = connected(&key).await;
    // A take-over whose connection never opens is given up, as one from a
    // network the machine has left: nothing is under way now.
    let never = connection.take_over_on(std::future::pending());
    assert!(tokio::time::timeout(Duration::from_millis(50), never).await.is_err());
    assert!(connection.shared.taking_over.try_lock().is_ok());

    // The reader hears its transport connection end now: it waits for the
    // next take-over, and reads what that one brings.
    let (requests, mut asked) = tokio::sync::mpsc::channel(1);
    let waiting = taken_over(&mut asked, &connection.shared, 0, tokio::time::Instant::now());
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending(), "the connection ended at once");
    let (next, _relay) = opened();
    let incoming = Incoming { receiver: next.link.receiver, ahead: Vec::new(), number: 2 };
    assert!(requests.try_send(Request::Read(Box::new(incoming))).is_ok());
    assert!(waiting.await.is_some(), "the next take-over wasn't read");
}

#[tokio::test]
async fn a_transport_this_machine_cut_waits_for_a_take_over_rather_than_ending_the_connection() {
    let key = DeviceKey::generate().unwrap();
    let from = SocketAddr::from(([192, 0, 2, 9], 41000));
    let (first, mut old) = opened();
    let first = Opened { from: Some(from), ..first };
    let secret = Secret::new().unwrap();
    let known = KnownAs::Name(HOST.to_string());
    let (proved, ()) = tokio::join!(proven(first, &key, None, &known), async {
        old.challenges().await;
        old.proves(secret).await;
    });
    let (incoming, now) = proved.unwrap_or_else(|failed| panic!("not proved: {:?}", failed.why));
    let (connection, mut events) = start(incoming, now, again(&key));

    // Cut from where it went out (its network is gone): it ends there, and
    // the connection waits for a take-over from elsewhere. Cut from
    // elsewhere, nothing changes.
    assert!(!connection.cut_from(SocketAddr::from(([192, 0, 2, 10], 41000))));
    assert!(connection.cut_from(from));
    drop(old);
    let ended = tokio::time::timeout(Duration::from_millis(200), next_heard(&mut events)).await;
    assert!(ended.is_err(), "the connection ended with its transport: {ended:?}");
    let (next, mut relay_next) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(next) }), async {
        relay_next.challenges().await.expect("no take-over");
        relay_next.proves(Secret::new().unwrap()).await;
        relay_next.packet(3, b"from elsewhere").await;
    });
    taken.unwrap();
    let packet = Bytes::from_static(b"from elsewhere");
    assert_eq!(next_heard(&mut events).await, Some(Event::Packet { dial: DialId(3), packet }));
}

#[tokio::test(start_paused = true)]
async fn a_connection_waits_for_a_take_over_only_as_long_as_its_relay_said_it_keeps_the_place_within_bounds() {
    let tells = [(45, Duration::from_secs(45)), (0, KEEPS_PLACE_LEAST), (u16::MAX, KEEPS_PLACE_MOST)];
    for (keeps_place, kept) in tells {
        let key = DeviceKey::generate().unwrap();
        let (connection, mut events, old, _secret) = connected_keeping(&key, keeps_place).await;
        let heard = tokio::time::Instant::now();

        // The relay says nothing for a while; then a take-over starts and
        // is given up, and the old connection ends.
        tokio::time::sleep(Duration::from_secs(20)).await;
        let never = connection.take_over_on(std::future::pending());
        assert!(tokio::time::timeout(Duration::from_millis(1), never).await.is_err());
        drop(old);
        assert_eq!(next_heard(&mut events).await, None, "the connection went on");
        let waited = heard.elapsed();
        let told = format!("it waited {waited:?} from when the relay, keeping {keeps_place} s, was last heard");
        assert!(waited >= kept && waited < kept + Duration::from_secs(1), "{told}");
    }
}

/// Take `connection` over on a connection by hand whose relay says, after
/// `Proved`, that the place has `dials` (and listens or not): the relay's
/// end, once the machine has said it holds its secret.
async fn take_over_to(connection: &Connection, listening: bool, dials: Vec<PlaceDial>) -> RelayByHand {
    let (next, mut relay) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(next) }), async {
        relay.challenges().await.expect("no take-over");
        relay.proves(Secret::new().unwrap()).await;
        relay.says(Wire::Control(FromRelay::Place { listening, dials, more: false })).await;
        assert_eq!(relay.heard().await, Wire::Control(ToRelay::HoldsSecret));
    });
    taken.unwrap();
    relay
}

#[tokio::test]
async fn a_dial_answered_to_the_old_connection_is_answered_from_the_place_the_take_over_is_told() {
    let key = DeviceKey::generate().unwrap();
    let (connection, _events, mut old, _secret) = connected(&key).await;
    let to = DeviceKey::generate().unwrap().public();
    let dialing = tokio::spawn({
        let connection = connection.clone();
        async move { connection.dial(to).await }
    });
    // The relay hears the dial on the old connection; its answer is lost
    // with that connection.
    let Wire::Control(ToRelay::Dial { ask, .. }) = old.heard_but_pings().await else { panic!("no dial") };

    let dials = vec![PlaceDial::Asked { ask, dial: DialId(5), open: true }];
    let _relay = take_over_to(&connection, false, dials).await;
    assert_eq!(dialing.await.unwrap(), Ok(DialId(5)));
}

#[tokio::test]
async fn a_dial_ended_while_the_machine_was_away_is_ended_here_when_its_place_says_so() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, mut old, _secret) = connected(&key).await;
    let to = DeviceKey::generate().unwrap().public();
    let dialing = tokio::spawn({
        let connection = connection.clone();
        async move { connection.dial(to).await }
    });
    let Wire::Control(ToRelay::Dial { ask, .. }) = old.heard_but_pings().await else { panic!("no dial") };
    old.says(Wire::Control(FromRelay::Dialed { ask, dial: DialId(5) })).await;
    assert_eq!(dialing.await.unwrap(), Ok(DialId(5)));

    // Its other end ended it while the machine was away: the place doesn't
    // have it.
    let _relay = take_over_to(&connection, false, Vec::new()).await;
    assert_eq!(next_heard(&mut events).await, Some(Event::Ended { dial: DialId(5) }));
}

#[tokio::test]
async fn a_dial_made_to_the_place_while_the_machine_was_away_is_told_and_accepted() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _old, _secret) = connected(&key).await;
    let address = SocketAddr::from(([192, 0, 2, 8], 4200));
    let dials = vec![PlaceDial::Arrived { dial: DialId(9), address, open: false }];
    let mut relay = take_over_to(&connection, true, dials).await;
    assert_eq!(next_heard(&mut events).await, Some(Event::Arrived { dial: DialId(9), address }));
    assert_eq!(relay.heard_but_pings().await, Wire::Control(ToRelay::Accept { dial: DialId(9) }));
}

#[tokio::test]
async fn a_dial_asked_once_a_take_over_has_moved_the_connection_counts_as_sent_where_it_went() {
    let key = DeviceKey::generate().unwrap();
    let (connection, _events, _old, secret) = connected(&key).await;
    // A take-over moves the connection to a new transport connection; its
    // reader hasn't read that one yet.
    let (next, mut relay) = opened();
    let known = KnownAs::Name(HOST.to_string());
    let (proved, ()) = tokio::join!(proven(next, &key, Some(TakingOver { secret, number: 1 }), &known), async {
        relay.challenges().await.expect("no take-over");
        relay.proves(Secret::new().unwrap()).await;
    });
    let (_incoming, now) = proved.unwrap_or_else(|failed| panic!("not proved: {:?}", failed.why));
    *connection.shared.now.lock().unwrap() = now;

    // A dial asked now goes out on the new one, and counts as asked there:
    // its place's word doesn't have it to ask again.
    let (answer, _answered) = tokio::sync::oneshot::channel();
    let to = DeviceKey::generate().unwrap().public();
    ask(Request::Dial { ask: 7, to, answer }, &connection.shared);
    let squared = connection.shared.dials.lock().unwrap().square(false, &[], 1);
    assert!(squared.say.is_empty(), "asked again where it was asked: {squared:?}");
}

#[tokio::test]
async fn what_squaring_with_a_place_comes_to_is_not_said_once_a_later_take_over_has_moved_the_connection() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _old, _secret) = connected(&key).await;
    let (first, mut relay) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(first) }), async {
        relay.challenges().await.expect("no take-over");
        relay.proves(Secret::new().unwrap()).await;
    });
    taken.unwrap();
    // The holder reads nothing yet: a packet, then one dial more than its
    // events hold, keep the reader telling it of the dials the first
    // take-over's place has, before squaring says anything.
    relay.packet(3, b"first").await;
    let dials = arrived(MAX_PLACE_DIALS);
    let frames = dials.chunks(PLACE_DIALS).count();
    for (n, chunk) in dials.chunks(PLACE_DIALS).enumerate() {
        relay
            .says(Wire::Control(FromRelay::Place { listening: false, dials: chunk.to_vec(), more: n + 1 < frames }))
            .await;
    }
    // Meanwhile a later take-over moves the connection.
    let (second, mut later) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(second) }), async {
        later.challenges().await.expect("no take-over");
        later.proves(Secret::new().unwrap()).await;
    });
    taken.unwrap();
    for _ in 0..=MAX_PLACE_DIALS {
        next_heard(&mut events).await.expect("the connection ended");
    }
    // What the first take-over's squaring came to isn't said on the
    // later one: the next frame there is what is asked now.
    let to = DeviceKey::generate().unwrap().public();
    let dialing = connection.dial(to);
    let heard = async {
        loop {
            match later.heard_but_pings().await {
                Wire::Control(ToRelay::HoldsSecret) => {}
                frame => return frame,
            }
        }
    };
    tokio::select! {
        frame = heard => assert!(matches!(frame, Wire::Control(ToRelay::Dial { .. })), "said on the later one: {frame:?}"),
        dialed = dialing => panic!("dialed before it was asked: {dialed:?}"),
    }
}

#[tokio::test]
async fn what_a_place_has_said_outside_a_take_over_ends_the_connection() {
    let key = DeviceKey::generate().unwrap();
    let (_connection, mut events, mut relay, _secret) = connected(&key).await;
    let dials =
        vec![PlaceDial::Arrived { dial: DialId(1), address: SocketAddr::from(([192, 0, 2, 8], 1)), open: true }];
    relay.says(Wire::Control(FromRelay::Place { listening: false, dials, more: true })).await;
    let ended =
        tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await.expect("the connection went on");
    assert_eq!(ended, None);
}

/// Take `connection` over on a connection by hand whose relay then says
/// the place has `dials`, [`PLACE_DIALS`] to a frame: the relay's end.
async fn taken_over_with(connection: &Connection, dials: &[PlaceDial]) -> RelayByHand {
    let (next, mut relay) = opened();
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(next) }), async {
        relay.challenges().await.expect("no take-over");
        relay.proves(Secret::new().unwrap()).await;
    });
    taken.unwrap();
    let frames = dials.chunks(PLACE_DIALS).count();
    for (n, chunk) in dials.chunks(PLACE_DIALS).enumerate() {
        let more = n + 1 < frames;
        relay.says(Wire::Control(FromRelay::Place { listening: false, dials: chunk.to_vec(), more })).await;
    }
    relay
}

/// Where the dials of [`arrived`] were made from.
const ARRIVED_FROM: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 8)), 1);

/// `count` dials made to the place that its holder never heard of.
fn arrived(count: usize) -> Vec<PlaceDial> {
    (0..count as u32)
        .map(|dial| PlaceDial::Arrived { dial: DialId(dial), address: ARRIVED_FROM, open: false })
        .collect()
}

#[tokio::test]
async fn a_place_with_as_many_dials_as_a_place_may_have_is_taken_over_and_each_is_told_and_accepted() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _old, _secret) = connected(&key).await;
    let mut relay = taken_over_with(&connection, &arrived(MAX_PLACE_DIALS)).await;
    for dial in 0..MAX_PLACE_DIALS as u32 {
        assert_eq!(next_heard(&mut events).await, Some(Event::Arrived { dial: DialId(dial), address: ARRIVED_FROM }));
    }
    let mut accepted = 0;
    while accepted < MAX_PLACE_DIALS {
        match relay.heard_but_pings().await {
            Wire::Control(ToRelay::Accept { dial }) => {
                assert_eq!(dial, DialId(accepted as u32));
                accepted += 1;
            }
            Wire::Control(ToRelay::HoldsSecret) => {}
            other => panic!("{other:?}"),
        }
    }
    let going_on = tokio::time::timeout(Duration::from_millis(200), next_heard(&mut events)).await;
    assert!(going_on.is_err(), "the connection ended: {going_on:?}");
}

#[tokio::test]
async fn a_place_said_to_have_one_dial_more_than_a_place_may_have_ends_the_connection() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _old, _secret) = connected(&key).await;
    let _relay = taken_over_with(&connection, &arrived(MAX_PLACE_DIALS + 1)).await;
    let ended =
        tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await.expect("the connection went on");
    assert_eq!(ended, None);
}

#[tokio::test]
async fn what_squaring_says_while_the_relay_reads_none_of_it_holds_up_nothing_the_relay_sends() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _old, _secret) = connected(&key).await;
    // The relay's end holds a few bytes it hasn't read, and reads nothing
    // of what squaring with its place says until the end.
    let (next, mut relay) = opened_holding(16, Major::One);
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(next) }), async {
        relay.challenges().await.expect("no take-over");
        relay.proves(Secret::new().unwrap()).await;
    });
    taken.unwrap();
    let dials = arrived(MAX_PLACE_DIALS);
    let frames = dials.chunks(PLACE_DIALS).count();
    for (n, chunk) in dials.chunks(PLACE_DIALS).enumerate() {
        relay
            .says(Wire::Control(FromRelay::Place { listening: false, dials: chunk.to_vec(), more: n + 1 < frames }))
            .await;
    }
    relay.packet(9, b"meanwhile").await;
    let hearing = async {
        for dial in 0..MAX_PLACE_DIALS as u32 {
            assert_eq!(
                next_heard(&mut events).await,
                Some(Event::Arrived { dial: DialId(dial), address: ARRIVED_FROM })
            );
        }
        next_heard(&mut events).await
    };
    let heard = tokio::time::timeout(Duration::from_secs(5), hearing).await.expect("the packet was held up");
    assert_eq!(heard, Some(Event::Packet { dial: DialId(9), packet: Bytes::from_static(b"meanwhile") }));
    let mut accepted = 0;
    while accepted < MAX_PLACE_DIALS {
        match relay.heard_but_pings().await {
            Wire::Control(ToRelay::Accept { .. }) => accepted += 1,
            Wire::Control(ToRelay::HoldsSecret) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn leaving_says_leaving_then_a_ping_and_is_done_once_the_relay_hangs_up() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, mut relay, _secret) = connected(&key).await;
    let started = tokio::time::Instant::now();
    let leaving = tokio::spawn({
        let connection = connection.clone();
        async move { connection.leave().await }
    });
    assert_eq!(relay.heard_but_pings().await, Wire::Control(ToRelay::Leaving));
    assert_eq!(relay.heard().await, Wire::Control(ToRelay::Ping));
    // The relay forgets the place and hangs up.
    drop(relay);
    leaving.await.unwrap();
    let waited = started.elapsed();
    assert!(waited < yori_proto::timers::get().relay_leave_wait / 4, "it left only after {waited:?}");
    assert_eq!(next_heard(&mut events).await, None, "the connection went on");
}

#[tokio::test(start_paused = true)]
async fn a_connection_whose_transport_goes_silent_once_a_take_over_started_waits_as_long_as_its_relay_keeps_the_place()
{
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _silent, _secret) = connected_keeping(&key, 45).await;
    let heard = tokio::time::Instant::now();
    // A take-over starts and is given up; the relay says nothing more,
    // its transport connection open.
    let never = connection.take_over_on(std::future::pending());
    assert!(tokio::time::timeout(Duration::from_millis(1), never).await.is_err());
    let ended = tokio::time::timeout(Duration::from_secs(60), next_heard(&mut events)).await;
    assert_eq!(ended.expect("the connection was never given up"), None);
    let waited = heard.elapsed();
    let told = format!("given up {waited:?} after the relay, keeping a place 45 s, was last heard");
    assert!(waited >= Duration::from_secs(45) && waited < Duration::from_secs(46), "{told}");
}

#[tokio::test]
async fn leaving_waits_for_a_take_over_under_way_says_it_on_the_new_transport_and_none_starts_after() {
    let key = DeviceKey::generate().unwrap();
    let (connection, _events, _old, _secret) = connected(&key).await;
    let (next, mut relay) = opened();
    let (open_now, opens) = tokio::sync::oneshot::channel::<()>();
    let taking = tokio::spawn({
        let connection = connection.clone();
        async move {
            connection
                .take_over_on(
                    async move { opens.await.map(|()| next).map_err(|e| Why::Failed(Words::new(e.to_string()))) },
                )
                .await
        }
    });
    while connection.shared.taking_over.try_lock().is_ok() {
        tokio::task::yield_now().await;
    }
    let leaving = tokio::spawn({
        let connection = connection.clone();
        async move { connection.leave().await }
    });

    // The take-over goes on, and is taken; then `Leaving` goes on its
    // transport connection, the one that holds the place now.
    open_now.send(()).unwrap();
    relay.challenges().await.expect("no take-over");
    relay.proves(Secret::new().unwrap()).await;
    relay.says(Wire::Control(FromRelay::Place { listening: false, dials: Vec::new(), more: false })).await;
    assert_eq!(relay.heard().await, Wire::Control(ToRelay::HoldsSecret));
    assert_eq!(relay.heard_but_pings().await, Wire::Control(ToRelay::Leaving));
    drop(relay);
    tokio::time::timeout(Duration::from_secs(10), leaving).await.expect("it waited on").unwrap();
    assert_eq!(taking.await.unwrap(), Ok(()));
    // None starts after.
    let after = connection.take_over_on(async { Ok(opened().0) }).await;
    assert_eq!(after, Err(NotTakenOver::Gone));
}

#[tokio::test(start_paused = true)]
async fn leaving_a_relay_that_never_hangs_up_is_done_after_the_leave_wait() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, mut relay, _secret) = connected(&key).await;
    let started = tokio::time::Instant::now();
    let leaving = tokio::spawn({
        let connection = connection.clone();
        async move { connection.leave().await }
    });
    assert_eq!(relay.heard_but_pings().await, Wire::Control(ToRelay::Leaving));
    // The relay reads it, and says nothing.
    let most = yori_proto::timers::get().relay_leave_wait;
    tokio::time::timeout(most + Duration::from_secs(1), leaving).await.expect("it waited on").unwrap();
    let waited = started.elapsed();
    assert!(waited >= most && waited < most + Duration::from_secs(1), "it left after {waited:?}");
    assert_eq!(next_heard(&mut events).await, None, "the connection went on");
}

#[tokio::test]
async fn leaving_while_no_transport_connection_holds_the_place_ends_the_connection_at_once_saying_nothing() {
    let key = DeviceKey::generate().unwrap();
    let (connection, events, relay, _secret) = connected(&key).await;
    // A take-over is given up, and the transport connection ends: the
    // connection waits for the next take-over, holding the place nowhere.
    let never = connection.take_over_on(std::future::pending());
    assert!(tokio::time::timeout(Duration::from_millis(50), never).await.is_err());
    let RelayByHand { mut read, mut write, major } = relay;
    tokio::io::AsyncWriteExt::shutdown(write.get_mut()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), connection.leave()).await.expect("it waited on");

    // Everything it said, up to its end: no `Leaving` among it.
    drop((connection, events));
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(10), read.next()).await.expect("never ended") {
        let Ok(frame) = frame else { break };
        let said = heard_in(&frame, major);
        assert_ne!(said, Wire::Control(ToRelay::Leaving), "it said leaving on a transport connection that is over");
    }
}

#[tokio::test(start_paused = true)]
async fn leaving_a_connection_whose_events_nobody_reads_is_done_within_the_leave_wait() {
    let key = DeviceKey::generate().unwrap();
    let (connection, _unread, mut relay, _secret) = connected(&key).await;
    // More dials arrive than its holder's queue keeps, none of them read:
    // its reader waits to hand on the next.
    let address = SocketAddr::from(([192, 0, 2, 9], 4000));
    for dial in 0..=super::EVENTS as u32 {
        relay.says(Wire::Control(FromRelay::Arrived { dial: DialId(dial), address })).await;
    }
    // Each handed on is accepted: once all the queue keeps are, the
    // reader waits on the next.
    for dial in 0..super::EVENTS as u32 {
        assert_eq!(relay.heard_but_pings().await, Wire::Control(ToRelay::Accept { dial: DialId(dial) }));
    }
    let started = tokio::time::Instant::now();
    let most = yori_proto::timers::get().relay_leave_wait;
    tokio::time::timeout(most + Duration::from_secs(1), connection.leave()).await.expect("it waited on");
    assert!(started.elapsed() <= most, "it left after {:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn an_idle_connection_whose_relay_stops_answering_is_told_so_once_within_thirteen_seconds() {
    let key = DeviceKey::generate().unwrap();
    let (_connection, mut events, mut relay, _secret) = connected(&key).await;
    // The relay answers the first ping, then nothing more.
    assert_eq!(relay.heard().await, Wire::Control(ToRelay::Ping));
    relay.says(Wire::Control(FromRelay::Pong { address: SocketAddr::from(([192, 0, 2, 7], 4000)) })).await;
    let silent_from = tokio::time::Instant::now();
    let told = tokio::time::timeout(Duration::from_secs(14), events.next()).await.expect("never told");
    assert_eq!(told, Some(Event::Unanswered));
    let waited = silent_from.elapsed();
    assert!(waited <= Duration::from_secs(13), "told {waited:?} after the relay went silent");
    let again = tokio::time::timeout(Duration::from_secs(15), events.next()).await;
    assert!(again.is_err(), "told twice with nothing heard between: {again:?}");
}

#[tokio::test(start_paused = true)]
async fn a_ping_left_unanswered_while_a_take_over_is_under_way_says_nothing_and_gives_up_nothing() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, _old, _secret) = connected(&key).await;
    // A local move: the old transport's socket closed under its ping, and
    // a take-over runs that is slow to open.
    let (open_now, opens) = tokio::sync::oneshot::channel::<()>();
    let (next, mut relay) = opened();
    let taking = tokio::spawn({
        let connection = connection.clone();
        async move {
            connection
                .take_over_on(
                    async move { opens.await.map(|()| next).map_err(|e| Why::Failed(Words::new(e.to_string()))) },
                )
                .await
        }
    });
    while !connection.shared.taking_over() {
        tokio::task::yield_now().await;
    }
    let heard = tokio::time::timeout(Duration::from_secs(25), events.next()).await;
    assert!(heard.is_err(), "told {heard:?} while the take-over was under way");
    assert!(!taking.is_finished(), "the take-over was given up");
    open_now.send(()).unwrap();
    relay.challenges().await.expect("no take-over");
    relay.proves(Secret::new().unwrap()).await;
    assert_eq!(taking.await.unwrap(), Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_take_over_gives_up_when_the_relay_gives_the_place_up_whatever_its_own_waits() {
    let key = DeviceKey::generate().unwrap();
    let (connection, _events, _silent, _secret) = connected_keeping(&key, 30).await;
    let kept_until = connection.kept_until();
    // A second before the deadline an attempt starts whose connection
    // never opens: it is given up at the deadline.
    tokio::time::sleep_until(kept_until - Duration::from_secs(1)).await;
    let taken = connection.take_over_on(std::future::pending()).await;
    assert!(matches!(taken, Err(NotTakenOver::Unreached(_))), "{taken:?}");
    assert_eq!(tokio::time::Instant::now(), kept_until);
}
