//! Who let this home in on a machine (the letter),
//! against real daemons: each side of a pairing keeps the device the
//! other named, the daemon that ran the dial keeping it even when a
//! remote owner's client asked for it there; and a join keeps the device
//! whose yes let the joiner in, for that session alone.

use super::{device_of, let_in, paired, session_of};
use crate::support::{Machine, within};
use yori_client::{Client, Covers, Letter, PairWith, PairingEvent, Role};

/// The letters `client`'s home keeps for the machine whose device key is
/// `key`; none if it doesn't dial it.
async fn letters_for(client: &Client, key: [u8; 32]) -> Option<Vec<Letter>> {
    let machines = within("the machines", client.machines()).await.unwrap();
    let hex: String = yori_net::key::fingerprint(&key).0.iter().map(|b| format!("{b:02x}")).collect();
    machines.into_iter().find(|m| m.fingerprint.hex() == hex).map(|m| m.let_in)
}

fn every(device: [u8; 32], machine_itself: bool) -> Letter {
    Letter { device, covers: Covers::Every, machine_itself }
}

#[tokio::test]
async fn each_side_of_a_pairing_keeps_who_the_other_named_and_a_join_keeps_who_let_it_in() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let (laptop, lap) = paired(&studio, &bob, "laptop").await;
    let (studio_key, laptop_key) = (device_of(&studio.home), device_of(&laptop.home));
    // Bob's window on studio's own socket let the laptop in.
    let laptop_here = laptop.connect("laptop").await;
    assert_eq!(letters_for(&laptop_here, studio_key).await, Some(vec![every(studio_key, true)]));

    // The laptop's client of studio dials desk both ways: studio dials.
    let desk = Machine::new();
    let desk_here = desk.connect("desk").await;
    let desk_key = device_of(&desk.home);
    let mut window = within("opening a window", desk_here.open_pairing()).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&desk.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("a window listens").to_string();
    let mut dial = within("pairing", lap.pair(&at, PairWith { both: true, ..PairWith::default() })).await.unwrap();
    for pairing in [&mut window, &mut dial] {
        let code = within("a code", pairing.next()).await;
        assert!(matches!(code, Some(PairingEvent::Code { .. })), "{code:?}");
        pairing.confirm(true).unwrap();
    }
    let mut named = Vec::new();
    for pairing in [&mut window, &mut dial] {
        loop {
            match within("paired", pairing.next()).await {
                Some(PairingEvent::Paired { let_in_by, .. }) => break named.push(let_in_by),
                Some(PairingEvent::PeerConfirmed | PairingEvent::Notice(_)) => {}
                other => panic!("not paired: {other:?}"),
            }
        }
    }
    assert_eq!(named, [Some(laptop_key), Some(desk_key)], "the window told the laptop, the dial desk's own device");
    assert_eq!(letters_for(&bob, desk_key).await, Some(vec![every(desk_key, true)]), "kept by studio, which dialed");
    assert_eq!(letters_for(&desk_here, studio_key).await, Some(vec![every(laptop_key, false)]), "the laptop asked");
    assert_eq!(letters_for(&laptop_here, desk_key).await, None, "the laptop's own daemon dialed nothing");

    // Kai joins by the laptop's invite: the laptop's yes let kai in, there.
    let kai_home = Machine::new();
    let _kai = let_in(&studio, &lap, &session, &kai_home, "kai", Role::Editor).await;
    let kai_here = kai_home.connect("kai").await;
    let id = u64::from_str_radix(session.as_str().trim_start_matches('#'), 16).expect("a session's id");
    let joined = Letter { device: laptop_key, covers: Covers::Session(id), machine_itself: false };
    assert_eq!(letters_for(&kai_here, studio_key).await, Some(vec![joined]));
}

#[tokio::test]
async fn a_client_reads_the_letter_its_home_keeps_now_not_the_one_it_kept_when_it_was_made() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let (laptop, lap) = paired(&studio, &bob, "laptop").await;
    let (studio_key, laptop_key) = (device_of(&studio.home), device_of(&laptop.home));
    let id = u64::from_str_radix(session.as_str().trim_start_matches('#'), 16).expect("a session's id");
    let kai_home = Machine::new();
    let kai = let_in(&studio, &bob, &session, &kai_home, "kai", Role::Editor).await;
    assert_eq!(kai.letter_for_tests(id).await, Some(studio_key));
    // Let in again there by the laptop's invite: kai's home keeps the laptop now.
    let _again = let_in(&studio, &lap, &session, &kai_home, "kai", Role::Editor).await;
    assert_eq!(kai.letter_for_tests(id).await, Some(laptop_key), "read as its home kept it when the client was made");
}
