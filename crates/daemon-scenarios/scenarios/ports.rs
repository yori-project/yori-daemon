//! The TCP ports a terminal's programs listen on, as the machine's daemon
//! tells them: to an Owner of the machine in the terminal's listing, never
//! to a member, and looked up only when something may have changed them.

use crate::prelude::*;
use std::time::Duration;

/// How long a machine with nothing happening is watched for lookups.
const IDLE: Duration = Duration::from_secs(2);

/// S-147: a server started in a terminal is told to the machine's Owner within a second, with its port, and so is its stopping, though nothing is printed; a member of the session is told no ports and refused the machine's; the daemon looks nothing up while nothing happens.
#[scenario(id = "S-147", tags = ["fast", "ports", "protocol"])]
async fn a_terminals_ports_are_told_to_the_machines_owners(w: &mut World) -> Result<()> {
    // An editor here, so the machine runs in-process.
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let dev = alice.start(&studio, "dev", Program::Shell).await?;
    alice.attach(&dev).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;
    kai.attach(&dev).await?;
    // Both follow the listing from before anything listens.
    kai.is_told_no_ports(&dev).await?;
    alice.is_told_no_ports(&dev).await?;

    let server = alice.starts_a_server_in(&dev).await?;
    let promised = Duration::from_secs(1);
    alice.is_told_port(&dev, server.port).within_promise(promised, "a server's port is told").await?;
    // Nothing happens: nothing is looked up, though its end is watched.
    studio.looks_up_no_ports_for(IDLE).await?;
    // The daemon tells a member none, and refuses them the machine's.
    kai.is_told_no_ports(&dev).await?;
    kai.tries_to_list_ports(&studio).await?;
    kai.is_refused("only an owner of this machine is told the ports its programs listen on").await?;
    let all = alice.lists_ports(&studio).await?;
    anyhow::ensure!(all.iter().any(|p| p.port == server.port), "{} isn't among {all:?}", server.port);

    // Stopped from another terminal, so its own prints nothing: the
    // daemon hears the server end.
    let tools = alice.start(&studio, "tools", Program::Shell).await?;
    alice.attach(&tools).await?;
    alice.types(&tools, &format!("kill {}\n", server.pid)).await?;
    alice.is_told_port_gone(&dev, server.port).within_promise(promised, "a stopped server's port goes").await?;
    Ok(())
}
