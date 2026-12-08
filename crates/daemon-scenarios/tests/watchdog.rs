//! A harness that dies mid-run leaves nothing behind, with
//! the daemon's end's kinds (`yori_scenario::killed_harness`): an
//! in-process machine, whose terminals' programs and the CLI person's
//! window go; and the run's relay, the relay program, which goes too.

use crate::as_the_daemons_end;
use yori_daemon_scenarios::{InProcessMachines as _, WithRelay as _};
use yori_scenario::World;
use yori_scenario::killed_harness::{self, busy, every_mode, killed_mid_run};

const HARNESS: &str = "watchdog::harness_to_be_killed";

#[test]
fn a_harness_with_only_in_process_machines_killed_mid_run_leaves_nothing_behind() {
    killed_mid_run(HARNESS, "in-process", |ready| {
        vec![
            ("the shell in its terminal", ready.pid("program")),
            ("the watchdog", ready.pid("watchdog")),
            ("bob's `yori attach`", ready.pid("cli")),
        ]
    });
}

#[test]
fn a_harness_with_a_relay_killed_mid_run_leaves_no_relay_behind() {
    killed_mid_run(HARNESS, "relay", |ready| {
        vec![
            ("the shell in its terminal", ready.pid("program")),
            ("the watchdog", ready.pid("watchdog")),
            ("the daemon", ready.pid("daemon")),
            ("the run's relay", ready.pid("relay")),
        ]
    });
}

/// The harness that gets killed. Does nothing unless a test above runs it.
#[test]
#[ignore = "run only by the tests above"]
fn harness_to_be_killed() {
    let Some(mode) = killed_harness::mode() else { return };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let kept = runtime.block_on(async {
        as_the_daemons_end();
        let mut w = World::new("a harness killed mid-run").unwrap();
        // The run's relay, made first so the machine has it as its home relay.
        let relay = match mode.as_str() {
            "relay" => Some(w.relay().await.unwrap()),
            _ => None,
        };
        let studio = match mode.as_str() {
            "in-process" => w.machine("studio").in_process().await.unwrap(),
            _ => w.machine("studio").await.unwrap(),
        };
        let busy = busy(&mut w, &studio).await;
        let mut fields = every_mode(&w, &studio, &busy);
        if let Some(relay) = &relay {
            fields.push(("relay", relay.pid().await.map_or("none".to_string(), |p| p.to_string())));
        }
        (w, relay, busy, fields)
    });
    killed_harness::ready(&kept.3);
}
