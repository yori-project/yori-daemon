//! The exchange's fixed vectors, the code and the messages.

use super::*;
use crate::key::PublicKey;
use crate::secret::Secret;
use sha2::{Digest as _, Sha256};
use yori_proto::major::Major;

fn key(byte: u8) -> PublicKey {
    // Fixed keys for the vectors: real Ed25519 public keys of fixed seeds.
    let signing = ed25519_dalek::SigningKey::from_bytes(&[byte; 32]);
    PublicKey::from_bytes(signing.verifying_key().to_bytes()).unwrap()
}

fn fixed() -> (Session, Nonce, Nonce) {
    let s = Session::new(key(1), key(2), Secret::new([3; 32])).unwrap();
    (s, Secret::new([4; 32]), Secret::new([5; 32]))
}

#[test]
fn the_commitment_and_the_code_are_fixed_by_their_inputs() {
    let (s, d, a) = fixed();
    // Fixed vectors: a change to the hashed bytes changes these, and
    // breaks pairing between builds, so it shows here first.
    assert_eq!(
        data_encoding::HEXLOWER.encode(&commitment(&s, &d)),
        data_encoding::HEXLOWER.encode(&{
            let mut h = Sha256::new();
            h.update(b"yori pairing commitment\0");
            h.update(key(1).as_bytes());
            h.update(key(2).as_bytes());
            h.update([3; 32]);
            h.update([4; 32]);
            <[u8; 32]>::from(h.finalize())
        })
    );
    let c = code(&s, &d, &a);
    let mut h = Sha256::new();
    h.update(b"yori pairing code\0");
    h.update(key(1).as_bytes());
    h.update(key(2).as_bytes());
    h.update([3; 32]);
    h.update([4; 32]);
    h.update([5; 32]);
    let digest: [u8; 32] = h.finalize().into();
    let n = u64::from_be_bytes(digest[..8].try_into().unwrap()) % 1_000_000;
    assert_eq!(c.digits(), format!("{n:06}"));
    assert_eq!(c.digits(), "305173", "the vector itself");
    assert_eq!(c.shown(), "305 · 173");
}

#[test]
fn the_code_changes_with_each_key_the_exported_value_and_each_nonce() {
    let (s, d, a) = fixed();
    let base = code(&s, &d, &a);
    let other = |dialer, accepter, exported| Session::new(dialer, accepter, Secret::new(exported)).unwrap();
    assert_ne!(code(&other(key(9), key(2), [3; 32]), &d, &a), base, "the dialer's key");
    assert_ne!(code(&other(key(1), key(9), [3; 32]), &d, &a), base, "the accepter's key");
    assert_ne!(code(&other(key(2), key(1), [3; 32]), &d, &a), base, "the keys swapped");
    assert_ne!(code(&other(key(1), key(2), [9; 32]), &d, &a), base, "the exported value");
    assert_ne!(code(&s, &Secret::new([9; 32]), &a), base, "the dialer's nonce");
    assert_ne!(code(&s, &d, &Secret::new([9; 32])), base, "the accepter's nonce");
    assert_ne!(code(&s, &a, &d), base, "the nonces swapped");
    // And the commitment with its session.
    assert_ne!(commitment(&other(key(1), key(2), [9; 32]), &d), commitment(&s, &d));
}

#[test]
fn a_machine_never_pairs_with_itself() {
    let e = Session::new(key(1), key(1), Secret::new([0; 32])).unwrap_err();
    assert!(e.to_string().contains("never pairs with itself"), "{e}");
}

#[test]
fn a_code_never_prints_what_it_is() {
    let (s, d, a) = fixed();
    let c = code(&s, &d, &a);
    let printed = format!("{c} {c:?} {:?} {:?} {:?}", Msg::Reveal(d.clone()), Msg::Nonce(a.clone()), s);
    assert!(!printed.contains(&c.digits()) && !printed.contains("305"), "{printed}");
    assert!(!printed.contains("4, 4") && !printed.contains("5, 5") && !printed.contains("3, 3"), "{printed}");
    assert_eq!(Code::parse("305 · 173"), Some(c.clone()));
    assert_eq!(Code::parse("305173"), Some(c));
    assert_eq!(Code::parse("38652"), None);
    assert_eq!(Code::parse("38652x"), None);
}

