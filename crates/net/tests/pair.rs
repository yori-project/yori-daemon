//! The short authentication string over real QUIC on loopback: two honest ends
//! show the same code; a man in the middle (a relay that terminates TLS on both
//! sides) makes the codes differ, or is caught outright; messages replayed from
//! another session, and messages reflected back, are refused; a machine never
//! pairs with itself; and the confirmation needs both people's yes. Everything
//! binds 127.0.0.1 on a port the OS picks and dials only that.

use crate::dialing::{Dialed, dialed_and_accepted};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;
use yori_net::DeviceKey;
use yori_net::pair::{self, Code, Msg, Session, Side, Unpaired, Wire};
use yori_net::quic::{ALPN_PAIR, Connection, Dialer, Listener, Timers};
use yori_net::tls::Expect;

const WAIT: Duration = Duration::from_secs(10);

/// A machine on loopback: its key and what reaches it. Pairing's tests run
/// on the short timers ([`yori_proto::timers`]).
struct Machine {
    key: DeviceKey,
    listener: Listener,
}

fn machine() -> Machine {
    yori_proto::timers::use_short();
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    Machine { key, listener }
}

/// `from` dials `to` on `yori-pair`, taking whatever key answers: the
/// dialer's connection and wire, and the accepter's.
async fn dial(from: &DeviceKey, to: &mut Machine) -> ((Connection, Wire), (Connection, Wire)) {
    let dialer = Dialer::new(from.clone(), Timers::default());
    let at = vec![to.listener.local_addr().to_string()];
    let (dialed, arrived) = dialed_and_accepted(
        &dialer,
        &mut to.listener,
        Dialed { name: "to", addresses: &at, expect: Expect::Any, alpn: ALPN_PAIR },
    )
    .await;
    let (send, recv) = dialed.open_stream().await.unwrap();
    let mut d = Wire::new(dialed.major().unwrap(), recv, send);
    // A stream is announced to the other end by its first bytes.
    d.send(&Msg::Confirm(true)).await.unwrap();
    let (send, recv) = arrived.accept_stream(WAIT).await.unwrap();
    let mut a = Wire::new(arrived.major().unwrap(), recv, send);
    assert_eq!(a.recv().await.unwrap(), Msg::Confirm(true));
    ((dialed, d), (arrived, a))
}

/// Each end of a connection's session, as that end sees it.
fn sessions(dialer: (&Connection, &DeviceKey), accepter: (&Connection, &DeviceKey)) -> (Session, Session) {
    (
        Session::of(dialer.0, Side::Dialer, dialer.1.public()).unwrap(),
        Session::of(accepter.0, Side::Accepter, accepter.1.public()).unwrap(),
    )
}

/// Both sides of one exchange: each side's code (or why it failed).
async fn both(d: (&Session, &mut Wire), a: (&Session, &mut Wire)) -> (anyhow::Result<Code>, anyhow::Result<Code>) {
    tokio::join!(pair::exchange(Side::Dialer, d.0, d.1), pair::exchange(Side::Accepter, a.0, a.1))
}

#[tokio::test]
async fn two_honest_ends_show_the_same_code_bound_to_their_session() {
    let laptop = DeviceKey::generate().unwrap();
    let mut studio = machine();
    let ((dc, mut dw), (ac, mut aw)) = dial(&laptop, &mut studio).await;
    let (ds, as_) = sessions((&dc, &laptop), (&ac, &studio.key));
    assert_eq!((ds.dialer(), ds.accepter()), (laptop.public(), studio.key.public()));
    assert_eq!((as_.dialer(), as_.accepter()), (laptop.public(), studio.key.public()));
    let (d, a) = both((&ds, &mut dw), (&as_, &mut aw)).await;
    let (d, a) = (d.unwrap(), a.unwrap());
    assert_eq!(d, a);
    assert_eq!(d.shown().len(), "482 · 913".len());

    // Another connection between the same two keys exports another value,
    // so the same nonces would give another code: the code is this session's.
    let ((dc2, _), (ac2, _)) = dial(&laptop, &mut studio).await;
    let e1 = dc.export(pair::EXPORTER_LABEL).unwrap();
    assert_eq!(e1.expose(), ac.export(pair::EXPORTER_LABEL).unwrap().expose(), "both ends export the same");
    assert_ne!(e1.expose(), dc2.export(pair::EXPORTER_LABEL).unwrap().expose(), "another session, another value");
    assert_eq!(dc2.export(pair::EXPORTER_LABEL).unwrap().expose(), ac2.export(pair::EXPORTER_LABEL).unwrap().expose());
}

