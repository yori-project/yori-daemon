//! What a person is told before they answer.

use super::*;
use yori_proto::{Code, Fingerprint, PairPeer};

fn code(both: bool) -> PairCode {
    PairCode {
        peer: PairPeer {
            name: "studio".into(),
            user: "matt".into(),
            fingerprint: Fingerprint([0x4f, 0x2c, 0, 0, 0, 0, 0xa9, 0x1e]),
            key: [0; 32],
            address: "10.0.0.4:4710".into(),
        },
        both,
        code: Code("482913".into()),
        attempt: 7,
    }
}

#[tokio::test]
async fn a_line_typed_before_the_question_was_shown_never_answers_it() {
    let (tx, rx) = mpsc::channel(4);
    let before = std::time::Instant::now();
    tx.send((before, "y".to_string())).await.unwrap();
    let mut typed = Typed { rx, asked: before + std::time::Duration::from_millis(1) };
    // Asked after the `y` was typed: it is passed over, the next counts.
    tx.send((std::time::Instant::now() + std::time::Duration::from_millis(5), "n".to_string())).await.unwrap();
    assert_eq!(typed.answer().await.as_deref(), Some("n"));
    drop(tx);
    assert_eq!(typed.answer().await, None);
}

/// S-031's flake: the question was printed and only then was what had
/// been typed thrown away, so a `y` typed as soon as the question
/// showed (as the scenario's Bob types it, or a quick person) was
/// thrown away with it. The other side's yes then asked again a
/// question already answered, and the pairing never finished.
#[tokio::test]
async fn an_answer_typed_as_soon_as_the_question_shows_counts() {
    let (tx, rx) = mpsc::channel(4);
    let mut typed = Typed { rx, asked: std::time::Instant::now() };
    // Typed ahead: never an answer.
    tx.send((std::time::Instant::now(), "n".to_string())).await.unwrap();
    // The person reads the question the moment it is on the screen and
    // answers at once, before asking it has returned.
    let person = tx.clone();
    typed.ask_with(move || person.try_send((std::time::Instant::now(), "y".to_string())).unwrap());
    let answer = tokio::time::timeout(std::time::Duration::from_millis(200), typed.answer()).await;
    assert_eq!(answer.ok().flatten().as_deref(), Some("y"), "the answer typed once it was asked was lost");
}

#[test]
fn only_y_is_a_yes() {
    assert!(yes("y") && yes(" y \n"));
    for no in ["", "n", "Y", "yes", "yy", "ye", "1", "\u{1b}"] {
        assert!(!yes(no), "{no:?}");
    }
}

#[test]
fn each_side_is_told_what_pairing_lets_in_before_it_is_asked() {
    let dialing = ask_about(&code(false), true, "kai");
    assert_eq!(
        dialing,
        "studio (4f2c…a91e) will let this machine in as its owner: it can run anything there as matt.\nDoes the \
         other screen show 482 · 913? [y/N] "
    );
    let accepting = ask_about(&code(false), false, "kai");
    assert!(accepting.starts_with("studio (4f2c…a91e) at 10.0.0.4:4710 wants to pair: it will be let in as an owner of this machine, and can run anything here as kai."), "{accepting}");
    let both = ask_about(&code(true), true, "kai");
    assert!(both.contains("This machine will let it in as its owner too: it can run anything here as kai."), "{both}");
    let both = ask_about(&code(true), false, "kai");
    assert!(both.contains("This machine will be an owner of studio too"), "{both}");
}

#[test]
fn a_window_for_anywhere_and_a_dial_of_a_y1_address_go_by_relays_and_nothing_else_does() {
    let ask = |address: Option<&str>, anywhere: bool| Pair {
        address: address.map(str::to_string),
        key: None,
        both: false,
        name: None,
        nearby: false,
        anywhere,
    };
    let key = yori_net::DeviceKey::generate().unwrap().public();
    assert!(ask(None, true).goes_by_relays());
    assert!(ask(Some(&format!("y1:{key}@relay.example.org")), false).goes_by_relays());
    assert!(ask(Some("y1:not-a-key@relay.example.org"), false).goes_by_relays(), "a y1: address that can't be read");
    assert!(!ask(Some("10.0.0.4:4710"), false).goes_by_relays());
    assert!(!ask(None, false).goes_by_relays());
}
