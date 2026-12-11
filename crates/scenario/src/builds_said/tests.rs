//! Telling which build a daemon runs from what `yori` says.

use super::*;

const VERSION: &str = "yori 0.1.3 (a1b2c3d)\nbuild 1a2b3c4d5e6f\n";

fn holders(daemon_build: &str) -> String {
    format!("daemon 0.1.3 (build {daemon_build}) (pid 7)\nholder 1a2b3c4d5e6f (pid 8): 1 terminal(s)\n")
}

#[test]
fn the_build_line_is_read_after_the_version_whatever_follows() {
    assert_eq!(build_line(VERSION), BuildLine::Said("1a2b3c4d5e6f".into()));
    let with_news = format!("{VERSION}Yori 0.1.4 is out (this machine runs 0.1.3): yori update\n");
    assert_eq!(build_line(&with_news), BuildLine::Said("1a2b3c4d5e6f".into()));
    let unknown = "yori 0.1.3 (a1b2c3d)\nbuild unknown: reading /h/.local/bin/yori: denied\n";
    assert_eq!(build_line(unknown), BuildLine::Unknown("reading /h/.local/bin/yori: denied".into()));
    assert_eq!(build_line("yori 0.1.2 (8eca153)\n"), BuildLine::Absent);
}

#[test]
fn a_daemon_runs_the_build_only_when_its_own_line_names_it() {
    assert_eq!(daemon_runs_the_build(VERSION, &holders("1a2b3c4d5e6f")).unwrap(), Checked::ByItsDaemon);
    // Another build: a holder of the build named is not the daemon.
    let other = daemon_runs_the_build(VERSION, &holders("ffffffffffff")).unwrap_err().to_string();
    assert!(other.contains("isn't running build 1a2b3c4d5e6f"), "{other}");
    let unknown = "yori 0.1.3 (a1b2c3d)\nbuild unknown: denied\n";
    assert!(daemon_runs_the_build(unknown, &holders("1a2b3c4d5e6f")).is_err(), "a build it can't say is no build");
}

#[test]
fn a_build_that_says_none_is_checked_by_its_sha_256_alone() {
    let before_0_1_3 = "yori 0.1.2 (8eca153)\n";
    assert_eq!(daemon_runs_the_build(before_0_1_3, &holders("ffffffffffff")).unwrap(), Checked::BySha256Alone);
}
