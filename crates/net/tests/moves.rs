//! A move that is held up, given up or cut short: the connection goes on where
//! it was and loses nothing; a key with every place taken still moves; what a
//! move leaves is closed by the end that accepted it; and only a connection
//! of the same key, which its daemon let go direct, is carried on.

use crate::direct_pair::{Pair, Takes};
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, until};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{
    ALPN, ALPN_MAJORS, ALPN_MOVABLE, ALPN_MOVABLE_1, ALPN_MOVE, ALPN_MOVE_1, ALPN_PAIR, Alpn, Dialer, Ended, Hearing,
    PER_KEY, Timers, Via, handshake_time,
};
use yori_proto::major::Major;

#[tokio::test]
async fn a_key_with_every_place_taken_still_moves() {
    let mut pair = Pair::new(|front| vec![front], ALPN).await;
    let _others = pair.more_connections(PER_KEY - 1).await;
    pair.arrived.go_direct();
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.carries(b"moved with every place its key has taken").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

/// A move arrives at the pair's listener, and is over without taking
/// the connection's place: the dialer gave it up.
async fn a_move_arrives_and_is_given_up(pair: &mut Pair) {
    let mut settled = pair.moves.settled.subscribe();
    let over = tokio::time::timeout(handshake_time() * 3, settled.wait_for(|settled| !settled.is_empty())).await;
    let first = over.expect("no move was tried, or it never ended").unwrap().first().copied();
    assert_eq!(first, Some(false), "it took the place");
    assert!(pair.both(Via::Relayed));
}

#[tokio::test]
async fn a_daemon_slow_to_let_a_move_in_leaves_the_connection_where_it_was() {
    yori_proto::timers::use_short();
    let slow = Takes::After(handshake_time() + Duration::from_millis(500));
    let mut pair = Pair::admitted_taking(|front| vec![front], slow).await;
    // A move starts as soon as the path answers; nothing answers it in a
    // handshake's time, and it is given up.
    a_move_arrives_and_is_given_up(&mut pair).await;
    pair.carries(b"still through the relay").await;
    assert!(pair.both(Via::Relayed));
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_move_to_a_direct_path_is_said_at_the_end_that_dialed_while_it_is_under_way_and_not_after() {
    // The listener's daemon lets the move in a while after it arrives:
    // meanwhile the dialer says it moves to direct, still through the
    // relay; once moved it says direct, and moving no longer. The end
    // that accepted never says it moves: it doesn't begin moves.
    let slow = Takes::After(Duration::from_secs(2));
    let pair = Pair::admitted_taking(|front| vec![front], slow).await;
    let moving = || pair.dialed.path().moving_to_direct();
    until("the dialer says it moves to direct", moving).await;
    assert_eq!(pair.dialed.via(), Via::Relayed, "it goes through the relay until it has moved");
    assert!(pair.dialed.path().direct_at().is_none());
    assert!(!pair.arrived.path().moving_to_direct());
    until("both ends go direct", || pair.both(Via::Direct)).await;
    assert!(!moving(), "direct, it moves no longer");
    assert!(pair.dialed.path().direct_at().is_some(), "where its packets go now");
}

#[tokio::test]
async fn a_move_given_up_is_no_longer_said() {
    yori_proto::timers::use_short();
    let slow = Takes::After(handshake_time() + Duration::from_millis(500));
    let mut pair = Pair::admitted_taking(|front| vec![front], slow).await;
    until("the dialer says it moves to direct", || pair.dialed.path().moving_to_direct()).await;
    a_move_arrives_and_is_given_up(&mut pair).await;
    // The path is still there, so another move may begin at once: cut it,
    // and the one under way, if any, is given up too and no other begins.
    pair.network.cut();
    until("it says it moves no longer", || !pair.dialed.path().moving_to_direct()).await;
    assert!(pair.both(Via::Relayed));
}

#[tokio::test]
async fn a_move_its_daemon_refuses_leaves_the_connection_where_it_was_to_move_again() {
    // Only "no such session" ends a connection for a move turned away:
    // its daemon refusing the move (code 1) leaves it where it was, and
    // the next path found moves it again.
    let mut pair = Pair::admitted_taking(|front| vec![front], Takes::Refusing).await;
    a_move_arrives_and_is_given_up(&mut pair).await;
    let mut tried = pair.moves.tried.subscribe();
    let again = tokio::time::timeout(Duration::from_secs(20), tried.wait_for(|tried| *tried >= 2)).await;
    again.expect("never moved again: the refusal ended it").unwrap();
    pair.carries(b"still through the relay").await;
    assert!(pair.both(Via::Relayed));
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_move_answered_after_the_dialer_gave_it_up_leaves_the_connection_where_it_was() {
    // The listener answers just before the dialer gives up, on a path
    // slow enough that the answer comes after: the listener must not take
    // the move for done until the dialer says it carries on there.
    yori_proto::timers::use_short();
    let late = Takes::After(handshake_time().saturating_sub(Duration::from_millis(200)));
    let mut pair = Pair::admitted_taking(|front| vec![front], late).await;
    pair.network.delays(Duration::from_millis(200));
    a_move_arrives_and_is_given_up(&mut pair).await;
    pair.carries(b"still through the relay").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_move_whose_new_path_dies_before_it_is_finished_goes_on_through_the_relay() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    pair.network.delays(Duration::from_millis(200));
    let (mut send, mut recv) = pair.stream();
    send.write_all(b"before ").await.unwrap();
    // The dialer has heard the answer and carries on on the new path; its
    // word that it does is on its way there, and is lost with it.
    until("the dialer carries on on the direct path", || pair.dialed.via() == Via::Direct).await;
    pair.network.cut();
    assert_eq!(pair.arrived.via(), Via::Relayed, "the listener never heard it");
    send.write_all(b"during ").await.unwrap();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    send.write_all(b"after").await.unwrap();
    let mut got = vec![0u8; "before during after".len()];
    tokio::time::timeout(Duration::from_secs(10), recv.read_exact(&mut got)).await.unwrap().unwrap();
    assert_eq!(got, b"before during after");
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn what_a_move_leaves_is_closed_by_the_end_that_accepted_it() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    // The end that dialed keeps the old connection open; the other end
    // closes it as it switches away from it.
    until("the old connection is closed", || pair.dialed.underlying_open() == 1).await;
    // And once it is, the end that dialed lets go of it, and of the
    // socket and the source it held.
    until("the old connection is let go of", || pair.dialed.underlying_held() == 1).await;
    pair.carries(b"one connection at a time").await;
}

#[tokio::test]
async fn a_connection_gone_direct_goes_back_through_its_relay_after_the_relay_restarted() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let (mut send, mut recv) = pair.stream();
    send.write_all(b"before ").await.unwrap();
    // The dialer's connection to the relay is lost with it: going back
    // takes the place there is there now.
    pair.relay_restarts().await;
    send.write_all(b"while ").await.unwrap();
    pair.network.cut();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    send.write_all(b"after").await.unwrap();
    let mut got = vec![0u8; "before while after".len()];
    tokio::time::timeout(Duration::from_secs(10), recv.read_exact(&mut got)).await.unwrap().unwrap();
    assert_eq!(got, b"before while after");
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_hearing_made_before_a_move_hears_what_carries_the_connection_now_through_an_outage() {
    let mut pair = Pair::new(|front| vec![front], ALPN).await;
    let mut hearing = Hearing::new(pair.dialed.path());
    // It answers on another path: look again.
    let told = hearing.heard_again();
    pair.arrived.go_direct();
    tokio::time::timeout(Duration::from_secs(10), told).await.expect("never told it answers on the direct path");
    until("both ends go direct", || pair.both(Via::Direct)).await;
    // The direct path goes: what is written into the outage comes once
    // the connection is back through the relay, and it is heard there.
    let (mut send, mut recv) = pair.stream();
    let told = hearing.heard_again();
    pair.network.cut();
    send.write_all(b"into the outage").await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), told).await.expect("never told it answers through the relay");
    let mut got = vec![0u8; "into the outage".len()];
    tokio::time::timeout(Duration::from_secs(2), recv.read_exact(&mut got)).await.unwrap().unwrap();
    assert!(!hearing.not_answering(), "heard nothing for {:?}", hearing.silent_for());
}

#[tokio::test]
async fn a_dialer_heard_from_a_new_address_goes_on_on_a_new_connection_never_carried_there_by_quinn() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let first = pair.arrived.carried_by();
    let was_at = first.remote();
    // The dialer's packets come from a new address, as when its network
    // changes: nothing of the connection is taken from there as itself.
    pair.network.rebinds();
    let moved = async {
        loop {
            assert_eq!(first.remote(), was_at, "quinn carried it to another address");
            let now = pair.arrived.carried_by();
            if pair.dialed.via() == Via::Direct && !now.is(&first) && now.remote() != was_at {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), moved).await.expect("never on a new connection from there");
    pair.carries(b"from where it is now").await;
}

/// An address a dialer on loopback gains, as a test lists it: its IPv6
/// loopback, which leaves its IPv4 routes as they were.
const GAINED: std::net::SocketAddr = std::net::SocketAddr::new(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 0);

#[tokio::test]
async fn a_dialer_whose_own_addresses_change_keeps_its_direct_path_while_it_works() {
    yori_proto::timers::use_short();
    let mut pair = Pair::dialer_telling(|front| vec![front], Takes::AtOnce).await;
    pair.arrived.go_direct();
    until("both ends go direct", || pair.both(Via::Direct)).await;
    // Its addresses change, as when it gains one: a socket of its own is
    // bound there and told (port 0: nobody pings it), and the path it has
    // goes on carrying, its keepalives on it, past the time a path unanswered
    // counts as quiet.
    pair.dialer_told.as_ref().unwrap().are(&[GAINED]);
    stays_direct(&mut pair).await;
}

#[tokio::test]
async fn a_dialer_whose_addresses_change_while_a_move_is_under_way_finishes_that_move_and_stays_direct() {
    yori_proto::timers::use_short();
    let slow = Takes::After(handshake_time() / 3);
    let mut pair = Pair::dialer_telling(|front| vec![front], slow).await;
    pair.arrived.go_direct();
    // The move to the direct path is under way, its daemon slow to let it
    // in, when the addresses change.
    let mut tried = pair.moves.tried.subscribe();
    tokio::time::timeout(Duration::from_secs(10), tried.wait_for(|tried| *tried == 1)).await.unwrap().unwrap();
    assert!(pair.moves.settled.borrow().is_empty(), "the move was over before the addresses changed");
    pair.dialer_told.as_ref().unwrap().are(&[GAINED]);
    until("both ends go direct", || pair.both(Via::Direct)).await;
    assert_eq!(*pair.moves.settled.borrow(), [true], "the move under way took its place");
    assert_eq!(*pair.moves.majors.borrow(), [Major::One], "two of this build move in major 1");
    stays_direct(&mut pair).await;
    assert_eq!(*pair.moves.tried.borrow(), 1, "moved again");
}

/// The pair stays direct on the path it is on for twice the quiet time,
/// and carries.
async fn stays_direct(pair: &mut Pair) {
    let path = pair.arrived.carried_by();
    let until = tokio::time::Instant::now() + yori_proto::timers::get().direct_quiet * 2;
    while tokio::time::Instant::now() < until {
        assert!(pair.both(Via::Direct) && pair.arrived.carried_by().is(&path), "left the path that works");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    pair.carries(b"on the path it had").await;
}

/// A connection on `yori-move/1` to the pair's listener through its
/// relay, where anyone may dial it, with `dialer`'s key.
async fn a_move_from(dialer: &Dialer, pair: &Pair) -> yori_net::quic::Connection {
    a_move_on(ALPN_MOVE_1, dialer, pair).await
}

/// A connection on `alpn` alone, `yori-move` or `yori-move/1`, as
/// [`a_move_from`].
async fn a_move_on(alpn: &[u8], dialer: &Dialer, pair: &Pair) -> yori_net::quic::Connection {
    let relay = std::sync::Arc::new(pair.relay.at());
    let through = yori_net::quic::Through { relay, key: pair.studio };
    dialer.dial_through("studio", &[], &through, alpn).await.unwrap()
}

#[tokio::test]
async fn a_connection_of_another_key_carries_on_none() {
    let mut pair = Pair::admitted(|_| Vec::new()).await;
    let ticket = pair.dialed.move_ticket().unwrap();
    let stranger = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let refused = a_move_from(&stranger, &pair).await.tries_to_carry_on(ticket).await.unwrap_err();
    assert_eq!(refused, Ended::NoSuchSession.to_string());
    pair.carries(b"untouched").await;
}

#[tokio::test]
async fn a_connection_its_daemon_never_let_go_direct_is_carried_on_by_none() {
    let mut pair = Pair::new(|_| Vec::new(), ALPN).await;
    let ticket = pair.dialed.move_ticket().unwrap();
    let refused = a_move_from(&pair.dialer, &pair).await.tries_to_carry_on(ticket).await.unwrap_err();
    assert_eq!(refused, Ended::NoSuchSession.to_string());
    pair.carries(b"untouched").await;
}

#[tokio::test]
async fn a_stream_that_carries_what_none_does_ends_its_connection() {
    // A move taken in either major: its handshake, then what no frame is.
    for (alpn, major) in [(ALPN_MOVE, Major::Legacy), (ALPN_MOVE_1, Major::One)] {
        let pair = Pair::admitted(|_| Vec::new()).await;
        let ticket = pair.dialed.move_ticket().unwrap();
        let not_a_frame = [0, 0, 0, 2, 0xff, 0xff];
        let moved = a_move_on(alpn, &pair.dialer, &pair).await;
        assert_eq!(moved.alpn(), Alpn::Move(major));
        let _ = tokio::time::timeout(Duration::from_secs(5), moved.carries_on_saying(ticket, &not_a_frame)).await;
        let ended = tokio::time::timeout(Duration::from_secs(5), pair.arrived.closed()).await.expect("it never ended");
        assert!(ended.to_string().contains("its stream broke"), "{major:?}: {ended}");
        // The other end is told why.
        let told = tokio::time::timeout(Duration::from_secs(5), moved.closed()).await.expect("never told");
        assert!(told.to_string().contains("its stream broke: "), "{major:?}: {told}");
    }
}

/// A process of the dialer's: one thread, driven only while it waits,
/// so once it has closed its connection and returned, nothing it would
/// still send goes out, as when a process exits.
struct Process {
    handle: tokio::runtime::Handle,
    exit: tokio::sync::oneshot::Sender<yori_net::quic::Closer>,
    thread: std::thread::JoinHandle<()>,
}

impl Process {
    fn start() -> Process {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let handle = runtime.handle().clone();
        let (exit, exiting) = tokio::sync::oneshot::channel::<yori_net::quic::Closer>();
        let thread = std::thread::spawn(move || {
            let Ok(closer) = runtime.block_on(exiting) else { return };
            runtime.block_on(closer.close(Duration::from_secs(3)));
        });
        Process { handle, exit, thread }
    }

    /// Close with `closer` and exit.
    async fn closes_and_exits(self, closer: yori_net::quic::Closer) {
        let _ = self.exit.send(closer);
        tokio::task::spawn_blocking(move || self.thread.join().unwrap()).await.unwrap();
    }
}

/// A pair whose dialing side runs in a process of its own, set up by
/// `ready`, which closes its connection and exits: the other end is
/// told within a round trip or two, not at its idle timeout.
async fn a_close_is_heard_before_the_process_exits(alpn: &[u8], ready: impl AsyncFnOnce(&Pair)) {
    let process = Process::start();
    let pair = Pair::dialing_on(|front| vec![front], alpn, process.handle.clone()).await;
    ready(&pair).await;
    process.closes_and_exits(pair.dialed.closer()).await;
    let ended = tokio::time::timeout(Duration::from_secs(1), pair.arrived.closed()).await;
    assert!(ended.is_ok(), "the other end wasn't told");
}

#[tokio::test]
async fn a_connection_through_the_relay_is_closed_before_its_process_exits() {
    a_close_is_heard_before_the_process_exits(ALPN, async |_| {}).await;
}

#[tokio::test]
async fn a_connection_that_moved_is_closed_before_its_process_exits() {
    let gone_direct = async |pair: &Pair| {
        pair.arrived.go_direct();
        until("both ends go direct", || pair.both(Via::Direct)).await;
    };
    a_close_is_heard_before_the_process_exits(ALPN, gone_direct).await;
}

#[tokio::test]
async fn a_pairing_through_the_relay_is_closed_before_its_process_exits() {
    a_close_is_heard_before_the_process_exits(yori_net::quic::ALPN_PAIR, async |_| {}).await;
}

#[tokio::test]
async fn only_a_connection_that_moves_takes_datagrams() {
    let pair = Pair::admitted(|front| vec![front]).await;
    assert!(pair.dialed.takes_datagrams(), "through the relay");
    assert!(pair.arrived.takes_datagrams(), "relayed client takes datagrams");
    until("both ends go direct", || pair.both(Via::Direct)).await;
    assert!(pair.dialed.takes_datagrams(), "straight, as one that moved");
    assert!(pair.arrived.takes_datagrams(), "moved client takes datagrams");
    // The server advertises datagrams on direct paths for `yori-mic/1` before
    // ALPN negotiation, while a non-moving direct client advertises none.
    let key = DeviceKey::generate().unwrap();
    let pubkey = key.public();
    let mut listener = yori_net::quic::Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &key,
        Timers::default(),
        std::sync::Arc::new(|_| {}),
        None,
    )
    .unwrap();
    let at = [listener.local_addr().to_string()];
    let (dialed_direct, arrived_direct) =
        tokio::join!(pair.dialer.dial("studio", &at, yori_net::tls::Expect::Key(pubkey), ALPN), listener.accept());
    let (dialed_direct, arrived_direct) = (dialed_direct.unwrap(), arrived_direct.unwrap());
    assert!(dialed_direct.takes_datagrams(), "listener takes datagrams for yori-mic/1");
    assert!(!arrived_direct.takes_datagrams(), "direct non-moving client takes none");
}

#[tokio::test]
async fn a_stranger_s_move_is_refused_at_once_never_holding_a_place_of_moves() {
    let pair = Pair::admitted(|_| Vec::new()).await;
    let stranger = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let moving = a_move_from(&stranger, &pair).await;
    // It says nothing: refused as soon as it is in, not once it has had
    // its handshake's time to say what it carries on.
    let refused = tokio::time::timeout(handshake_time() / 2, moving.closed()).await.expect("held a place");
    assert_eq!(refused, Ended::NoSuchSession, "no such session, whatever the key");
}

#[tokio::test]
async fn a_move_straight_from_where_no_ping_came_is_turned_away_for_now() {
    let pair = Pair::admitted(|_| Vec::new()).await;
    let ticket = pair.dialed.move_ticket().unwrap();
    // The same key, its connection let go direct, but dialed straight
    // from a socket no ping of the connection came from.
    let at = [pair.listening.to_string()];
    let straight = pair.dialer.dial("studio", &at, yori_net::tls::Expect::Key(pair.studio), ALPN_MOVE).await.unwrap();
    let refused = straight.tries_to_carry_on(ticket).await.unwrap_err();
    assert_eq!(refused, "it came from nowhere a connection that may move here was found at");
    // Turned away for now, as a straight dial that comes after its path's
    // pong was let go is: a later move may carry it on.
    let closed = straight.closed().await;
    assert!(matches!(closed, Ended::Busy(_)), "{closed:?}");
}

#[tokio::test]
async fn a_session_of_major_1_goes_direct_and_moves_in_major_1_carrying_its_bytes() {
    let mut pair = Pair::new(|front| vec![front], ALPN_MOVABLE_1).await;
    assert_eq!((pair.dialed.major(), pair.arrived.major()), (Some(Major::One), Some(Major::One)));
    pair.arrived.go_direct();
    until("both ends go direct", || pair.both(Via::Direct)).await;
    assert_eq!(*pair.moves.majors.borrow(), [Major::One], "moved in another major");
    pair.carries(b"moved in major 1").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_session_with_a_listener_of_0_1_1_goes_direct_and_moves_in_legacy_carrying_its_bytes() {
    let mut pair = Pair::listing(|front| vec![front], ALPN, &LISTED_BY_0_1_1).await;
    assert_eq!((pair.dialed.major(), pair.arrived.major()), (Some(Major::Legacy), Some(Major::Legacy)));
    pair.arrived.go_direct();
    until("both ends go direct", || pair.both(Via::Direct)).await;
    assert_eq!(*pair.moves.majors.borrow(), [Major::Legacy], "moved in another major");
    pair.carries(b"moved in legacy, as 0.1.1 does").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_move_that_shares_no_major_with_its_listener_leaves_the_session_on_its_old_path() {
    // A later release's listener: it moves in major 2 alone.
    const LISTED_BY_A_LATER_RELEASE: [&[u8]; 4] = [ALPN_MOVABLE, ALPN, b"yori-move/2", ALPN_MAJORS];
    let mut pair = Pair::listing(|front| vec![front], ALPN, &LISTED_BY_A_LATER_RELEASE).await;
    let mut moving = pair.dialed.path().moving_changes().expect("a connection that moves");
    pair.arrived.go_direct();
    // Such a move is said for a handshake's time on loopback, a few
    // milliseconds: told of, as a poll could miss it.
    let said = tokio::time::timeout(WAIT, moving.changed()).await;
    assert!(said.is_ok_and(|told| told.is_ok()), "the dialer says it moves to direct: not within {} s", WAIT.as_secs());
    until("it says it moves no longer", || !pair.dialed.path().moving_to_direct()).await;
    pair.carries(b"still through the relay").await;
    assert!(pair.both(Via::Relayed));
    assert_eq!(*pair.moves.tried.borrow(), 0, "a move took no major");
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

/// The names 0.1.1 listens on: no major among them.
const LISTED_BY_0_1_1: [&[u8]; 4] = [ALPN_MOVABLE, ALPN, ALPN_PAIR, ALPN_MOVE];
