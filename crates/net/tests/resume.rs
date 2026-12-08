//! Resuming a session whose way through the relay ended: the end
//! that dialed moves it through a fresh dial of its place by the move layer's
//! `Resume`, nothing typed lost or doubled, until the other end would have
//! idled it out; a refusal that says the session can't be carried on ends it at
//! once.

use crate::direct_pair::Pair;
use crate::relay_support::{WAIT, until, until_within};
use crate::typing::Typing;
use yori_net::quic::{Ended, Via};

#[tokio::test]
async fn a_relayed_session_resumes_through_the_relay_restarting_losing_and_doubling_nothing() {
    let mut pair = Pair::admitted(|_| Vec::new()).await;
    let (send, recv) = pair.stream();
    let typing = Typing::start(send, recv);
    typing.reads_past(typing.written() + 10).await;
    // Both ends come back to the relay soon, a session waiting at each.
    pair.relay_restarts().await;
    typing.reads_past(typing.written() + 10).await;
    assert_eq!(pair.dialed.via(), Via::Relayed);
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_session_that_resumed_then_went_direct_moves_back_to_the_relay_when_that_path_is_cut() {
    // Each underlying connection a resume was begun for is let go of once
    // the session moved on; a later one, made where it was in memory, is
    // still another: its path dying moves the session back to the relay,
    // nothing typed lost.
    let mut pair = Pair::admitted(|_| Vec::new()).await;
    let (send, recv) = pair.stream();
    let typing = Typing::start(send, recv);
    typing.reads_past(typing.written() + 10).await;
    // The one a resume left goes when its idle time is out: its dial ended.
    let idles_out = yori_proto::timers::get().idle_timeout + WAIT;
    for _ in 0..3 {
        pair.relay_restarts().await;
        typing.reads_past(typing.written() + 10).await;
        until_within("the connection the resume left is let go of", idles_out, || pair.dialed.underlying_held() == 1)
            .await;
    }
    pair.told.are(&[pair.network.front]);
    until("both ends go direct", || pair.both(Via::Direct)).await;
    typing.reads_past(typing.written() + 10).await;
    pair.network.cut();
    typing.reads_past(typing.written() + 10).await;
    assert_eq!(pair.dialed.via(), Via::Relayed);
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_relayed_session_whose_relay_stays_away_past_its_idle_time_ends_with_it() {
    let mut pair = Pair::admitted(|_| Vec::new()).await;
    pair.carries(b"before").await;
    let gone = tokio::time::Instant::now();
    pair.relay_stops().await;
    let idle = yori_proto::timers::get().idle_timeout;
    let ended = tokio::time::timeout(idle + WAIT, pair.dialed.closed()).await.expect("never ended");
    assert_eq!(ended, Ended::TimedOut);
    assert!(gone.elapsed() >= idle / 2, "ended before its idle time could pass: {:?}", gone.elapsed());
}

#[tokio::test]
async fn a_direct_path_dying_while_the_relay_is_down_moves_back_through_it_once_it_is_back() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let (send, recv) = pair.stream();
    let typing = Typing::start(send, recv);
    typing.reads_past(typing.written() + 10).await;
    pair.relay_stops().await;
    pair.network.cut();
    // The path dies, and the move back through the relay finds none: the
    // session waits to resume, and the place comes back soon once the
    // relay does.
    pair.relay.start_again().await;
    typing.reads_past(typing.written() + 10).await;
    assert_eq!(pair.dialed.via(), Via::Relayed);
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_direct_path_dying_with_its_relay_gone_for_good_resumes_once_and_idles_out() {
    // The path dies and the move back finds no relay: one resume, which
    // gives up once no attempt could be answered in time; none is begun
    // again for that path, and the session's idle time ends it.
    let pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let mut pair = pair;
    pair.relay_stops().await;
    pair.network.cut();
    let idle = yori_proto::timers::get().idle_timeout;
    let ended = tokio::time::timeout(idle + WAIT, pair.dialed.closed()).await.expect("never ended");
    assert_eq!(ended, Ended::TimedOut);
    assert_eq!(pair.dialed.resumes_begun(), 1, "a resume begun again for the path it left");
}

#[tokio::test]
async fn a_session_whose_listener_closes_to_restart_takes_the_restart_and_is_not_resumed() {
    let pair = Pair::admitted(|_| Vec::new()).await;
    let closer = pair.closer.clone();
    closer.close_to_restart_by(tokio::time::Instant::now() + WAIT).await;
    until("the session ends", || pair.dialed.ended().is_some()).await;
    assert_eq!(pair.dialed.ended(), Some(Ended::Restarting));
}

#[tokio::test]
async fn a_resume_out_of_time_as_its_move_switches_still_carries_the_session_on() {
    // #240: a resume's deadline dropped its move wherever it was, so one
    // dropped past the other end's answer left the session carried by the
    // new connection with its pump stopped: alive, carrying nothing. The
    // listener here idles out later than the dialer's deadline, as it does
    // when it heard the dialer last after the dialer heard it.
    yori_proto::timers::use_short();
    let idle = yori_proto::timers::get().idle_timeout;
    let mut pair = Pair::admitted_listener_idling(|_| Vec::new(), idle * 3).await;
    let (send, recv) = pair.stream();
    let typing = Typing::start(send, recv);
    typing.reads_past(typing.written() + 10).await;
    let hold = pair.dialed.hold_next_switch().expect("a session");
    pair.relay_restarts().await;
    until("the resume's move switches", || hold.reached()).await;
    until_within("the resume runs out of time", idle + WAIT, || pair.dialed.resumes_out_of_time() == 1).await;
    hold.let_go();
    typing.reads_past(typing.written() + 10).await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}
