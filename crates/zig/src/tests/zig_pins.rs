use super::*;

const SHA: &str = "1cbe9df9f27e6b78d14ccbca43b6703a404ef79ef1c463de901d7f088d4e2026";

fn zig_pins(text: &str) -> Result<ZigPins, String> {
    ZigPins::from_file(PinsFile::parse(text.to_string(), "zig.env".to_string()))
}

#[test]
fn the_version_and_each_systems_sha256_are_read() {
    let read = zig_pins(&format!("ZIG_VERSION=0.17.0\nZIG_SHA256_X86_64_LINUX={SHA}\n")).unwrap();
    assert_eq!(read.version, "0.17.0");
    assert_eq!(read.sha256("ZIG_SHA256_X86_64_LINUX").unwrap(), SHA);
}

#[test]
fn a_missing_version_or_systems_sha256_is_named() {
    assert_eq!(zig_pins("# no version\n").err().unwrap(), "zig.env pins no ZIG_VERSION");
    let read = zig_pins("ZIG_VERSION=0.17.0\n").unwrap();
    assert_eq!(read.sha256("ZIG_SHA256_AARCH64_MACOS").err().unwrap(), "zig.env pins no ZIG_SHA256_AARCH64_MACOS");
}
