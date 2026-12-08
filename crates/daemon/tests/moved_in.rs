//! A connection moving to another path: a move of a key with no connection here
//! that the daemon let go direct (a key it doesn't trust, or no longer trusts,
//! whose connections it closed) is answered "no such session" as soon as
//! it is in (close code 5), before
//! the daemon or the move hears anything of it, whatever connection it
//! says it carries on. The daemon still lets every move in by its key as a
//! fresh dial is, should a key's trust end while a move is on its way.

use crate::home_relay::{listened_for, machine_at, opens_a_window_for_anywhere, relay, written};
use crate::pairing::{Local, WAIT};
use std::sync::Arc;
use yori_net::quic::{ALPN, ALPN_MOVE, Connection, Dialer, Through, Ticket, Timers};
use yori_proto::{ClientMsg, ServerMsg};
use yori_relay_client::RelayAt;
use yori_relay_protocol::handshake::check::Check;
use yori_test_relay::TestRelay;

/// Dial `studio` through `relay` on `alpn` with `key`.
async fn dial(relay: &TestRelay, studio: [u8; 32], key: &yori_net::DeviceKey, alpn: &[u8]) -> Connection {
    let at = RelayAt {
        host: "127.0.0.1".into(),
        port: relay.udp_addr().port(),
        check: Check::Pinned(relay.pin()),
        udp_patience: WAIT,
    };
    let through = Through { relay: Arc::new(at), key: yori_net::PublicKey::from_bytes(studio).unwrap() };
    Dialer::new(key.clone(), Timers::default()).dial_through("studio", &[], &through, alpn).await.unwrap()
}

/// What `key` is told moving into the connection `ticket` names.
async fn refused_moving(relay: &TestRelay, studio: [u8; 32], key: &yori_net::DeviceKey, ticket: Ticket) -> String {
    let conn = dial(relay, studio, key, ALPN_MOVE).await;
    tokio::time::timeout(WAIT, conn.tries_to_carry_on(ticket)).await.expect("never answered").unwrap_err()
}

#[tokio::test]
async fn a_move_of_a_key_with_nothing_let_go_direct_here_is_refused_at_once() {
    let relay = relay().await;
    let studio = machine_at(&written(&relay)).await;
    let mut s = Local::new(&studio).await;
    opens_a_window_for_anywhere(&mut s).await;
    listened_for(&relay, 1).await;
    let studio_key = s.key().await.key;
    let laptop = yori_net::DeviceKey::generate().unwrap();
    let trusted = s.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
    let laptops = dial(&relay, studio_key, &laptop, ALPN).await;
    let ticket = laptops.move_ticket().unwrap();

    // A key studio doesn't trust, saying it carries on the laptop's.
    let stranger = yori_net::DeviceKey::generate().unwrap();
    assert_eq!(refused_moving(&relay, studio_key, &stranger, ticket).await, nothing_here());

    // The laptop's own, once studio no longer trusts it.
    let untrusted = s.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    assert!(matches!(untrusted.1, ServerMsg::Untrusted { .. }), "{untrusted:?}");
    tokio::time::timeout(WAIT, laptops.closed()).await.expect("its connection was never closed");
    assert_eq!(refused_moving(&relay, studio_key, &laptop, ticket).await, nothing_here());
    // Dialing afresh, it is told why.
    let afresh = dial(&relay, studio_key, &laptop, ALPN).await;
    let told = tokio::time::timeout(WAIT, afresh.closed()).await.expect("never refused").to_string();
    assert!(told.starts_with("this machine doesn't trust your key"), "{told}");
}

/// What a move of a key with nothing here let go direct is told: no such
/// session, whatever its key (close code 5); the
/// fresh dial that follows is what tells a key it isn't trusted.
fn nothing_here() -> String {
    yori_net::quic::Ended::NoSuchSession.to_string()
}
