//! `yori` found by name in everything a daemon starts, on a machine whose own
//! `PATH` has none.

use crate::support::eventually_blocking;
use crate::support::machine::{Machine, WAIT, start, text};

#[test]
fn a_terminal_its_helper_and_an_exec_find_this_homes_yori() {
    let m = Machine::start();
    let ours = m.home.join("bin/yori").display().to_string();
    assert_eq!(
        std::fs::read_link(&ours).unwrap(),
        std::fs::canonicalize(env!("CARGO_BIN_EXE_yori")).unwrap(),
        "the link leads to what the daemon was started as, not to its private copy"
    );

    let address = start(
        &m,
        "echo terminal=$(command -v yori); \
         yori run --name helper -- /bin/sh -c 'echo helper=$(command -v yori); cat'; cat",
    );
    let shows = |address: &str, want: String| {
        eventually_blocking(WAIT, || {
            let screen = text(&m.yori(&["read", address]).stdout);
            if screen.contains(&want) { Ok(()) } else { Err(screen) }
        })
        .unwrap_or_else(|screen| panic!("no {want} in {address}: {screen}"));
    };
    shows(&address, format!("terminal={ours}"));
    let session = address.split('/').next().unwrap();
    shows(&format!("{session}/helper"), format!("helper={ours}"));

    let exec = m.yori(&["exec", "--", "/bin/sh", "-c", "command -v yori"]);
    // Its holder goes with its last terminal, as other machines' tests end.
    let ended = m.yori(&["kill", "--all", session]);
    assert!(ended.status.success(), "{}", text(&ended.stderr));
    assert_eq!(text(&exec.stdout).trim(), ours, "{}", text(&exec.stderr));
}
