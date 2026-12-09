//! The port a machine listens at, the protocols a handshake agrees on
//! (ALPN), the close codes, and the labels a listener derives under.
//! 0.1.1 keeps those labels private: its own module's tests check them
//! against legacy's.

use super::{bytes, golden};
use crate::legacy::quic::{
    ALPN, ALPN_MOVABLE, ALPN_MOVE, ALPN_PAIR, BROKEN, BUSY, IDS_LABEL, NO_SUCH_SESSION, PORT, REFUSED, RESET_LABEL,
    RESTARTING,
};
use yori_golden::listed;

const CONSTANTS_FILE: &str = "quic/constants.txt";

#[test]
fn legacy_holds_the_alpn_names_and_close_codes() {
    assert_eq!(String::from_utf8(golden().read(CONSTANTS_FILE)).expect("text"), constants(), "legacy says otherwise");
}

#[test]
fn release_agrees_on_the_alpn_names_and_close_codes() {
    let release = [crate::quic::ALPN, crate::quic::ALPN_PAIR, crate::quic::ALPN_MOVE, crate::quic::ALPN_MOVABLE];
    assert_eq!(release, [ALPN, ALPN_PAIR, ALPN_MOVE, ALPN_MOVABLE], "0.1.1 names its protocols otherwise");
    let codes = [crate::quic::REFUSED, crate::quic::BUSY, crate::quic::RESTARTING, crate::quic::BROKEN];
    assert_eq!(codes, [REFUSED, BUSY, RESTARTING, BROKEN], "0.1.1 closes with other codes");
    assert_eq!(crate::quic::ended::NO_SUCH_SESSION, NO_SUCH_SESSION, "0.1.1 closes with another code");
    assert_eq!(crate::quic::PORT, PORT, "0.1.1 listens at another port");
    golden().check(CONSTANTS_FILE, constants().as_bytes());
}

/// Legacy's, as the golden file keeps them.
fn constants() -> String {
    listed(&[
        ("PORT", PORT.to_string()),
        ("ALPN", bytes(ALPN)),
        ("ALPN_PAIR", bytes(ALPN_PAIR)),
        ("ALPN_MOVE", bytes(ALPN_MOVE)),
        ("ALPN_MOVABLE", bytes(ALPN_MOVABLE)),
        ("REFUSED", REFUSED.to_string()),
        ("BUSY", BUSY.to_string()),
        ("RESTARTING", RESTARTING.to_string()),
        ("BROKEN", BROKEN.to_string()),
        ("NO_SUCH_SESSION", NO_SUCH_SESSION.to_string()),
        ("RESET_LABEL", bytes(RESET_LABEL)),
        ("IDS_LABEL", bytes(IDS_LABEL)),
    ])
}
