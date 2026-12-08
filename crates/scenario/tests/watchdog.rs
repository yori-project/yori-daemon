//! A harness that dies mid-run leaves nothing behind, each
//! end with its own kinds of machine, person and extension
//! (`yori_scenario::killed_harness`): here a process machine, with a shell
//! in a terminal that a protocol person and a CLI person watch; its daemon
//! and its holder (which outlives daemons on purpose), the shell, the CLI
//! person's `yori attach` and the watchdog all go, and the scratch root.

use yori_scenario::World;
use yori_scenario::killed_harness::{self, busy, every_mode, killed_mid_run};

#[test]
fn a_harness_killed_mid_run_leaves_no_processes_behind() {
    killed_mid_run("watchdog::harness_to_be_killed", "process", |ready| {
        vec![
            ("the shell in its terminal", ready.pid("program")),
            ("the watchdog", ready.pid("watchdog")),
            ("bob's `yori attach`", ready.pid("cli")),
            ("the daemon", ready.pid("daemon")),
            ("the holder (it outlives daemons, in its own session)", ready.pid("holder")),
        ]
    });
}

/// The harness that gets killed. Does nothing unless the test above runs it.
#[test]
#[ignore = "run only by a_harness_killed_mid_run_leaves_no_processes_behind"]
fn harness_to_be_killed() {
    if killed_harness::mode().is_none() {
        return;
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    yori_scenario::use_end_hooks(yori_scenario::EndHooks::none("the core's tests"));
    let _world = runtime.block_on(async {
        let mut w = World::new("a harness killed mid-run").unwrap();
        let studio = w.machine("studio").await.unwrap();
        let busy = busy(&mut w, &studio).await;
        let fields = every_mode(&w, &studio, &busy);
        (w, busy, fields)
    });
    killed_harness::ready(&_world.2);
}
