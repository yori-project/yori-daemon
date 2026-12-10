//! Pairing between two daemons, each asked in major 1: a window opened on
//! one, dialed from the other, the same code on both, both say yes, and
//! each is told the pairing's end and its channel's close; the dialer's
//! home dials the window's machine from then on.

use super::access::ask_anywhere;
use super::*;
use crate::pairing::{Machine, machine_in};
use yori_proto::{PairCode, PairEnd};

/// A daemon on the network (loopback, ports the OS picks).
async fn on_the_network() -> Machine {
    machine_in(crate::pairing::Scratch::new(), |_| {}).await
}

/// The next message on `channel` but a window's notices.
async fn on(one: &mut One, channel: u16) -> ServerMsg {
    loop {
        match one.told().await {
            (_, ServerMsg::PairNotice { .. }) => {}
            (on, msg) if on == channel => return msg,
            _ => {}
        }
    }
}

/// The code shown on `channel`.
async fn code_on(one: &mut One, channel: u16) -> PairCode {
    match on(one, channel).await {
        ServerMsg::PairCode(code) => code,
        other => panic!("expected a code: {other:?}"),
    }
}

/// The pairing's end on `channel`, past the other side's yes, then its
/// channel's close.
async fn ended_and_closed_on(one: &mut One, channel: u16) -> (PairEnd, String) {
    let ended = loop {
        match on(one, channel).await {
            ServerMsg::PairEnded(ended) => break ended,
            ServerMsg::PairConfirmed => {}
            other => panic!("expected the end: {other:?}"),
        }
    };
    match on(one, channel).await {
        ServerMsg::PairClosed { why } => (ended, why),
        other => panic!("expected the channel closed: {other:?}"),
    }
}

#[tokio::test]
async fn two_daemons_pair_when_both_are_asked_in_major_1() {
    let (studio, laptop) = (on_the_network().await, on_the_network().await);
    let mut s = One::owner(&studio.daemon).await;
    // Asked first: what `ask` passes over while it waits is lost.
    let ServerMsg::Key { key: studio_key, .. } = s.ask(|id| ClientMsg::Key { id, new: false }).await else { panic!() };
    let (window, opened) = ask_anywhere(&mut s, |id| ClientMsg::PairOpen { id }).await;
    let ServerMsg::Pairing { pairing, .. } = opened else { panic!("no window: {opened:?}") };
    assert_ne!(window, 0, "on a channel of the window's own");
    assert_eq!(pairing.window_secs, Some(300));
    let ServerMsg::Net { net, .. } = s.ask(|id| ClientMsg::Net { id }).await else { panic!("net") };
    let at = net.listening.first().cloned().expect("listening once the window is open");

    let mut l = One::owner(&laptop.daemon).await;
    let dial =
        |id| ClientMsg::PairDial { id, address: at.clone(), key: None, fingerprint: None, both: false, name: None };
    let (dialed, pairing) = ask_anywhere(&mut l, dial).await;
    assert!(matches!(pairing, ServerMsg::Pairing { .. }) && dialed != 0, "{pairing:?}");

    let (sc, lc) = (code_on(&mut s, window).await, code_on(&mut l, dialed).await);
    assert_eq!(sc.code, lc.code, "both screens show the same code");
    s.send(window, &ClientMsg::PairConfirm { attempt: sc.attempt, yes: true }).await;
    l.send(dialed, &ClientMsg::PairConfirm { attempt: lc.attempt, yes: true }).await;

    let (ended, why) = ended_and_closed_on(&mut s, window).await;
    let PairEnd::Paired { name, .. } = ended else { panic!("not paired: {ended:?}") };
    assert!(why.starts_with(&format!("paired with {name}")), "{why}");
    let (ended, _) = ended_and_closed_on(&mut l, dialed).await;
    let PairEnd::Paired { let_in_by, .. } = ended else { panic!("not paired: {ended:?}") };
    assert_eq!(let_in_by, Some(studio_key.key), "the dialer told who let it in");
    let ServerMsg::Machines { machines, .. } = l.ask(|id| ClientMsg::Machines { id }).await else { panic!() };
    assert_eq!(machines.iter().map(|m| m.key).collect::<Vec<_>>(), [studio_key.key], "the laptop dials studio");
}
