//! One build (docs/engineering/testing.md, "One build"), checked once for
//! the whole workspace: its plain build gives every crate the features its
//! test build does.

use std::path::Path;
use std::process::{Command, Stdio};

/// One build (docs/engineering/testing.md): the workspace's own build
/// (`cargo build --workspace --bin yori`, the runner's and the tests'
/// way) gives every crate it builds the features the workspace's test
/// build (`just check`'s) gives it, so the two share every artifact.
/// A dev-dependency that turns on a feature of a crate the binaries
/// use would split them again, every crate on it built twice: ask for
/// that feature in this crate's `[dependencies]` too (the app's crates' in
/// the app's end's).
#[test]
fn the_workspace_builds_its_crates_with_the_test_builds_features() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let features = |edges: &str| -> std::collections::BTreeSet<String> {
        let out = Command::new(&cargo)
            .args(["tree", "--locked", "--offline", "--workspace", "--prefix", "none", "-f", "{p} [{f}]", "-e"])
            .arg(edges)
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "cargo tree: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim_end_matches(" (*)").to_string())
            .filter(|l| !l.is_empty())
            .collect()
    };
    let build = features("normal,build");
    let test = features("normal,build,dev");
    let split: Vec<&String> = build.difference(&test).collect();
    assert!(
        split.is_empty(),
        "the workspace's build gives these crates other features than its test build: {split:#?}; \
         the test build's are {:#?}",
        split
            .iter()
            .filter_map(|b| b.split(" [").next())
            .flat_map(|p| test.iter().filter(move |t| t.starts_with(&format!("{p} ["))))
            .collect::<Vec<_>>()
    );
}
