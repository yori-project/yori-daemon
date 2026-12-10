//! `yori connect` between release 0.1.1 and this build: this build's takes
//! a server 0.1.1's installed to this build, keeping its terminal, and
//! 0.1.1's, run again, is refused plainly there and leaves it as it is
//! (it would put 0.1.1 back, which can't read this build's files).
//!
//! The server is the run's container, as the SSH bootstrap's scenario's.
//! 0.1.1's `yori connect` sends its release's static Linux build, which
//! it fetches from the run's release host, so the host serves release
//! 0.1.1 as fetched and checked here.

use super::legacy_together::going_back_refused;
use super::legacy_update::LEGACY_RELEASE;
use crate::Released;
use crate::prelude::*;
use yori_scenario::{Server, yori_binary};

/// S-140: release 0.1.1 and this build work together, in pairing, joining, each one's command line with the other's daemon and yori connect to a 0.1.1 server; going back to 0.1.1 is refused plainly while this build's daemon runs.
// `yori connect` both ways: this build's takes a 0.1.1 server to this
// build; 0.1.1's is then refused there.
#[scenario(id = "S-140", tags = ["ssh", "network", "released", "cli"])]
async fn yori_connect_takes_a_0_1_1_server_to_this_build_and_never_back(w: &mut World) -> Result<()> {
    let (laptop, studio) = a_laptop_on_0_1_1_reaching_a_server(w).await?;
    // Bob at 0.1.1's command line, Alice at this build's, both at the
    // laptop, whose daemon is 0.1.1's.
    let bob = w.person("bob").cli().owner_on(&laptop).await?;
    let alice = w.person("alice").cli_running(&yori_binary().await?).owner_on(&laptop).await?;
    installs_0_1_1_there(&bob, &studio).await?;
    let t = starts_and_drives_a_terminal_on(&bob, &studio).await?;
    updates_it_to_this_build(&alice, &laptop, &studio).await?;
    types_into_it_after_the_update(&alice, &studio, &t).await?;
    is_refused_putting_0_1_1_back(&bob, &laptop, &studio, &t).await
}

/// A laptop running release 0.1.1, the run's release host serving that
/// release with its static Linux build, and a server the laptop reaches.
async fn a_laptop_on_0_1_1_reaching_a_server(w: &mut World) -> Result<(Machine, Server)> {
    let released = Released::fetched_with_its_server_build(LEGACY_RELEASE).await?;
    let laptop = w.machine("laptop").running(released.yori()).await?;
    w.run_release_host()?.serves(released.its_files()).await?;
    let studio = w.server("studio").reached_from(&laptop).await?;
    Ok((laptop, studio))
}

/// Bob's `yori connect` (0.1.1's) installs 0.1.1 on `studio`, the first
/// that reaches it from the laptop.
async fn installs_0_1_1_there(bob: &Person, studio: &Server) -> Result<()> {
    bob.connects_over_ssh(studio).await?;
    bob.is_asked_about_the_host_key_of(studio).await?;
    bob.trusts_the_host_key().await?;
    bob.is_shown_the_plan_to_install_on(studio).await?;
    bob.confirms_the_plan().await?;
    bob.is_told_it_installed_and_connected_to(studio).await
}

/// `person` starts a terminal on `studio` from the laptop and drives it.
async fn starts_and_drives_a_terminal_on(person: &Person, studio: &Server) -> Result<Terminal> {
    let t = person.starts_on_the_server(studio).await?;
    person.drives(&t).await?;
    person.types(&t, "echo on-0-1-1-$((6*7))\r").await?;
    person.sees(&t, "on-0-1-1-42").await?;
    person.detach(&t).await?;
    Ok(t)
}

/// Alice's `yori connect` (this build's) updates `studio` to the build the
/// laptop has for it, keeping its terminal.
async fn updates_it_to_this_build(alice: &Person, laptop: &Machine, studio: &Server) -> Result<()> {
    laptop.has_the_server_builds().await?;
    alice.connects_over_ssh(studio).await?;
    alice.is_shown_the_plan_to_update(studio).await?;
    alice.confirms_the_plan().await?;
    alice.is_told("1 terminal kept").await?;
    alice.is_told_it_updated_and_connected_to(studio).await?;
    studio.runs_the_build_from(laptop).await
}

/// Alice attaches to the terminal kept on `studio`, still showing what it
/// showed, and types into it.
async fn types_into_it_after_the_update(alice: &Person, studio: &Server, t: &Terminal) -> Result<()> {
    alice.attaches_on_the_server(studio, t).await?;
    alice.sees(t, "on-0-1-1-42").await?;
    alice.types(t, "echo on-this-build-$((6*7))\r").await?;
    alice.sees(t, "on-this-build-42").await?;
    alice.detach(t).await
}

/// Bob's `yori connect` (0.1.1's) again: the plan is to put 0.1.1 back,
/// which `studio`'s daemon refuses in the refusal's words; `studio` still
/// runs this build, and Bob's 0.1.1 command line reaches the terminal
/// there.
async fn is_refused_putting_0_1_1_back(bob: &Person, laptop: &Machine, studio: &Server, t: &Terminal) -> Result<()> {
    bob.connects_over_ssh(studio).await?;
    bob.is_shown_the_plan_to_update(studio).await?;
    bob.confirms_the_plan().await?;
    bob.is_told(&going_back_refused()).await?;
    studio.runs_the_build_from(laptop).await?;
    bob.attaches_on_the_server(studio, t).await?;
    bob.sees(t, "on-this-build-42").await
}
