//! Property tests: `trust.json`'s decoder and the pairing
//! messages' decoder never panic, whatever they are given, and what they
//! read they write back the same.

use proptest::prelude::*;
use yori_net::pair::{Hello, Msg, Purpose, Welcome};
use yori_net::trust::{Added, Decoded, Trust, TrustRole};
use yori_net::{DeviceKey, PublicKey, Secret};

fn store(devices: u8, members: u8) -> Trust {
    let mut t = Trust::default();
    for n in 0..devices {
        t.add_device(DeviceKey::generate().unwrap().public(), &format!("d{n}"), Added::Pair, u64::from(n)).unwrap();
    }
    for n in 0..members {
        let key: PublicKey = DeviceKey::generate().unwrap().public();
        t.give(key, &format!("m{n}"), u64::from(n) << 40, TrustRole::Editor, Some(u64::from(n)), 1).unwrap();
    }
    t
}

/// A pairing message of each kind, from arbitrary parts.
fn message(kind: u8, bytes: [u8; 32], text: String, yes: bool) -> Msg {
    match kind % 9 {
        0 => Msg::Hello(Hello {
            version: u32::from(bytes[0]),
            purpose: Purpose::Pair { both: yes },
            name: text.clone(),
            user: text.clone(),
            addresses: vec![text; usize::from(bytes[1] % 3)],
        }),
        1 => Msg::Welcome(Welcome { name: text.clone(), user: text, addresses: vec![] }),
        2 => Msg::Commit(bytes),
        3 => Msg::Nonce(Secret::new(bytes)),
        4 => Msg::Reveal(Secret::new(bytes)),
        5 => Msg::Confirm(yes),
        6 => Msg::Paired { let_in_by: bytes },
        7 => Msg::LetInBy(bytes),
        _ => Msg::Refused(text),
    }
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic_the_pairing_decoder(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        if let Ok(m) = Msg::decode(&bytes) {
            // Whatever it reads, it writes back as itself.
            prop_assert_eq!(Msg::decode(&m.encode().unwrap()).unwrap(), m);
        }
    }

    #[test]
    fn a_pairing_message_round_trips_and_mutated_never_panics(
        kind in any::<u8>(),
        bytes in any::<[u8; 32]>(),
        text in ".{0,40}",
        yes in any::<bool>(),
        at in any::<usize>(),
        byte in any::<u8>(),
    ) {
        let m = message(kind, bytes, text, yes);
        let encoded = m.encode().unwrap();
        prop_assert_eq!(Msg::decode(&encoded).unwrap(), m);
        let mut flipped = encoded.clone();
        let at = at % flipped.len();
        flipped[at] = byte;
        let _ = Msg::decode(&flipped);
        let _ = Msg::decode(&encoded[..at]);
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_decoder(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = Trust::decode(&bytes);
    }

    #[test]
    fn arbitrary_json_never_panics_the_decoder(text in "\\{\"format\": ?1(, \"(devices|members|machines|invites)\": \\[[^\\]]{0,80}\\])?\\}") {
        let _ = Trust::decode(text.as_bytes());
    }

    #[test]
    fn a_store_mutated_never_panics_and_reads_back_sanely(
        devices in 0u8..3,
        members in 0u8..3,
        at in any::<usize>(),
        byte in any::<u8>(),
        cut in any::<usize>(),
    ) {
        let t = store(devices, members);
        let bytes = t.encode().unwrap();
        prop_assert_eq!(Trust::decode(&bytes).unwrap(), Decoded::Trust(t));
        let mut flipped = bytes.clone();
        let at = at % flipped.len();
        flipped[at] = byte;
        if let Ok(Decoded::Trust(read)) = Trust::decode(&flipped) {
            // Whatever it reads, it writes back as itself.
            prop_assert_eq!(Trust::decode(&read.encode().unwrap()).unwrap(), Decoded::Trust(read));
        }
        let _ = Trust::decode(&bytes[..cut % bytes.len()]);
    }
}
