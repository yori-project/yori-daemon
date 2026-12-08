//! The network shim in a run of machines: what its story
//! and report say of the links, and that nothing waits for the transport
//! now that it exists.

use crate::run_with;
use std::time::Duration;
use yori_daemon_scenarios::InProcessMachines as _;
use yori_daemon_scenarios::MachineNetworkSettings as _;
use yori_scenario::{Program, RunOptions, Scenario, ScenarioFuture, World, runner};

fn two_machines_and_a_link(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let laptop = w.machine("laptop").in_process().await?;
        let studio = w.machine("studio").in_process().idle_timeout(Duration::from_secs(3)).await?;
        let link = w.net().between(&laptop, &studio)?;
        link.latency(Duration::from_millis(20))?.loss(1.0)?;
        link.partitions_for(Duration::from_millis(10)).await?;
        // The same link, asked for the other way round.
        assert_eq!(w.net().between(&studio, &laptop)?.address_of(&studio)?, link.address_of(&studio)?);
        // Neither daemon listens for other machines yet: nothing to pass on to.
        assert_eq!(studio.learns_its_endpoint().await?, None);
        assert_eq!(studio.endpoint(), None);
        // An in-process daemon runs with the config.toml the harness wrote
        // (loopback only), and keeps its key on disk, as a process one does.
        let server = w.machine("server").idle_timeout(Duration::from_secs(4)).await?;
        // The laptop has the default: the run's (short) timers' idle timeout.
        let default = yori_proto::timers::get().idle_timeout;
        for (m, idle) in [(&laptop, default), (&studio, Duration::from_secs(3)), (&server, Duration::from_secs(4))] {
            let settings = m.network_settings().await?;
            let loopback = vec![std::net::IpAddr::from([127, 0, 0, 1])];
            assert_eq!(settings.listen, yori_daemon::settings::Listen::On(loopback), "{}", m.name());
            assert_eq!(settings.idle_timeout, idle, "{}", m.name());
            m.device_key()?;
        }
        let alice = w.person("alice").owner_on(&studio).await?;
        let t = alice.start(&studio, "demo", Program::Cat).await?;
        alice.attach(&t).await?;
        alice.times_the_echo_of(&t, "timed").await?;
        Ok(())
    })
}

static TWO_MACHINES: Scenario =
    Scenario { id: "S-989", name: "two_machines", tags: &[], story: "two machines", run: two_machines_and_a_link };

#[test]
fn a_runs_network_says_its_seed_and_what_each_way_did() {
    let o = run_with(
        &TWO_MACHINES,
        RunOptions { timeout: Duration::from_secs(60), report_root: None, before_cleanup: None },
    );
    assert!(o.passed, "{:?}\n{}", o.failure, o.story);
    let seed = o.transcript.net.seed;
    assert!(o.story.contains(&format!("Network: seed {seed} (`YORI_SCENARIO_SEED={seed}` runs with it again).")));
    assert!(o.story.contains("laptop to studio: 0 arrived"), "{}", o.story);
    for step in [
        "laptop ↔ studio 20 ms of latency each way.",
        "laptop ↔ studio 1% loss each way.",
        "laptop ↔ studio is cut both ways for 10 ms, then is as it was.",
        "alice saw the echo of \"timed\" in demo",
    ] {
        assert!(o.story.contains(step), "{step:?} isn't in the story:\n{}", o.story);
    }
    assert_eq!(o.transcript.net.links.len(), 1);
}

fn waits_for_the_transport(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        w.needs_the_transport()?;
        Ok(())
    })
}

fn fails_then_waits(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").owner_on(&m).await?;
        let t = alice.start(&m, "demo", Program::Cat).await?;
        let _ = alice.sees(&t, "never").within(Duration::from_millis(50)).await;
        w.needs_the_transport()?;
        Ok(())
    })
}

static WAITS: Scenario =
    Scenario { id: "S-988", name: "waits", tags: &[], story: "waits for the transport", run: waits_for_the_transport };
static FAILS_THEN_WAITS: Scenario =
    Scenario { id: "S-987", name: "fails_then_waits", tags: &[], story: "fails, then waits", run: fails_then_waits };

#[test]
fn once_the_transport_exists_nothing_waits_for_it() {
    // The transport is built: nothing may wait for it (and a run that
    // says it is pending fails: `pending.rs`'s `may_pend` tests).
    const { assert!(yori_scenario::TRANSPORT) };
    assert!(!yori_daemon_scenarios::MAY_PEND.iter().any(|(_, tasks)| tasks.contains(&"T4.2")));
    assert!(!yori_daemon_scenarios::UNBUILT.iter().any(|(task, _)| *task == "T4.2"));
    let summary = runner::run_many(
        &[&WAITS, &FAILS_THEN_WAITS],
        1,
        3,
        runner::RUN_DEADLINE,
        |s| {
            let root = std::env::temp_dir().join(format!("yori-pending-{}-{}", std::process::id(), s.name));
            let o = run_with(
                s,
                RunOptions { timeout: Duration::from_secs(60), report_root: Some(root.clone()), before_cleanup: None },
            );
            let _ = std::fs::remove_dir_all(root);
            o
        },
        |o, _| {
            match o.id {
                // The transport is there: waiting for it is nothing.
                "S-988" => assert!(o.passed, "{:?}", o.failure),
                // A failed step is a failure.
                _ => assert!(o.pending.is_none() && o.failure.is_some(), "{:?}", o.pending),
            }
            std::ops::ControlFlow::Continue(())
        },
    );
    assert_eq!((summary.pending(), summary.passed(), summary.failed()), (0, 1, 1));
}
