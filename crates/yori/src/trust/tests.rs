//! What a `[y/N]` takes as yes, what `yori trust add` reads from stdin, and how times are shown.

use super::*;

#[test]
fn only_y_is_yes() {
    assert!(is_yes("y\n") && is_yes(" y "));
    for no in ["Y", "yes", "", "n", "yy", "\n"] {
        assert!(!is_yes(no), "{no:?}");
    }
}

#[test]
fn trust_add_reads_what_is_dash_from_stdin_key_first() {
    let mut both = std::io::Cursor::new(b"KEY\nstudio name\n".to_vec());
    assert_eq!(from_stdin("-".into(), "-".into(), &mut both).unwrap(), ("KEY".into(), "studio name".into()));
    let mut name = std::io::Cursor::new(b"laptop\r\n".to_vec());
    assert_eq!(from_stdin("K".into(), "-".into(), &mut name).unwrap(), ("K".into(), "laptop".into()));
    let mut none = std::io::Cursor::new(Vec::new());
    assert!(from_stdin("-".into(), "x".into(), &mut none).is_err());
    assert_eq!(listening_port(&["[::]:4710".into()]), Some(4710));
    assert_eq!(listening_port(&["127.0.0.1:52011".into()]), Some(52011));
    assert_eq!(listening_port(&[]), None);
}

#[test]
fn times_are_shown_as_utc_dates() {
    assert_eq!(when(0), "1970-01-01 00:00");
    assert_eq!(when(1_793_862_925), "2026-11-05 07:15");
    assert_eq!(when(951_782_400), "2000-02-29 00:00");
}

/// A machine's key as `yori key` shows it: a fixed key, so its golden
/// output is fixed.
fn studio_key() -> KeyInfo {
    let key = PublicKey::parse("zf5zmbc4nxbynyuujcr5zqj4lhjzqk73zgi7rwuuwsgjqmxami7q").unwrap();
    KeyInfo { name: "studio".into(), fingerprint: key.fingerprint(), key: *key.as_bytes() }
}

/// `yori key --json`, which `yori connect` reads from another machine's
/// `yori`.
#[test]
fn release_prints_its_key_as_json() {
    let printed = crate::golden::text([key_json(&studio_key()).unwrap().to_string()]);
    crate::golden::folder().check("cli/key.json", &printed);
}

/// `yori trust add --json`, which `yori connect` reads from another
/// machine's `yori`: of a machine that listens, and of one that doesn't.
#[test]
fn release_prints_a_trusted_device_as_json() {
    let device: TrustedDevice = yori_golden::sample();
    let mut net: NetStatus = yori_golden::sample();
    net.listening = vec!["[::]:4710".into()];
    net.not_listening = None;
    let listening = added_json(&studio_key(), &net, &device).unwrap().to_string();
    net.listening = Vec::new();
    net.not_listening = Some("listening is off in config.toml".into());
    let not_listening = added_json(&studio_key(), &net, &device).unwrap().to_string();
    crate::golden::folder().check("cli/trust-add.json", &crate::golden::text([listening, not_listening]));
}