#[tokio::test]
async fn a_man_in_the_middle_who_passes_messages_on_is_caught_at_the_reveal() {
    // Mallory terminates TLS on both sides: the laptop dials him (thinking
    // he is studio), and he dials studio, passing each message on as it is.
    let laptop = DeviceKey::generate().unwrap();
    let mut mallory = machine();
    let mut studio = machine();
    let ((l_conn, mut l_wire), (m_in, mut m_from_laptop)) = dial(&laptop, &mut mallory).await;
    let ((m_out, mut m_to_studio), (s_conn, mut s_wire)) = dial(&mallory.key, &mut studio).await;
    let laptop_sees = Session::of(&l_conn, Side::Dialer, laptop.public()).unwrap();
    let studio_sees = Session::of(&s_conn, Side::Accepter, studio.key.public()).unwrap();
    // Each end sees Mallory's key where the other should be.
    assert_eq!(laptop_sees.accepter(), mallory.key.public());
    assert_eq!(studio_sees.dialer(), mallory.key.public());
    drop((m_in, m_out));
    let relay = async {
        let commit = m_from_laptop.recv().await.unwrap();
        m_to_studio.send(&commit).await.unwrap();
        let nonce = m_to_studio.recv().await.unwrap();
        m_from_laptop.send(&nonce).await.unwrap();
        let reveal = m_from_laptop.recv().await.unwrap();
        m_to_studio.send(&reveal).await.unwrap();
        // Studio's refusal, if it says one.
        m_to_studio.recv().await
    };
    let (l, s, told) = tokio::join!(
        pair::exchange(Side::Dialer, &laptop_sees, &mut l_wire),
        pair::exchange(Side::Accepter, &studio_sees, &mut s_wire),
        relay
    );
    // The laptop computed some code; studio refused: the commitment named
    // the laptop's session, not studio's.
    assert!(l.is_ok());
    let e = s.unwrap_err();
    assert!(e.to_string().contains("doesn't match what it committed to"), "{e}");
    assert!(matches!(told, Ok(Msg::Refused(_))), "studio told the other end why: {told:?}");
}

#[tokio::test]
async fn a_man_in_the_middle_who_runs_the_exchange_himself_makes_the_codes_differ() {
    let laptop = DeviceKey::generate().unwrap();
    let mut mallory = machine();
    let mut studio = machine();
    let ((l_conn, mut l_wire), (m_in, mut m_from_laptop)) = dial(&laptop, &mut mallory).await;
    let ((m_out, mut m_to_studio), (s_conn, mut s_wire)) = dial(&mallory.key, &mut studio).await;
    let (laptop_sees, mallory_as_studio) = sessions((&l_conn, &laptop), (&m_in, &mallory.key));
    let (mallory_as_laptop, studio_sees) = sessions((&m_out, &mallory.key), (&s_conn, &studio.key));
    // He completes an exchange with each, as each one's peer.
    let (l, m1) = both((&laptop_sees, &mut l_wire), (&mallory_as_studio, &mut m_from_laptop)).await;
    let (m2, s) = both((&mallory_as_laptop, &mut m_to_studio), (&studio_sees, &mut s_wire)).await;
    let (l, s) = (l.unwrap(), s.unwrap());
    assert_eq!(l, m1.unwrap());
    assert_eq!(s, m2.unwrap());
    // The two people's screens show different codes (equal by chance one
    // time in a million).
    assert_ne!(l, s, "the laptop's and studio's codes");
}

