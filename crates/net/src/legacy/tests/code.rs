//! Key codes: what a typed code is hashed as, its verifier, tag and
//! proof, a decoy salt, made from fixed inputs, and 0.1.1's word list.

use super::{bytes, golden, hex};
use crate::legacy::code::{
    DECOY_SALT_LABEL, EXPORTER_LABEL, HASH_LABEL, PROOF_LABEL, TAG_LABEL, WORD_COUNT, canonical, decoy_salt, proof,
    tag, verifier,
};
use yori_golden::listed;

const DERIVED_FILE: &str = "code/derived.txt";
const WORDS_FILE: &str = "code/words.txt";

/// A code as someone might type it.
const TYPED: &str = "  Otter LAMP 49-river ";
const SALT: [u8; 16] = [5; 16];
const EXPORTED: [u8; 32] = [6; 32];
const DECOYS: [u8; 32] = [7; 32];

#[test]
fn legacy_holds_what_a_key_code_derives() {
    assert_eq!(String::from_utf8(golden().read(DERIVED_FILE)).expect("text"), derived(), "legacy derives otherwise");
}

#[test]
fn legacy_holds_the_word_list() {
    let kept = String::from_utf8(golden().read(WORDS_FILE)).expect("text");
    let words: Vec<&str> = kept.lines().collect();
    assert_eq!(words.len(), WORD_COUNT, "0.1.1's list has {WORD_COUNT} words");
    assert!(canonical(TYPED).split('-').filter(|part| part.len() > 2).all(|word| words.contains(&word)));
}

#[test]
fn release_agrees_on_what_a_key_code_derives() {
    let code = crate::code::KeyCode::parse(TYPED).expect("a key code");
    assert_eq!(code.expose(), canonical(TYPED), "0.1.1 hashes a typed code as other text");
    let salt = crate::code::Salt(SALT);
    let made = code.verifier(&salt);
    let legacy = verifier(&canonical(TYPED), &SALT);
    assert_eq!(made.to_hex().expose(), &hex(&legacy), "0.1.1 makes another verifier");
    assert_eq!(code.tag(), tag(&canonical(TYPED)), "0.1.1 makes another tag");
    assert_eq!(crate::code::proof(&EXPORTED, &made), proof(&EXPORTED, &legacy), "0.1.1 proves otherwise");
    let decoys = crate::code::Decoys::from_secret(&hex(&DECOYS)).expect("a decoy secret");
    assert_eq!(decoys.salt(code.tag()).0, decoy_salt(&DECOYS, code.tag()), "0.1.1 gives another decoy salt");
    assert_eq!(crate::code::EXPORTER_LABEL, EXPORTER_LABEL, "0.1.1 exports a proof's value otherwise");
    assert_eq!(crate::code::WORD_COUNT, WORD_COUNT);
    golden().check(DERIVED_FILE, derived().as_bytes());
}

#[test]
fn release_keeps_the_word_list() {
    let words: String = crate::code::words().iter().map(|word| format!("{word}\n")).collect();
    golden().check(WORDS_FILE, words.as_bytes());
}

/// Legacy's labels, and what it derives from the fixed inputs.
fn derived() -> String {
    let code = canonical(TYPED);
    let verifier = verifier(&code, &SALT);
    let tag = tag(&code);
    listed(&[
        ("HASH_LABEL", bytes(HASH_LABEL)),
        ("TAG_LABEL", bytes(TAG_LABEL)),
        ("PROOF_LABEL", bytes(PROOF_LABEL)),
        ("EXPORTER_LABEL", bytes(EXPORTER_LABEL)),
        ("DECOY_SALT_LABEL", bytes(DECOY_SALT_LABEL)),
        ("typed", format!("{TYPED:?}")),
        ("canonical", code),
        ("verifier", hex(&verifier)),
        ("tag", format!("{tag:04x}")),
        ("proof", hex(&proof(&EXPORTED, &verifier))),
        ("decoy_salt", hex(&decoy_salt(&DECOYS, tag))),
    ])
}
