//! Updating to a release: `yori update` typed into a
//! person's own terminal fetches a stand-in release (a `file://` folder
//! signed with a key made for the run), checks it, installs it and
//! restarts the daemon onto it, which keeps that very terminal running;
//! a release signed by another key changes nothing. And noticing one: a daemon
//! checks a stand-in release host and tells its owners the newest signed
//! release.

use crate::prelude::*;

/// S-098: `yori update` from inside a terminal installs a signed release and keeps the terminal running.
#[scenario(id = "S-098", tags = ["restart", "update", "cli"])]
async fn yori_update_installs_a_signed_release_and_keeps_terminals(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "build", Program::Shell).await?;
    alice.types(&t, "echo before-$((40+2)) pid-$$\r").await?;
    alice.sees(&t, "before-42 pid-").await?;
    let shell = shell_pid(&alice.screen(&t).unwrap_or_default())?;

    let update = studio.update_command(true).await?;
    alice.types(&t, &format!("{update}; echo updated-$((3*3))\r")).await?;
    alice.sees(&t, "updated-9").within(Duration::from_secs(60)).await?;
    alice.sees(&t, "(commit 0000000)").await?;
    studio.takes_on_its_restarted_daemon().await?;
    alice.sees(&t, "handing 1 terminal over").await?;

    // The same shell, still running, still hers to type into.
    alice.takes(&t).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo after-$((5*5)) pid-$$\r").await?;
    alice.sees(&t, &format!("after-25 pid-{shell}")).await?;
    Ok(())
}

/// S-099: a release signed by another key is refused, changing nothing.
#[scenario(id = "S-099", tags = ["fast", "update", "cli"])]
async fn a_release_signed_by_another_key_is_refused(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "build", Program::Shell).await?;
    alice.types(&t, "echo before-$((40+2)) pid-$$\r").await?;
    alice.sees(&t, "before-42 pid-").await?;
    let shell = shell_pid(&alice.screen(&t).unwrap_or_default())?;

    let update = studio.update_command(false).await?;
    alice.types(&t, &format!("{update}; echo exit-$?\r")).await?;
    alice.sees(&t, "isn't signed by Yori's release key").within(Duration::from_secs(60)).await?;
    alice.sees(&t, "exit-1").await?;

    // Nothing restarted: the same daemon, the same shell.
    alice.types(&t, "echo after-$((5*5)) pid-$$\r").await?;
    alice.sees(&t, &format!("after-25 pid-{shell}")).await?;
    Ok(())
}

/// S-100: another machine updated through its daemon, over the network, keeps its terminals.
#[scenario(id = "S-100", tags = ["restart", "update", "network", "protocol"])]
async fn another_machine_is_updated_through_its_daemon(w: &mut World) -> Result<()> {
    w.needs_the_transport()?;
    let laptop = w.machine("laptop").await?;
    let studio = w.machine("studio").await?;
    // Before anyone joins: this restarts its daemon.
    let version = studio.knows_a_release_to_update_to().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    let t = bob.start(&studio, "build", Program::Shell).await?;
    bob.attach(&t).await?;
    bob.drives(&t).await?;
    bob.types(&t, "echo before-$((40+2)) pid-$$\r").await?;
    bob.sees(&t, "before-42 pid-").await?;
    let shell = shell_pid(&bob.screen(&t).unwrap_or_default())?;
    bob.trusts_the_machine(&laptop).await?;

    // Alice, at the laptop, an owner of studio by its key: no SSH, no
    // terminal there, only the request to its daemon. It restarts in place onto
    // the release.
    let alice = w.person("alice").on(&laptop).connects_to(&studio).await?;
    alice.asks_to_update(Some(&version)).await?;
    studio.finishes_updating(&version).await?;
    studio.takes_on_its_restarted_daemon().await?;

    // Asked again, from the laptop, how it went: installed.
    let carol = w.person("carol").on(&laptop).connects_to(&studio).await?;
    carol.is_told_it_updated_to(&version).await?;
    // The same shell, still running.
    let dave = w.person("dave").owner_on(&studio).await?;
    dave.attach(&t).await?;
    dave.takes(&t).await?;
    dave.drives(&t).await?;
    dave.types(&t, "echo after-$((5*5)) pid-$$\r").await?;
    dave.sees(&t, &format!("after-25 pid-{shell}")).await?;
    Ok(())
}

/// S-119: a daemon notices a newer signed release and tells its owners, and `yori --version` says it, ending well when only its first line is read; nobody else is told, a release signed by another key is never told, and a machine set not to check never asks.
#[scenario(id = "S-119", tags = ["update", "network", "protocol", "cli"])]
async fn a_daemon_notices_a_newer_signed_release_and_tells_its_owners(w: &mut World) -> Result<()> {
    w.needs_the_transport()?;
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let build = w.machine("build").await?;
    // Before anyone joins (each restarts its daemon): studio and build are
    // pointed at a stand-in release host; studio checks it, and build is
    // set never to.
    let host = w.release_host().await?;
    studio.sets_check_for_updates(true).await?;
    studio.looks_for_releases_at(&host).await?;
    build.sets_check_for_updates(false).await?;
    build.looks_for_releases_at(&host).await?;

    // Nothing is published yet. Alice, an owner of studio, is told so;
    // Kai joins her session from the laptop as an editor, an owner of
    // nothing; Bob is at studio's command line; Carol owns build.
    let alice = w.person("alice").owner_on(&studio).await?;
    alice.is_told_the_latest_release(None).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.drives(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let kai = w.person("kai").on(&laptop).joins_with(&invite, &t).await?;
    kai.attach(&t).await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    bob.sees_yori_version_say_no_release_is_out().await?;
    let carol = w.person("carol").owner_on(&build).await?;

    // A newer release is published, signed: within a check studio's
    // daemon tells its owner, and `yori --version` there says it.
    let out = host.publishes_a_newer_release().await?;
    alice.is_told_the_latest_release(Some(&out)).await?;
    bob.sees_yori_version_say(&format!("Yori {out} is out (this machine runs ")).await?;
    bob.sees_yori_version_say("): yori update").await?;
    alice.sees_yori_version_end_well_read_in_part(&studio).await?;

    // One signed by another key is never told: studio's daemon checks it,
    // and its owners still know only the signed one.
    host.publishes_a_release_signed_by_another_key().await?;
    host.is_checked_again_by(&studio).await?;
    alice.still_knows_the_latest_release_as(&out)?;
    bob.sees_yori_version_say(&format!("Yori {out} is out")).await?;

    // Kai, who isn't an owner, was told nothing of any of it, though what
    // Alice types now reaches him.
    alice.types(&t, "echo told-$((6*7))\r").await?;
    kai.sees(&t, "told-42").await?;
    kai.was_told_of_no_release()?;

    // Build, set not to check, never asked the host, through all of
    // studio's checks; its owner is told it knows of no release.
    carol.is_told_the_latest_release(None).await?;
    host.was_never_asked_by(&build)?;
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
