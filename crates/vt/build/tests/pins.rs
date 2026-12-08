use super::*;

const COMMIT: &str = "83fb95624b0439ee660c2679b43b38c8b63769cd";
const SHA: &str = "1cbe9df9f27e6b78d14ccbca43b6703a404ef79ef1c463de901d7f088d4e2026";

fn pins(text: &str) -> Result<Pins, String> {
    Pins::from_file(&PinsFile::parse(text.to_string(), "pins.env".to_string()))
}

fn full() -> String {
    format!("# a comment\nGHOSTTY_COMMIT={COMMIT}\nGHOSTTY_TREE_SHA256={SHA}\n")
}

#[test]
fn every_pin_is_read() {
    let read = pins(&full()).unwrap();
    assert_eq!(read.ghostty_commit, COMMIT);
    assert_eq!(read.ghostty_tree_sha256, SHA);
}

#[test]
fn a_missing_pin_is_named() {
    let text = full().replace(&format!("GHOSTTY_TREE_SHA256={SHA}\n"), "");
    assert_eq!(pins(&text).err().unwrap(), "pins.env pins no GHOSTTY_TREE_SHA256");
}

#[test]
fn a_short_or_uppercase_commit_is_refused() {
    let short = full().replace(COMMIT, "83fb956");
    assert!(pins(&short).err().unwrap().contains("not 40 lowercase hex digits"), "a short commit");
    let upper = full().replace(COMMIT, &COMMIT.to_uppercase());
    assert!(pins(&upper).is_err(), "an uppercase commit");
}
