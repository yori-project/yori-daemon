//! Tests of where a server's static Linux build comes from: the one
//! `YORI_SERVER_BUILD` names must say the run's version, and an end that
//! makes none (the app's) refuses when the variable is unset.

use super::*;

const RUNS_VERSION: &str = "0.4.11+0ae30c8.local";

#[test]
fn a_named_build_of_another_version_is_refused() {
    let bin = build_saying("named-other", "0.4.10+1bf41d9.local");
    let refused = server_build_saying(Some(&bin), RUNS_VERSION, None).unwrap_err().to_string();
    assert!(refused.contains(SERVER_BUILD_VAR) && refused.contains("doesn't say version"), "{refused}");
    assert!(refused.contains(RUNS_VERSION), "{refused}");
    let _ = std::fs::remove_file(&bin);
}

#[test]
fn a_named_build_of_the_runs_version_is_used() {
    let bin = build_saying("named-same", RUNS_VERSION);
    assert_eq!(server_build_saying(Some(&bin), RUNS_VERSION, None).unwrap(), bin);
    let _ = std::fs::remove_file(&bin);
}

#[test]
fn a_named_build_that_isnt_a_file_is_refused() {
    let missing = std::env::temp_dir().join(format!("yori-no-server-build-{}", std::process::id()));
    let refused = server_build_saying(Some(&missing), RUNS_VERSION, None).unwrap_err().to_string();
    assert!(refused.contains("isn't a file"), "{refused}");
}

#[test]
fn with_the_variable_unset_an_end_that_makes_none_refuses() {
    let refused = server_build_saying(None, RUNS_VERSION, None).unwrap_err().to_string();
    assert!(refused.contains(&format!("{SERVER_BUILD_VAR} is unset")), "{refused}");
    assert!(refused.contains(RUNS_VERSION), "{refused}");
}

/// A file in the temp folder that holds `version` among other bytes, as a
/// build holds its version.
fn build_saying(name: &str, version: &str) -> PathBuf {
    let bin = std::env::temp_dir().join(format!("yori-server-build-{name}-{}", std::process::id()));
    std::fs::write(&bin, format!("\x7fELF..yori {version}..")).unwrap();
    bin
}
