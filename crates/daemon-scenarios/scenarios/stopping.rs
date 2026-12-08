//! Stopping this machine's daemon (`yori stop`): its terminals keep running
//! in their holders, and the next daemon adopts them, whichever release the
//! daemon stopped was.

use crate::Released;
use crate::prelude::*;
use anyhow::{Context as _, ensure};
use yori_scenario::PROCESS_TIMEOUT;

/// What Alice's program prints, a line a second: `tick-<n> pid-<its pid>`.
const TICKING: &str = "n=0; while :; do n=$((n+1)); echo tick-$n pid-$$; sleep 1; done\r";

/// S-138: Stopping this machine's daemon keeps its terminals running.
#[scenario(id = "S-138", tags = ["restart", "cli"])]
async fn stopping_this_machines_daemon_keeps_its_terminals_running(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let (t, program) = starts_ticking(&alice, &studio).await?;
    stops_its_daemon(&studio).await?;
    // Her next `yori` starts a daemon, which adopts the terminal.
    studio.runs_yori_starting_its_daemon(&["ls"]).await?;
    alice.sees_terminal_listed(&t).await?;
    still_ticking(w, &studio, &t, &program).await
}

/// S-138: Stopping this machine's daemon keeps its terminals running.
#[scenario(id = "S-138", tags = ["restart", "released", "cli"])]
async fn this_builds_yori_stop_stops_a_released_daemon(w: &mut World) -> Result<()> {
    let released = Released::latest().await?;
    let studio = w.machine("studio").running(released.yori()).await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let (t, program) = starts_ticking(&alice, &studio).await?;
    stops_its_daemon(&studio).await?;
    // The release's daemon, started again, adopts the terminal.
    studio.daemon_starts_again().await?;
    alice.sees_terminal_listed(&t).await?;
    still_ticking(w, &studio, &t, &program).await
}

/// Alice starts a terminal on `studio` running a program that prints a
/// line a second: the terminal, and the program's pid.
async fn starts_ticking(alice: &Person, studio: &Machine) -> Result<(Terminal, String)> {
    let t = alice.start(studio, "ticks", Program::Shell).await?;
    alice.types(&t, TICKING).await?;
    alice.sees(&t, "tick-2 pid-").await?;
    let program = pid_after(&alice.screen(&t).unwrap_or_default(), "tick-2 pid-")?;
    Ok((t, program))
}

/// At the command line, outside Yori, `yori stop` stops studio's daemon,
/// saying so with its pid; run again, it finds none running.
async fn stops_its_daemon(studio: &Machine) -> Result<()> {
    let pid = studio.pid().context("studio's daemon isn't running")?;
    let said = studio.yori(&["stop"], PROCESS_TIMEOUT).await?;
    said.exited(0)?;
    let stopped = format!(
        "stopped the daemon (pid {pid}); its terminals keep running in their holders, and the next yori command \
         starts a daemon again (an open Yori app does too)\n"
    );
    ensure!(said.stdout == stopped, "`yori stop` said {:?}, not {stopped:?}", said.stdout);
    studio.daemon_stopped_cleanly().await?;
    let again = studio.yori(&["stop"], PROCESS_TIMEOUT).await?;
    again.exited(0)?;
    let none = format!("no daemon running in {}\n", studio.home().display());
    ensure!(again.stdout == none, "`yori stop` again said {:?}, not {none:?}", again.stdout);
    Ok(())
}

/// Bob, attaching to `t` on studio's new daemon, sees its screen rebuilt
/// from what the holder kept (approximate: nothing was saved), and the same
/// `program` still printing.
async fn still_ticking(w: &mut World, studio: &Machine, t: &Terminal, program: &str) -> Result<()> {
    let bob = w.person("bob").owner_on(studio).await?;
    bob.attach(t).await?;
    bob.sees_screen_marked_approximate(t).await?;
    let printed = format!("pid-{program}");
    bob.sees(t, &printed).await?;
    let latest = latest_tick(&bob.screen(t).unwrap_or_default(), &printed)?;
    bob.sees(t, &format!("tick-{} {printed}", latest + 2)).await?;
    Ok(())
}

/// The digits after `marker` on `screen`.
fn pid_after(screen: &str, marker: &str) -> Result<String> {
    let after = screen.split(marker).nth(1).unwrap_or_default();
    let pid: String = after.chars().take_while(char::is_ascii_digit).collect();
    ensure!(!pid.is_empty(), "no pid after {marker:?} on the screen: {screen:?}");
    Ok(pid)
}

/// The highest `n` of the lines `tick-<n> <printed>` on `screen`.
fn latest_tick(screen: &str, printed: &str) -> Result<u64> {
    let ticks = screen.lines().filter_map(|line| line.trim().strip_suffix(printed)?.trim().strip_prefix("tick-"));
    ticks
        .filter_map(|n| n.parse().ok())
        .max()
        .with_context(|| format!("no tick of {printed} on the screen: {screen:?}"))
}
