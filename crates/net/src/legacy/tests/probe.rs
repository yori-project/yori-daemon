//! The probes on a direct path: an id, and a ping and a pong from each
//! end, made from fixed exported secrets, and the constants and labels
//! they are made with.
//! 0.1.1 keeps its constants private: its own module's tests check them
//! against legacy's and capture [`CONSTANTS_FILE`].

use super::{bytes, golden};
use crate::legacy::relay::direct::probe::{
    Challenge, End, Exported, ID_LABEL, ID_SAID, KEY_LABEL, Kind, MARK, SIZE, Way, read,
};
use yori_golden::listed;

/// The probe constants, as [`constants`] lists them.
pub(crate) const CONSTANTS_FILE: &str = "direct/probe/constants.txt";

const ID_FILE: &str = "direct/probe/id.bin";

/// Each probe's file, its kind, and the end that sends it: every kind
/// from either end, so a kind's byte is never its end's in all of them.
const PROBES: [(&str, Kind, End); 4] = [
    ("direct/probe/ping-from-dialer.bin", Kind::Ping, End::Dialer),
    ("direct/probe/pong-from-listener.bin", Kind::Pong, End::Listener),
    ("direct/probe/ping-from-listener.bin", Kind::Ping, End::Listener),
    ("direct/probe/pong-from-dialer.bin", Kind::Pong, End::Dialer),
];

/// The way the probes go: the dialer's socket 11 to the listener's one.
const WAY: Way = Way { from: End::Dialer, sending: 11, receiving: 0 };

const CHALLENGE: Challenge = Challenge([4; 16]);

#[test]
fn legacy_holds_the_probe_constants() {
    assert_eq!(String::from_utf8(golden().read(CONSTANTS_FILE)).expect("text"), constants(), "legacy says otherwise");
}

#[test]
fn legacy_holds_a_probe_id_and_every_probe() {
    let golden = golden();
    let exported = exported();
    let id = exported.ids.id(WAY);
    assert_eq!(id.0.as_slice(), golden.read(ID_FILE), "legacy makes another id");
    for (file, kind, from) in PROBES {
        let kept = golden.read(file);
        assert_eq!(exported.key.make(kind, id, CHALLENGE, from).as_slice(), kept, "{file}: legacy makes otherwise");
        let probe = read(&kept).expect(file);
        assert_eq!((probe.kind, probe.id, probe.challenge), (kind, id, CHALLENGE), "{file}: legacy reads otherwise");
        assert!(exported.key.made(&probe, from), "{file}: legacy doesn't take its tag");
    }
}

#[test]
fn release_agrees_on_a_probe_id_and_every_probe() {
    use crate::relay::direct::probe as release;
    let golden = golden();
    let (legacy, made) = (exported(), release::Exported::from_secrets(&KEY, &IDS));
    let way = release::Way { from: release::End::Dialer, sending: WAY.sending, receiving: WAY.receiving };
    let id = made.ids.id(way);
    assert_eq!(id.0, legacy.ids.id(WAY).0, "0.1.1 makes another id");
    golden.check(ID_FILE, &id.0);
    let kinds = [
        (release::Kind::Ping, release::End::Dialer),
        (release::Kind::Pong, release::End::Listener),
        (release::Kind::Ping, release::End::Listener),
        (release::Kind::Pong, release::End::Dialer),
    ];
    for ((file, kind, from), (release_kind, release_from)) in PROBES.into_iter().zip(kinds) {
        let probe = made.key.make(release_kind, id, release::Challenge(CHALLENGE.0), release_from);
        let legacy_probe = legacy.key.make(kind, legacy.ids.id(WAY), CHALLENGE, from);
        assert_eq!(probe, legacy_probe, "{file}: 0.1.1 makes otherwise");
        golden.check(file, &probe);
    }
}

/// The secrets the probe key and the id key are made from.
const KEY: [u8; 32] = [7; 32];
const IDS: [u8; 32] = [9; 32];

fn exported() -> Exported {
    Exported::from_secrets(&KEY, &IDS)
}

/// Legacy's, as [`CONSTANTS_FILE`] keeps them.
pub(crate) fn constants() -> String {
    listed(&[
        ("SIZE", SIZE.to_string()),
        ("MARK", bytes(&MARK)),
        ("KEY_LABEL", bytes(KEY_LABEL)),
        ("ID_LABEL", bytes(ID_LABEL)),
        ("ID_SAID", bytes(ID_SAID)),
    ])
}
