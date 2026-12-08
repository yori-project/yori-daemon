//! Restarting the daemon: programs keep running in their holders, and
//! screens come back.
//!
//! S-023 has two variants: at the command line, `just install` typed into a
//! CLI person's own terminal, which keeps running; and with protocol
//! people, a planned restart by the machine step and then a crash.

use crate::prelude::*;

// This protocol variant restarts the way `just install` does; typing
// `just install` itself is the cli variant below.
/// S-023: restarting the daemon keeps programs and screens (including `just install` from inside a terminal).
#[scenario(id = "S-023", tags = ["fast", "restart", "protocol"])]
async fn restarting_the_daemon_keeps_programs_and_screens(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let t = alice.start(&studio, "build", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.types(&t, "echo before-$((40+2)) pid-$$\r").await?;
    alice.sees(&t, "before-42 pid-").await?;
    let shell = shell_pid(&alice.screen(&t).unwrap_or_default())?;

    // A planned restart onto a new build, as `just install` does. Alice's
    // connection ends with the old daemon (protocol people don't
    // reconnect; `yori attach` does), so Bob looks next.
    studio.restarts_onto_a_new_build().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    bob.sees_terminal_listed(&t).await?;
    bob.attach(&t).await?;
    bob.sees(&t, "before-42").await?;
    // The same program, not a new one: its pid hasn't changed.
    bob.types(&t, "echo after-$((5*5)) pid-$$\r").await?;
    bob.sees(&t, &format!("after-25 pid-{shell}")).await?;
    bob.was_shown_an_exact_screen(&t)?;

    // A crash saves nothing, and the program still survives; its screen
    // is rebuilt from what its holder kept, and marked approximate.
    studio.daemon_crashes().await?;
    studio.daemon_starts_again().await?;
    let carol = w.person("carol").owner_on(&studio).await?;
    carol.attach(&t).await?;
    carol.sees_screen_marked_approximate(&t).await?;
    carol.sees(&t, "after-25").await?;
    carol.types(&t, "echo still-$((6*7)) pid-$$\r").await?;
    carol.sees(&t, &format!("still-42 pid-{shell}")).await?;
    Ok(())
}

/// S-023: restarting the daemon keeps programs and screens (including `just install` from inside a terminal).
#[scenario(id = "S-023", tags = ["fast", "restart", "cli"])]
async fn just_install_from_inside_a_terminal_keeps_it_running(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "build", Program::Shell).await?; // `yori new build`: she drives
    alice.types(&t, "echo before-$((40+2)) pid-$$\r").await?;
    alice.sees(&t, "before-42 pid-").await?;
    let shell = shell_pid(&alice.screen(&t).unwrap_or_default())?;
    bob.attach(&t).await?; // `yori attach build`: he watches
    bob.sees(&t, "before-42").await?;

    // In her own terminal, what `just install` runs: the install script,
    // with a new build ready and a scratch install dir. It restarts the
    // daemon onto the new build, which keeps this very terminal running.
    let install = studio.install_command().await?;
    alice.types(&t, &format!("{install}; echo installed-$((3*3))\r")).await?;
    alice.sees(&t, "installed-9").within(Duration::from_secs(60)).await?;
    studio.takes_on_its_restarted_daemon().await?;
    // Printed while no daemon was watching (between the handover and the
    // new daemon), kept by the holder and replayed: both of them see it.
    alice.sees(&t, "handing 1 terminal over").await?;
    bob.sees(&t, "installed-9").await?; // his `yori attach` reconnected by itself
    bob.sees(&t, "handing 1 terminal over").await?;

    // The same shell, still running, still hers to type into.
    alice.takes(&t).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo after-$((5*5)) pid-$$\r").await?;
    alice.sees(&t, &format!("after-25 pid-{shell}")).await?;
    bob.sees(&t, &format!("after-25 pid-{shell}")).await?;
    Ok(())
}

/// The shell's pid from `before-42 pid-<n>` on a screen.
fn shell_pid(screen: &str) -> Result<String> {
    let after = screen.split("before-42 pid-").nth(1).unwrap_or_default();
    let pid: String = after.chars().take_while(char::is_ascii_digit).collect();
    if pid.is_empty() {
        anyhow::bail!("no shell pid on the screen: {screen:?}");
    }
    Ok(pid)
}
