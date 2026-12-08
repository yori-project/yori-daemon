//! Tests of key codes: the word list, parsing, tags and proofs.

use super::*;

#[test]
fn the_list_has_1024_distinct_words_none_a_prefix_of_another() {
    let w = words();
    assert_eq!(w.len(), WORD_COUNT);
    for word in w {
        assert!((3..=7).contains(&word.len()), "{word}");
        assert!(word.bytes().all(|b| b.is_ascii_lowercase()), "{word}");
    }
    // Sorted (so a word is found by binary search) and each once.
    assert!(w.windows(2).all(|p| p[0] < p[1]), "the list is sorted, each word once");
    // In sorted order a word that starts another comes right before
    // one it starts, so checking neighbours checks every pair.
    for p in w.windows(2) {
        assert!(!p[1].starts_with(p[0]), "{} is a prefix of {}", p[0], p[1]);
    }
    // No words of the product's own vocabulary, nor ones that sound
    // like another common word.
    for taken in ["key", "code", "pair", "pin", "star", "invite", "token", "sea", "sun", "red", "right", "blue"] {
        assert!(index_of(taken).is_none(), "{taken}");
    }
}

#[test]
fn a_code_is_three_words_and_two_digits_and_about_36_bits() {
    let code = KeyCode::generate().unwrap();
    let parts: Vec<&str> = code.expose().split('-').collect();
    assert_eq!(parts.len(), 4, "{parts:?}");
    assert!(index_of(parts[0]).is_some() && index_of(parts[1]).is_some() && index_of(parts[3]).is_some());
    assert!(parts[2].len() == 2 && parts[2].bytes().all(|b| b.is_ascii_digit()));
    let bits = 3.0 * (WORD_COUNT as f64).log2() + 100f64.log2();
    assert!(bits > 36.0 && bits < 37.0, "{bits}");
    // Each draw is a new code (two alike would be one chance in 10^11).
    let again = KeyCode::generate().unwrap();
    assert_ne!(code, again);
    // It parses back as itself.
    assert_eq!(KeyCode::parse(code.expose()).unwrap(), code);
}

#[test]
fn a_code_is_typed_in_any_case_with_dashes_or_spaces() {
    let code = KeyCode::parse("otter-lamp-49-river").unwrap();
    for typed in ["OTTER-Lamp-49-river", "otter lamp 49 river", "  otter - lamp 49-river\n", "otter--lamp--49--river"] {
        assert_eq!(KeyCode::parse(typed).unwrap(), code, "{typed:?}");
    }
    assert_eq!(code.expose(), "otter-lamp-49-river");
}

#[test]
fn what_isnt_a_code_is_refused_without_repeating_it() {
    for (typed, says) in [
        ("acorn-lake-12", "has 3 parts"),
        ("acorn-lake-12-mole-moss", "has 5 parts"),
        ("acorn-lake-1-mole", "isn't two digits"),
        ("acorn-lake-1x-mole", "isn't two digits"),
        ("acorn-lake-123-mole", "isn't two digits"),
        ("acron-lake-12-mole", "first word"),
        ("acorn-laek-12-mole", "second word"),
        ("acorn-lake-12-mloe", "third word"),
        ("", "has 0 parts"),
    ] {
        let e = KeyCode::parse(typed).unwrap_err().to_string();
        assert!(e.contains(says), "{typed:?}: {e}");
        for word in typed.split('-').filter(|w| w.len() > 2) {
            assert!(!e.contains(word), "the error repeats {word:?}: {e}");
        }
    }
}

#[test]
fn a_code_never_prints_itself() {
    let code = KeyCode::parse("otter-lamp-49-river").unwrap();
    let salt = Salt([1; 16]);
    let shown = format!("{code} {code:?} {:?} {:?}", code.verifier(&salt), code.verifier(&salt).to_hex());
    assert!(!shown.contains("otter") && !shown.contains("49"), "{shown}");
    assert!(!shown.contains(code.verifier(&salt).to_hex().expose().as_str()), "{shown}");
}

#[test]
fn its_verifier_and_tag_are_fixed_and_differ_for_each_code_and_salt() {
    let code = KeyCode::parse("otter-lamp-49-river").unwrap();
    let salt = Salt([7; 16]);
    // Fixed vectors: SHA-256 over the label, the salt and the code.
    let hash = code.verifier(&salt).to_hex();
    assert_eq!(hash.expose().len(), 64);
    assert_eq!(CodeHash::from_hex(hash.expose()).unwrap(), code.verifier(&salt));
    let other = KeyCode::parse("otter-lamp-50-river").unwrap();
    assert_ne!(other.verifier(&salt), code.verifier(&salt));
    assert_ne!(code.verifier(&Salt([8; 16])), code.verifier(&salt), "each invite's salt its own");
    assert_eq!(code.tag(), KeyCode::parse("Otter Lamp 49 River").unwrap().tag());
    assert!(CodeHash::from_hex("ab").is_err());
    assert!(CodeHash::from_hex(&"g".repeat(64)).is_err());
    let expected = Sha256::new()
        .chain_update(b"yori key code\0")
        .chain_update([7; 16])
        .chain_update(b"otter-lamp-49-river")
        .finalize();
    assert_eq!(code.verifier(&salt).bytes()[..], expected[..]);
    assert_eq!(Salt::from_hex(&salt.to_hex()).unwrap(), salt);
    assert!(Salt::from_hex("00").is_err());
    assert_ne!(Salt::generate().unwrap(), Salt::generate().unwrap());
}

#[test]
fn a_proof_holds_only_for_its_code_and_its_session() {
    let (code, other) = (KeyCode::parse("otter-lamp-49-river").unwrap(), KeyCode::generate().unwrap());
    let (here, elsewhere) = ([7u8; 32], [8u8; 32]);
    let salt = Salt([3; 16]);
    let p = proof(&here, &code.verifier(&salt));
    assert!(proves(&p, &here, &code.verifier(&salt)));
    assert!(!proves(&p, &elsewhere, &code.verifier(&salt)), "another TLS session");
    assert!(!proves(&p, &here, &other.verifier(&salt)), "another code");
    assert!(!proves(&p, &here, &code.verifier(&Salt([4; 16]))), "another invite's salt");
    let mut flipped = p;
    flipped[31] ^= 1;
    assert!(!proves(&flipped, &here, &code.verifier(&salt)));
}