#[tokio::test]
async fn messages_replayed_from_another_session_are_refused() {
    // Mallory recorded the laptop's commitment and reveal in an exchange
    // with studio. He can't connect as the laptop (TLS needs its private
    // key), so he replays them as himself in a new session: studio refuses
    // at the reveal, the commitment being the old session's.
    let laptop = DeviceKey::generate().unwrap();
    let mallory = DeviceKey::generate().unwrap();
    let mut studio = machine();
    let ((dc, mut dw), (ac, mut aw)) = dial(&laptop, &mut studio).await;
    let (ds, as_) = sessions((&dc, &laptop), (&ac, &studio.key));
    let recorded = async {
        let nonce = pair::nonce().unwrap();
        let commit = Msg::Commit(pair::commitment(&ds, &nonce));
        dw.send(&commit).await.unwrap();
        let Msg::Nonce(_) = dw.recv().await.unwrap() else { panic!("a nonce") };
        let reveal = Msg::Reveal(nonce);
        dw.send(&reveal).await.unwrap();
        (commit, reveal)
    };
    let (recorded, first) = tokio::join!(recorded, pair::exchange(Side::Accepter, &as_, &mut aw));
    first.unwrap();

    let ((_mc, mut mw), (ac2, mut aw2)) = dial(&mallory, &mut studio).await;
    let s2 = Session::of(&ac2, Side::Accepter, studio.key.public()).unwrap();
    let replay = async {
        mw.send(&recorded.0).await.unwrap();
        let _ = mw.recv().await;
        mw.send(&recorded.1).await.unwrap();
    };
    let (_, second) = tokio::join!(replay, pair::exchange(Side::Accepter, &s2, &mut aw2));
    let e = second.unwrap_err();
    assert!(e.to_string().contains("doesn't match what it committed to"), "{e}");
}

#[tokio::test]
async fn a_message_reflected_back_is_refused_and_a_machine_never_pairs_with_itself() {
    // Mallory sends the laptop its own commitment back where studio's
    // nonce is due: refused, not taken as a nonce.
    let laptop = DeviceKey::generate().unwrap();
    let mut mallory = machine();
    let ((lc, mut lw), (_mc, mut mw)) = dial(&laptop, &mut mallory).await;
    let ls = Session::of(&lc, Side::Dialer, laptop.public()).unwrap();
    let reflect = async {
        let commit = mw.recv().await.unwrap();
        assert!(matches!(commit, Msg::Commit(_)));
        mw.send(&commit).await.unwrap();
    };
    let (_, l) = tokio::join!(reflect, pair::exchange(Side::Dialer, &ls, &mut lw));
    let e = l.unwrap_err();
    assert!(e.to_string().contains("sent Commit where Nonce was due"), "{e}");

    // A dialer reaching its own key (its connection reflected back to it):
    // no session, so no exchange and no code.
    let mut itself = machine();
    let own = itself.key.clone();
    let ((dc, _), (ac, _)) = dial(&own, &mut itself).await;
    for e in [
        Session::of(&dc, Side::Dialer, own.public()).unwrap_err(),
        Session::of(&ac, Side::Accepter, own.public()).unwrap_err(),
    ] {
        assert!(e.to_string().contains("never pairs with itself"), "{e}");
    }
}

/// Run the confirmation on both ends at once, each person answering
/// `answers` (the dialer's, then the accepter's, each after the given
/// delay): what each end ended with. The dialer answers first: after a
/// yes from it, the accepter answers only once it has heard that yes, so
/// which came first is never left to timing.
async fn confirm_both(
    answers: [(Duration, bool); 2],
    within: Duration,
) -> (Result<(), Unpaired>, Result<(), Unpaired>, [bool; 2]) {
    let laptop = DeviceKey::generate().unwrap();
    let mut studio = machine();
    let ((_dc, mut dw), (_ac, mut aw)) = dial(&laptop, &mut studio).await;
    let (told_d, told_a) = (tokio::sync::watch::channel(false).0, tokio::sync::watch::channel(false).0);
    let answer = |(after, yes): (Duration, bool), first: Option<tokio::sync::watch::Receiver<bool>>| async move {
        if let Some(mut told) = first {
            let _ = told.wait_for(|told| *told).await;
        }
        tokio::time::sleep(after).await;
        yes
    };
    let heard_first = answers[0].1.then(|| told_a.subscribe());
    let (d, a) = tokio::join!(
        pair::confirm(Side::Dialer, &mut dw, answer(answers[0], None), within, || {
            told_d.send_replace(true);
        }),
        pair::confirm(Side::Accepter, &mut aw, answer(answers[1], heard_first), within, || {
            told_a.send_replace(true);
        }),
    );
    (d, a, [*told_d.borrow(), *told_a.borrow()])
}

