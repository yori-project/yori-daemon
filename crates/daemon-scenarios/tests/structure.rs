//! The structure documents by grant, over QUIC: a
//! member who joined with a key code (a Viewer) sees a session's layout,
//! is refused changing it ("only owners and editors change …"), and is
//! sent no pins, while an owner's other device is sent them. Through the
//! run's loopback network, as S-052 runs, with in-process machines so it
//! needs no `yori` build.
//! (Not a catalog scenario: a check of what the daemon sends whom.)

use crate::run_with;
use std::time::Duration;
use yori_daemon_scenarios::InProcessMachines as _;
use yori_scenario::{Program, Role, RunOptions, Scenario, ScenarioFuture, World};

fn by_grant(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let studio = w.machine("studio").in_process().await?;
        let laptop = w.machine("laptop").in_process().await?;
        let kai_box = w.machine("box").in_process().await?;
        studio.has_folders(&["src/api"])?;
        let alice = w.person("alice").owner_on(&studio).await?;
        alice.trusts_the_machine(&laptop).await?;
        let t = alice.start(&studio, "pair", Program::Cat).await?;
        alice.pins(&studio, "src/api").await?;

        // Kai, a Viewer by key code, over the network: pair is shared, so
        // it keeps a structure, whose first tab Alice's
        // device gives; he sees the layout, can't change it, and is sent no
        // pins.
        let invite = alice.invites(&t, Role::Viewer).await?;
        let kai = w.person("kai").on(&kai_box).joins_with(&invite, &t).await?;
        alice.opens(&t).await?;
        kai.sees_layout(&t, "[pair/1]").await?;
        kai.tries_to_close_the_pane_of(&t).await?;
        kai.is_refused("only owners and editors change pair's layout").await?;
        kai.sees_no_pins(&studio).await?;

        // Alice's laptop, an owner of studio over the network: the pins.
        let on_laptop = w.person("alice").on(&laptop).connects_to(&studio).await?;
        on_laptop.sees_pins(&studio, "src/api").await?;
        on_laptop.sees_layout(&t, "[pair/1]").await?;
        Ok(())
    })
}

static BY_GRANT: Scenario = Scenario {
    id: "S-988",
    name: "structure_by_grant",
    tags: &[],
    story: "a viewer sees the layout but can't change it, and only owners are sent the pins",
    run: by_grant,
};

#[test]
fn over_quic_a_viewer_is_refused_and_sent_no_pins_and_an_owners_device_is_sent_them() {
    let opts = RunOptions { timeout: Duration::from_secs(60), report_root: None, before_cleanup: None };
    let o = run_with(&BY_GRANT, opts);
    assert!(o.passed, "{:?}\n{}", o.failure, o.story);
    for step in [
        "kai is refused: \"only owners and editors change pair's layout\"",
        "kai is sent none of studio's pins",
        "alice at laptop sees studio's pins as src/api",
    ] {
        assert!(o.story.contains(step), "{step:?} isn't in the story:\n{}", o.story);
    }
}
