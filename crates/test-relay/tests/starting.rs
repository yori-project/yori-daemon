//! Starting, reading and stopping the relay program for a test: a start
//! whose port is taken is tried again until it is free, a relay stopped
//! and started again is where it was with what it showed, and a test that
//! drops its runtime still reads its relay's log and counts.

use std::net::SocketAddr;
use std::time::Duration;
use yori_test_relay::{Options, TestRelay, Timer};

#[tokio::test]
async fn it_listens_where_it_says_and_answers_its_counts() {
    let relay = TestRelay::start().await;
    assert_eq!(relay.udp_addr(), relay.tcp_addr(), "one port for both");
    assert!(relay.udp_addr().ip().is_loopback());
    assert_eq!(relay.pin(), relay.certificates.shown.pin, "it shows the test's certificate");
    let counts = relay.counts().await;
    assert_eq!((counts.connections, counts.packets), (0, 0));
    assert!(relay.logged().iter().any(|line| line.starts_with("yori-relay: YORI_RELAY_TEST_STARTED is set")));
}

#[tokio::test]
async fn timers_limits_and_tcp_elsewhere_are_passed_to_it() {
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let options = Options {
        tcp_at: Some(tcp),
        limits: Some("[key]\nconnections = 3\n".to_string()),
        timers: vec![(Timer::SilentFor, Duration::from_millis(500)), (Timer::PlaceGrace, Duration::from_millis(300))],
        ..Options::default()
    };
    let relay = TestRelay::with(options).await;
    assert_eq!(relay.tcp_addr(), tcp);
    assert_ne!(relay.udp_addr(), tcp);
    let said = relay.logged().join("\n");
    assert!(said.contains("YORI_RELAY_TEST_TIMERS silent_for=500ms place_grace=300ms"), "{said}");
    assert!(!said.contains("can't be used"), "its limits file was refused: {said}");
}

#[tokio::test]
async fn a_start_whose_port_is_taken_is_tried_again_until_it_is_free() {
    let mut first = TestRelay::start().await;
    let address = first.udp_addr();
    let second = tokio::spawn(TestRelay::with(Options { listen: Some(address), ..Options::default() }));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!second.is_finished(), "it started on a port another relay holds");
    first.stop().await;
    let second = second.await.unwrap();
    assert_eq!(second.udp_addr(), address);
}

#[tokio::test]
async fn a_relay_started_again_is_where_it_was_showing_what_it_showed_with_counts_anew() {
    let mut relay = TestRelay::start().await;
    let (address, pin): (SocketAddr, _) = (relay.udp_addr(), relay.pin());
    relay.stop().await;
    assert_eq!(relay.logged().last().unwrap(), "yori-relay: stopped: every connection was told");
    relay.start_again().await;
    assert_eq!((relay.udp_addr(), relay.pin()), (address, pin));
    assert_eq!(relay.counts().await.connections, 0);
}

#[test]
fn a_test_that_drops_its_runtime_still_reads_its_relays_log_and_counts() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut relay = runtime.block_on(TestRelay::start());
    drop(runtime);
    assert_eq!(relay.counts_blocking().connections, 0);
    // It says more after the runtime is gone, which is still read: its stop.
    relay.stop_blocking();
    assert_eq!(relay.logged().last().unwrap(), "yori-relay: stopped: every connection was told");
    // And a relay started with no runtime at all.
    let mut again = TestRelay::start_blocking();
    assert_eq!(again.counts_blocking().dials, 0);
    again.stop_blocking();
}
