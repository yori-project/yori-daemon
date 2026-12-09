//! What a pairing derives from its TLS session: the labels, the refusals
//! a joiner reads, and the commitment and code made from fixed keys,
//! exported value and nonces.

use super::trust_file::{LAPTOP, STUDIO};
use super::{bytes, golden};
use crate::key::PublicKey;
use crate::legacy::pair::{
    CODE_LABEL, COMMIT_LABEL, EXPORTED, EXPORTER_LABEL, JOIN_AT_WINDOW, MAX_MESSAGE, NO_WINDOW, Nonce, Session,
    VERSION, code, commitment,
};
use crate::secret::Secret;
use yori_golden::listed;

const CONSTANTS_FILE: &str = "pair/constants.txt";
const COMMITMENT_FILE: &str = "pair/commitment.bin";
const CODE_FILE: &str = "pair/code.txt";

const EXPORTED_VALUE: [u8; EXPORTED] = [3; EXPORTED];
const DIALER_NONCE: [u8; 32] = [8; 32];
const ACCEPTER_NONCE: [u8; 32] = [9; 32];

#[test]
fn legacy_holds_the_pairing_constants() {
    assert_eq!(String::from_utf8(golden().read(CONSTANTS_FILE)).expect("text"), constants(), "legacy says otherwise");
}

#[test]
fn legacy_holds_a_commitment_and_a_code() {
    let golden = golden();
    let session = session();
    assert_eq!(commitment(&session, &Nonce(DIALER_NONCE)).as_slice(), golden.read(COMMITMENT_FILE));
    let made = code(&session, &Nonce(DIALER_NONCE), &Nonce(ACCEPTER_NONCE));
    assert_eq!(made.digits().as_bytes(), golden.read(CODE_FILE), "legacy shows another code");
}

#[test]
fn release_agrees_on_the_pairing_constants() {
    let labels = [crate::pair::EXPORTER_LABEL, crate::pair::COMMIT_LABEL, crate::pair::CODE_LABEL];
    assert_eq!(labels, [EXPORTER_LABEL, COMMIT_LABEL, CODE_LABEL], "0.1.1 labels otherwise");
    let sizes = [crate::pair::EXPORTED, crate::pair::MAX_MESSAGE];
    assert_eq!(sizes, [EXPORTED, MAX_MESSAGE], "0.1.1 sizes otherwise");
    assert_eq!(crate::pair::VERSION, VERSION, "0.1.1 pairs at another version");
    let refusals = [crate::pair::NO_WINDOW, crate::pair::JOIN_AT_WINDOW];
    assert_eq!(refusals, [NO_WINDOW, JOIN_AT_WINDOW], "0.1.1 refuses a join in other words");
    golden().check(CONSTANTS_FILE, constants().as_bytes());
}

#[test]
fn release_agrees_on_a_commitment_and_a_code() {
    let golden = golden();
    let (dialer, accepter) = (PublicKey::parse(LAPTOP).expect("a key"), PublicKey::parse(STUDIO).expect("a key"));
    let release = crate::pair::Session::new(dialer, accepter, Secret::new(EXPORTED_VALUE)).expect("a session");
    let (dialer_nonce, accepter_nonce) = (Secret::new(DIALER_NONCE), Secret::new(ACCEPTER_NONCE));
    let made = crate::pair::commitment(&release, &dialer_nonce);
    assert_eq!(made, commitment(&session(), &Nonce(DIALER_NONCE)), "0.1.1 commits otherwise");
    golden.check(COMMITMENT_FILE, &made);
    let shown = crate::pair::code(&release, &dialer_nonce, &accepter_nonce).digits();
    assert_eq!(shown, code(&session(), &Nonce(DIALER_NONCE), &Nonce(ACCEPTER_NONCE)).digits());
    golden.check(CODE_FILE, shown.as_bytes());
}

fn session() -> Session {
    let key = |text: &str| *PublicKey::parse(text).expect("a key").as_bytes();
    Session { dialer: key(LAPTOP), accepter: key(STUDIO), exported: EXPORTED_VALUE }
}

/// Legacy's, as the golden file keeps them.
fn constants() -> String {
    listed(&[
        ("VERSION", VERSION.to_string()),
        ("MAX_MESSAGE", MAX_MESSAGE.to_string()),
        ("EXPORTED", EXPORTED.to_string()),
        ("EXPORTER_LABEL", bytes(EXPORTER_LABEL)),
        ("COMMIT_LABEL", bytes(COMMIT_LABEL)),
        ("CODE_LABEL", bytes(CODE_LABEL)),
        ("NO_WINDOW", NO_WINDOW.to_string()),
        ("JOIN_AT_WINDOW", JOIN_AT_WINDOW.to_string()),
    ])
}
