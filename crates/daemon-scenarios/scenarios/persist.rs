//! Persistence and keep: sessions, their exited
//! terminals and what is kept survive the daemon restarting or crashing,
//! and a kept terminal comes back as a fresh shell after a reboot.

use crate::prelude::*;

/// S-024: state survives a daemon restart; files are private.
#[scenario(id = "S-024", tags = ["fast", "persist", "protocol"])]
async fn state_survives_a_daemon_restart(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;

    // A session with a kept shell and a second terminal whose program
    // ends: it stays listed, exited, with its last screen.
    let api = alice.start(&studio, "api", Program::Shell).await?;
    let logs = alice.starts_another(&api, Program::Cat).await?;
    alice.keeps(&api).await?;
    alice.attach(&logs).await?;
    alice.types(&logs, "last-words\r").await?;
    alice.sees(&logs, "last-words").await?;
    alice.ends(&logs).await?;
    alice.sees_ended(&logs).await?;
    alice.sees_listed_exited(&logs).await?;
    alice.sees_listed_kept(&api).await?;
    let ids = (alice.ids_of(&api).await?, alice.ids_of(&logs).await?);
    // Its key was made when it first started; trusting a device writes
    // its trust store: both private too.
    alice.trusts_a_device(&studio, "laptop").await?;
    studio.keeps_its_state_private().await?;

    // A planned restart: everything comes back as it was, ids and all.
    studio.restarts_onto_a_new_build().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    bob.sees_listed_kept(&api).await?;
    bob.sees_listed_exited(&logs).await?;
    same_ids(ids, (bob.ids_of(&api).await?, bob.ids_of(&logs).await?))?;
    bob.attach(&logs).await?;
    bob.sees(&logs, "last-words").await?;
    bob.sees_ended(&logs).await?;
    studio.keeps_its_state_private().await?;

    // A crash saves nothing on the way out: the sessions file has it all.
    studio.daemon_crashes().await?;
    studio.daemon_starts_again().await?;
    let carol = w.person("carol").owner_on(&studio).await?;
    carol.sees_listed_kept(&api).await?;
    carol.sees_listed_exited(&logs).await?;
    same_ids(ids, (carol.ids_of(&api).await?, carol.ids_of(&logs).await?))?;
    carol.attach(&logs).await?;
    carol.sees(&logs, "last-words").await?;

    // Removed, it stays removed.
    carol.removes(&logs).await?;
    carol.sees_terminal_not_listed(&logs).await?;
    studio.daemon_crashes().await?;
    studio.daemon_starts_again().await?;
    let dan = w.person("dan").owner_on(&studio).await?;
    dan.sees_listed_kept(&api).await?;
    dan.sees_terminal_not_listed(&logs).await?;
    studio.keeps_its_state_private().await?;
    Ok(())
}

/// S-025: a kept terminal returns as a shell after a simulated reboot.
#[scenario(id = "S-025", tags = ["fast", "persist", "protocol"])]
async fn a_kept_terminal_returns_as_a_shell_after_a_simulated_reboot(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let notes = alice.start(&studio, "notes", Program::Shell).await?;
    let scratch = alice.start(&studio, "scratch", Program::Shell).await?;
    alice.keeps(&notes).await?;
    alice.sees_listed_kept(&notes).await?;
    alice.sees_listed_not_kept(&scratch).await?;
    let ids = alice.ids_of(&notes).await?;

    // It moves to a folder and reports it (OSC 7), as a shell's prompt does.
    let project = format!("{}/project", studio.home().display());
    alice.attach(&notes).await?;
    alice
        .types(
            &notes,
            "mkdir -p \"$HOME/project\" && cd \"$HOME/project\" && printf '\\033]7;file://localhost%s\\007' \"$PWD\"; \
             echo first-$((1+1)) pid-$$ shell-$0\r",
        )
        .await?;
    alice.sees(&notes, "first-2 pid-").await?;
    let before = pid_after(&alice.screen(&notes).unwrap_or_default(), "first-2 pid-")?;
    studio.has_written_down_the_folder_of(&notes, &project).await?;

    // The machine reboots: every program is gone without ending by itself.
    studio.reboots().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    // The kept one is back, the same terminal in the same session; the
    // other is gone.
    bob.sees_listed_kept(&notes).await?;
    bob.sees_terminal_not_listed(&scratch).await?;
    let after_ids = bob.ids_of(&notes).await?;
    if after_ids != ids {
        anyhow::bail!("notes came back with ids {after_ids:?}, not {ids:?}");
    }
    // A fresh login shell in its last folder: another program (a new pid,
    // `-sh` for a login shell), not the old command run again.
    bob.attach(&notes).await?;
    bob.types(&notes, "echo back-$((2+3)) pid-$$ in-$PWD shell-$0\r").await?;
    bob.sees(&notes, "back-5 pid-").await?;
    // As a fresh shell says its folder: the path itself, through no link
    // (on macOS `/tmp` is one, to `/private/tmp`).
    let folder = std::fs::canonicalize(&project)?;
    bob.sees(&notes, &format!("in-{} shell--sh", folder.display())).await?;
    let after = pid_after(&bob.screen(&notes).unwrap_or_default(), "back-5 pid-")?;
    if after == before {
        anyhow::bail!("notes still runs pid {before}: it should be a fresh shell");
    }
    bob.never_saw(&notes, "first-2")?;
    Ok(())
}

/// The same ids after as before.
fn same_ids(before: ((u64, u64), (u64, u64)), after: ((u64, u64), (u64, u64))) -> Result<()> {
    if before != after {
        anyhow::bail!("the ids changed: before {before:x?}, after {after:x?}");
    }
    Ok(())
}

/// The pid printed after `marker` on `screen`.
fn pid_after(screen: &str, marker: &str) -> Result<String> {
    let after = screen.split(marker).nth(1).unwrap_or_default();
    let pid: String = after.chars().take_while(char::is_ascii_digit).collect();
    if pid.is_empty() {
        anyhow::bail!("no pid after {marker:?} on the screen: {screen:?}");
    }
    Ok(pid)
}
