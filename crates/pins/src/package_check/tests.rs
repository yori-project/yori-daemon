use super::*;

const PACKAGED: [&str; 12] = [
    "Cargo.toml",
    "build.rs",
    "build/pins.rs",
    "pins.env",
    "zig.env",
    "src/lib.rs",
    "src/ffi.rs",
    "tests/main.rs",
    "README.md",
    "THIRD_PARTY_NOTICES.md",
    "LICENSE-MIT",
    "LICENSE-APACHE",
];

#[test]
fn what_the_build_reads_passes() {
    refuse_missing_or_ghostty(&PACKAGED).unwrap();
}

#[test]
fn a_missing_file_is_named() {
    let without: Vec<&str> = PACKAGED.iter().copied().filter(|f| *f != "pins.env").collect();
    assert_eq!(refuse_missing_or_ghostty(&without).unwrap_err(), "yori-vt's package has no pins.env");
    let without: Vec<&str> = PACKAGED.iter().copied().filter(|f| *f != "zig.env").collect();
    assert_eq!(refuse_missing_or_ghostty(&without).unwrap_err(), "yori-vt's package has no zig.env");
    let without: Vec<&str> = PACKAGED.iter().copied().filter(|f| !f.starts_with("build/")).collect();
    assert!(refuse_missing_or_ghostty(&without).is_err());
}

#[test]
fn ghostty_source_is_refused() {
    for ghostty in ["vendor/ghostty/LICENSE", "src/terminal/Screen.zig", "build.zig.zon"] {
        let with: Vec<&str> = PACKAGED.iter().copied().chain([ghostty]).collect();
        assert!(refuse_missing_or_ghostty(&with).unwrap_err().contains(ghostty), "{ghostty}");
    }
}
