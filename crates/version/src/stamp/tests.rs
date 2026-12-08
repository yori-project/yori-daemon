use super::*;

#[test]
fn a_build_the_release_pipeline_made_says_its_version_and_commit() {
    assert_eq!(stamped("0.1.0", Some("a1b2c3d"), Some("v0.1.0")).unwrap(), "0.1.0+a1b2c3d");
    assert_eq!(stamped("0.1.0", Some("a1b2c3d"), Some("0.1.0")).unwrap(), "0.1.0+a1b2c3d");
}

#[test]
fn any_other_build_is_a_local_one() {
    assert_eq!(stamped("0.1.0", Some("a1b2c3d"), None).unwrap(), "0.1.0+a1b2c3d.local");
    assert_eq!(stamped("0.1.0", None, None).unwrap(), "0.1.0+unknown.local");
}

#[test]
fn a_release_of_another_version_or_of_no_commit_is_refused() {
    let other = stamped("0.1.0", Some("a1b2c3d"), Some("v0.1.1")).unwrap_err();
    assert_eq!(other, "YORI_RELEASE is 0.1.1, but the package's version is 0.1.0: tag the version in Cargo.toml");
    let unknown = stamped("0.1.0", None, Some("v0.1.0")).unwrap_err();
    assert_eq!(unknown, "a release is built from a git checkout (or with YORI_COMMIT set)");
}

#[test]
fn a_commit_given_is_its_first_seven_digits_in_lower_case() {
    assert_eq!(short("A1B2C3D4E5F6").unwrap(), "a1b2c3d");
    assert_eq!(short("xyz").unwrap_err(), "YORI_COMMIT must be a commit's hex digits");
}

#[test]
fn what_a_build_stamps_reads_back_as_the_version_it_says() {
    let stamp = stamped("0.1.0", Some("a1b2c3d"), Some("v0.1.0")).unwrap();
    assert_eq!(crate::Version::parse(&stamp).shown(), "0.1.0 (a1b2c3d)");
    let stamp = stamped("0.1.0", Some("a1b2c3d"), None).unwrap();
    assert_eq!(crate::Version::parse(&stamp).shown(), "0.1.0 (a1b2c3d, local build)");
}

#[test]
fn a_build_says_the_version_of_the_package_it_stamps_never_this_crates() {
    let package = |name: &str| match name {
        "CARGO_PKG_VERSION" => Some("7.8.9".to_string()),
        "YORI_COMMIT" => Some("A1B2C3D4E5".to_string()),
        _ => None,
    };
    assert_ne!(env!("CARGO_PKG_VERSION"), "7.8.9", "the package stamped must be another than this crate");
    let lines = stamp_lines(&package).unwrap();
    assert_eq!(lines.last().unwrap(), "cargo:rustc-env=YORI_VERSION=7.8.9+a1b2c3d.local");
}

#[test]
fn a_checkout_is_watched_so_a_new_commit_stamps_again() {
    let package = |name: &str| match name {
        "CARGO_PKG_VERSION" => Some("7.8.9".to_string()),
        "CARGO_MANIFEST_DIR" => Some(env!("CARGO_MANIFEST_DIR").to_string()),
        _ => None,
    };
    let lines = stamp_lines(&package).unwrap();
    assert!(
        lines.iter().any(|line| line.starts_with("cargo:rerun-if-changed=") && line.ends_with("HEAD")),
        "{lines:?}"
    );
    let stamp = lines.last().unwrap().strip_prefix("cargo:rustc-env=YORI_VERSION=7.8.9+").unwrap();
    assert!(stamp.ends_with(".local") && stamp.len() == "a1b2c3d.local".len(), "{stamp}");
}
