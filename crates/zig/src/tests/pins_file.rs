use super::*;

const SHA: &str = "1cbe9df9f27e6b78d14ccbca43b6703a404ef79ef1c463de901d7f088d4e2026";

fn file(text: &str) -> PinsFile {
    PinsFile::parse(text.to_string(), "zig.env".to_string())
}

#[test]
fn a_value_is_read_past_comments() {
    let pins = file("# a comment\nZIG_VERSION=0.17.0\n");
    assert_eq!(pins.value("ZIG_VERSION").unwrap(), "0.17.0");
}

#[test]
fn a_missing_key_is_named() {
    assert_eq!(file("ZIG_VERSION=0.17.0\n").value("ZIG_SHA").err().unwrap(), "zig.env pins no ZIG_SHA");
}

#[test]
fn unset_counts_as_missing() {
    assert_eq!(file("ZIG_VERSION=UNSET\n").value("ZIG_VERSION").err().unwrap(), "zig.env pins no ZIG_VERSION");
}

#[test]
fn the_last_of_two_lines_wins() {
    let pins = file("ZIG_VERSION=0.17.0\nZIG_VERSION=0.18.0\n");
    assert_eq!(pins.value("ZIG_VERSION").unwrap(), "0.18.0");
}

#[test]
fn a_key_is_matched_whole() {
    let pins = file("ZIG_VERSION=0.17.0\nZIG_VERSION_OLD=0.16.0\n");
    assert_eq!(pins.value("ZIG_VERSION").unwrap(), "0.17.0");
}

#[test]
fn a_hex_value_has_its_length_in_lowercase_digits() {
    let pins = file(&format!("GOOD={SHA}\nSHORT=1cbe9df\nUPPER={}\n", SHA.to_uppercase()));
    assert_eq!(pins.hex("GOOD", 64).unwrap(), SHA);
    assert_eq!(pins.hex("SHORT", 64).err().unwrap(), "zig.env's SHORT is 1cbe9df, not 64 lowercase hex digits");
    assert!(pins.hex("UPPER", 64).is_err(), "uppercase digits");
}
