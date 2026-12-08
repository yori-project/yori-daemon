//! Built-in limits: every
//! terminal's processes are capped, `yori holders` says how, and ending a
//! terminal ends everything it started.
//!
//! Safety (testing.md): the machine's cap is a tiny one (32), set by the
//! harness in its in-process daemon's config (the shipped `yori` has no
//! switch for it), and the loop that meets it is bounded: at most 100
//! `sleep 30`.

use crate::prelude::*;

/// The test cap: tiny, so meeting it takes a handful of processes.
const CAP: u32 = 32;

/// S-029: a terminal stops at its process cap; `yori holders` says so; ending it ends everything.
#[scenario(id = "S-029", tags = ["limits", "cli"])]
async fn a_terminal_stops_at_its_process_cap(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").with_process_cap(CAP).await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "forks", Program::Shell).await?; // `yori new forks`: she drives
    alice.types(&t, "echo pid-$$-is-$((6*7))\r").await?;
    alice.sees(&t, "-is-42").await?;
    let forks = studio.processes_of(&t, shell_pid(&alice.screen(&t).unwrap_or_default())?);

    // A bounded loop, from a shell of its own (which gives up at the first
    // fork that fails): at most 100 `sleep 30`, then only builtins.
    alice
        .types(
            &t,
            "/bin/sh -c 'i=0; while [ $i -lt 100 ]; do /bin/sleep 30 & i=$((i+1)); done; echo all-$i-started'; \
             echo loop-$((6*7))-ended\r",
        )
        .await?;
    alice.sees(&t, "loop-42-ended").await?;
    if studio.has_cgroups() {
        // Its own cgroup: the loop stopped at the cap, and only there.
        alice.sees(&t, "fork").await?; // the shell says its fork failed
        alice.never_saw(&t, "all-100-started")?;
        forks.are_at_most(CAP as usize)?;
        alice
            .sees_in_holders(&format!(
                "terminal forks: at most {CAP} processes and threads, in its own cgroup; hit its process cap"
            ))
            .await?;
    } else {
        // macOS, or no user manager: the per-user fallback, said as such
        // (a per-user cap this low would block the user, so there is
        // likely none, and the loop runs to its end).
        let said = alice.sees_in_holders("terminal forks: ").await?;
        let line = said.split("terminal forks: ").nth(1).unwrap_or_default();
        let per_user = ["processes per user, not per terminal", &format!("a per-user cap of {CAP} would block you")];
        if !per_user.iter().any(|p| line.contains(p)) {
            anyhow::bail!("`yori holders` doesn't say forks has the per-user fallback: {said:?}");
        }
    }

    // `yori kill forks`: once it says so, everything the terminal started
    // has ended too.
    alice.ends(&t).await?;
    forks.are_all_gone()?;
    Ok(())
}

/// The shell's pid from `pid-<n>-is-42` on a screen.
fn shell_pid(screen: &str) -> Result<u32> {
    let printed = screen.lines().find_map(|l| l.split("pid-").nth(1).filter(|rest| rest.contains("-is-42")));
    let pid: String = printed.unwrap_or_default().chars().take_while(char::is_ascii_digit).collect();
    pid.parse().map_err(|_| anyhow::anyhow!("no shell pid on the screen: {screen:?}"))
}