#[tokio::test]
async fn a_dialer_that_said_yes_waits_for_the_accepters_word_and_never_says_nothing_was_paired_on_its_own() {
    // The dialer's people have 200 ms, the accepter's all the time the test
    // needs: the dialer says yes at once, the accepter after the dialer's
    // own time. Both end agreed (before, the dialer gave up and said
    // nothing was paired).
    let laptop = DeviceKey::generate().unwrap();
    let mut studio = machine();
    let ((_dc, mut dw), (_ac, mut aw)) = dial(&laptop, &mut studio).await;
    let late = async {
        tokio::time::sleep(Duration::from_millis(600)).await;
        true
    };
    let (d, a) = tokio::join!(
        pair::confirm(Side::Dialer, &mut dw, async { true }, Duration::from_millis(200), || {}),
        pair::confirm(Side::Accepter, &mut aw, late, WAIT, || {}),
    );
    assert_eq!((d, a), (Ok(()), Ok(())));

    // The accepter never says how it ended: the dialer, having said yes,
    // doesn't know, and says so, never "nothing was paired".
    let mut studio = machine();
    let ((_dc, mut dw), (_ac, _aw)) = dial(&laptop, &mut studio).await;
    let d = tokio::time::timeout(
        Duration::from_secs(30),
        pair::confirm(Side::Dialer, &mut dw, async { true }, Duration::from_millis(200), || {}),
    )
    .await
    .expect("bounded by its time and the message time");
    let Err(Unpaired::Unknown(_)) = &d else { panic!("{d:?}") };
    let said = d.unwrap_err().to_string();
    assert!(said.contains("check `yori trust ls`") && !said.contains("nothing was paired"), "{said}");
}

#[tokio::test]
async fn a_peers_refusal_is_made_safe_to_show() {
    let laptop = DeviceKey::generate().unwrap();
    let mut studio = machine();
    let ((_dc, mut dw), (_ac, mut aw)) = dial(&laptop, &mut studio).await;
    aw.send(&Msg::Refused("x\u{1b}]0;t\u{7}\ny\u{2067}".into())).await.unwrap();
    let r = pair::confirm(Side::Dialer, &mut dw, std::future::pending::<bool>(), WAIT, || {}).await;
    let Err(Unpaired::Refused(why)) = r else { panic!("{r:?}") };
    assert!(!why.chars().any(yori_net::name::is_unsafe_char), "{why:?}");
}

#[tokio::test]
async fn both_people_must_say_yes() {
    // At once, both: after the dialer's yes, the accepter answers only once
    // it has heard it (`confirm_both`), and after the dialer's no either
    // order ends the same, so no answer needs a delay to come second.
    let (soon, later) = (Duration::ZERO, Duration::ZERO);
    // Both yes: done on both ends, and the one who answered later was told
    // the other said yes first.
    let (d, a, told) = confirm_both([(soon, true), (later, true)], WAIT).await;
    assert_eq!((d, a), (Ok(()), Ok(())));
    assert_eq!(told, [false, true]);
    // One no, either side: refused on both, each told how.
    let (d, a, _) = confirm_both([(soon, true), (later, false)], WAIT).await;
    assert_eq!((d, a), (Err(Unpaired::TheySaidNo), Err(Unpaired::No)));
    let (d, a, _) = confirm_both([(soon, false), (later, true)], WAIT).await;
    assert_eq!((d, a), (Err(Unpaired::No), Err(Unpaired::TheySaidNo)));
    assert_eq!(Unpaired::No.to_string(), "the codes didn't match: nothing was paired");
    // Nobody answers in time: refused on both.
    let never = Duration::from_secs(3600);
    let (d, a, _) = confirm_both([(soon, true), (never, true)], Duration::from_millis(500)).await;
    assert_eq!(a, Err(Unpaired::NotInTime));
    assert!(matches!(d, Err(Unpaired::NotInTime | Unpaired::Refused(_))), "{d:?}");
}
