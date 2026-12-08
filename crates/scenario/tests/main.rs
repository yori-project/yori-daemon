//! Every integration test of the scenario harness's core, as one test
//! binary: each file here is a module of it (docs/engineering/testing.md,
//! "One test binary for each crate"). A test binary links the whole crate
//! and everything it depends on, so a binary for each file was that many
//! links of the same code. A new file is a new `mod` line here; without it
//! the file isn't built. The ends test the core through their own kinds of
//! machine and person (`crates/daemon-scenarios`, the app's `yori-app-scenarios`).

mod net;
mod watchdog;

/// Every test file `.config/nextest.toml`'s heavy-test filters name for
/// this crate (`test(/^(watchdog)::/)`, `test(/^(net)::/)`) is a module
/// here (`yori_scenario::crate_checks::heavy_tests`).
#[test]
fn the_heavy_tests_filters_name_files_that_exist() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = std::fs::read_to_string(here.join("../../.config/nextest.toml")).unwrap();
    let named = yori_scenario::crate_checks::heavy_tests::heavy_test_files(&config, "yori-scenario").unwrap();
    assert_eq!(named, ["net", "watchdog"], "the files whose tests take two slots");
    for name in named {
        assert!(here.join(format!("tests/{name}.rs")).is_file(), "tests/{name}.rs is named in .config/nextest.toml");
    }
}