#[test]
fn a_message_round_trips_and_nothing_else_reads_as_one() {
    let msgs = [
        Msg::Hello(Hello {
            purpose: Purpose::Pair { both: true },
            name: "laptop".into(),
            user: "matt".into(),
            addresses: vec!["10.0.0.4:4710".into()],
            capabilities: vec![],
        }),
        Msg::Welcome(Welcome { name: "studio".into(), user: "matt".into(), addresses: vec![], capabilities: vec![] }),
        Msg::Commit([7; 32]),
        Msg::Nonce(Secret::new([8; 32])),
        Msg::Reveal(Secret::new([9; 32])),
        Msg::Confirm(true),
        Msg::Paired { let_in_by: [3; 32] },
        Msg::Hello(Hello {
            purpose: Purpose::Join { tag: 0xbeef },
            name: "kai".into(),
            user: "kai".into(),
            addresses: vec![],
            capabilities: vec![],
        }),
        Msg::Joined {
            session: u64::MAX,
            session_name: "pair".into(),
            role: crate::trust::TrustRole::Editor,
            let_in_by: [2; 32],
        },
        Msg::Salt([4; 16]),
        Msg::Proof([5; 32]),
        Msg::HomeRelay(Some(crate::relay::RelayAddress::parse("relay.example.org:8443").unwrap())),
        Msg::HomeRelay(None),
        Msg::LetInBy([6; 32]),
        Msg::Refused("no".into()),
    ];
    for (major, m) in [Major::Legacy, Major::One].into_iter().flat_map(|major| msgs.clone().map(|m| (major, m))) {
        let bytes = m.encode(major).unwrap();
        assert_eq!(Msg::decode(major, &bytes).unwrap(), m);
        // A byte more is refused, and so is one less.
        assert!(Msg::decode(major, &[bytes.as_slice(), &[0]].concat()).is_err(), "{major:?} {}", m.kind());
        assert!(Msg::decode(major, &bytes[..bytes.len() - 1]).is_err(), "{major:?} {}", m.kind());
        assert!(Msg::decode(major, &[0xff]).is_err());
        assert!(Msg::Refused("x".repeat(MAX_MESSAGE)).encode(major).is_err());
        assert!(Msg::decode(major, &vec![0; MAX_MESSAGE + 1]).is_err(), "longer than a message");
    }
}

#[test]
fn each_message_keeps_its_number_on_the_wire_in_legacy() {
    // postcard writes a message as its number, in the order declared: one
    // that moved would read as another to a peer of the same version.
    let number = |m: Msg| m.encode(Major::Legacy).unwrap()[0];
    assert_eq!((number(Msg::Paired { let_in_by: [0; 32] }), number(Msg::Refused("no".into()))), (6, 7));
    let joined =
        Msg::Joined { session: 1, session_name: "s".into(), role: crate::trust::TrustRole::Editor, let_in_by: [0; 32] };
    assert_eq!((number(joined), number(Msg::HomeRelay(None))), (10, 11), "HomeRelay, the twelfth, after Joined");
    assert_eq!(number(Msg::LetInBy([0; 32])), 12, "LetInBy, the thirteenth, after HomeRelay");
}

#[tokio::test]
async fn a_message_that_cant_be_read_at_any_step_is_refused_in_its_words() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (ours, mut theirs) = tokio::io::duplex(MAX_MESSAGE * 2);
    let (ours_read, ours_write) = tokio::io::split(ours);
    let mut wire = Wire::new(Major::One, ours_read, ours_write);
    // A message after the opening, of no kind major 1 has.
    let unknown = [0x08, 0x7f];
    theirs.write_all(&[&(unknown.len() as u32).to_be_bytes()[..], &unknown].concat()).await.unwrap();
    let why = wire.recv().await.unwrap_err();
    assert!(why.is::<Unreadable>(), "{why:#}");
    drop(wire);
    let mut sent = Vec::new();
    theirs.read_to_end(&mut sent).await.unwrap();
    let told = Msg::decode(Major::One, &sent[4..]).unwrap();
    assert_eq!(told, Msg::Refused(why.to_string()), "told otherwise");
}
