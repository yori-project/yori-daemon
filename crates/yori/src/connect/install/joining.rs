//! Joining the server to this home: this machine trusted there as its
//! owner, then the server recorded here, with the SSH address it was
//! reached at.

use super::super::Reached;
use super::super::addresses::{address, recorded_ssh};
use super::super::called::Called;
use super::super::events::Step;
use super::super::remote;
use super::Done;
use crate::Conn;
use anyhow::{Context as _, Result, bail};
use yori_net::PublicKey;
use yori_net::name::shown_lines as shown;
use yori_proto::{ClientMsg, Gives, MachineInfo, ServerMsg};

/// The server, as this home dials it now.
pub(super) struct Joined {
    pub(super) machine: MachineInfo,
    pub(super) key: PublicKey,
    pub(super) port: u16,
}

/// The server, as `yori trust add` there said it is.
struct Trusting {
    key: PublicKey,
    /// What it calls itself.
    name: String,
    /// The port its daemon listens on for other machines.
    port: u16,
}

/// Trust this machine there, then record the server here.
pub(super) async fn join(run: &Reached<'_>, here: &mut Conn, called: &Called, done: &Done) -> Result<Joined> {
    let trusting = trust(run, called, done).await?;
    run.events.begin(Step::Record, None);
    let address = address(&run.at.host, trusting.port);
    refuse_known_elsewhere(run, here, &trusting.key, &address).await?;
    let known_as = called.shown(Some(&trusting.name));
    let reply = here
        .request(|id| ClientMsg::MachineAdd {
            id,
            key: *trusting.key.as_bytes(),
            name: run.asked.name.clone().unwrap_or_else(|| trusting.name.clone()),
            addresses: vec![address.clone()],
            gives: Gives::Owner,
            let_in_by: None,
        })
        .await
        .with_context(|| format!("{known_as} trusts this machine, but this home couldn't record it"))?;
    let ServerMsg::MachineAdded { machine, .. } = reply else { bail!("unexpected reply {reply:?}") };
    let editor = record_ssh(run, here, &machine).await;
    let dials = format!("this home dials {} at {} from now on{editor}", shown(&machine.name), shown(&address));
    println!("{dials}");
    run.events.did(Step::Record, Some(&dials));
    Ok(Joined { machine, key: trusting.key, port: trusting.port })
}

/// Run `yori trust add` there, with this machine's key and name on its
/// stdin, and read what it answers.
async fn trust(run: &Reached<'_>, called: &Called, done: &Done) -> Result<Trusting> {
    let dest = run.dest();
    run.events.begin(Step::Trust, None);
    let key = PublicKey::from_bytes(run.me.key)?;
    let stdin = format!("{key}\n{}\n", run.me.name);
    let trusted = run.session.run(remote::TRUST, stdin.as_bytes()).await?;
    if !trusted.ok {
        bail!("`yori trust add` on {dest} failed: {}", shown(trusted.stderr.trim()));
    }
    done.trusted.set(true);
    let said: serde_json::Value = serde_json::from_str(trusted.stdout.trim())
        .with_context(|| format!("reading what `yori trust add` said on {dest}: {}", shown(trusted.stdout.trim())))?;
    let theirs = PublicKey::parse(said["key"].as_str().unwrap_or_default()).context("the server's key")?;
    let their_name = said["name"].as_str().unwrap_or_default().to_string();
    let port = said["port"].as_u64().and_then(|p| u16::try_from(p).ok());
    let known_as = called.shown(Some(&their_name));
    let trusts = format!("{known_as} ({}) trusts this machine as its owner now", theirs.fingerprint().short());
    println!("{trusts}");
    run.events.did(Step::Trust, Some(&trusts));
    let Some(port) = port else {
        let why = said["not_listening"].as_str().unwrap_or("it didn't say why");
        bail!("{known_as} isn't listening for other machines: {}", shown(why));
    };
    Ok(Trusting { key: theirs, name: their_name, port })
}

/// A server that answers with the key of a machine this home already
/// dials elsewhere is refused: it can't attach itself to that machine.
async fn refuse_known_elsewhere(run: &Reached<'_>, here: &mut Conn, key: &PublicKey, address: &str) -> Result<()> {
    let known = crate::machines::machines(here).await?;
    let Some(m) = known.iter().find(|m| m.key == *key.as_bytes() && !m.addresses.iter().any(|a| a == address)) else {
        return Ok(());
    };
    bail!(
        "{} answered with the key of {} ({}), which this home dials at {}: nothing was recorded. If {} has moved \
         there, `yori machines rm {}` first and run this again",
        run.dest(),
        shown(&m.name),
        m.fingerprint.short(),
        shown(&m.addresses.join(", ")),
        shown(&m.name),
        shown(&m.name)
    )
}

/// Record what it was just reached at over SSH as how this home opens it
/// in an editor from now on, a fresh install and an update alike: what to
/// say of that. Not recorded, it is said, and the machine stays recorded.
async fn record_ssh(run: &Reached<'_>, here: &mut Conn, machine: &MachineInfo) -> String {
    let ssh = recorded_ssh(run.dest(), run.asked.port);
    let recorded =
        here.request(|id| ClientMsg::MachineSsh { id, who: machine.name.clone(), ssh: Some(ssh.clone()) }).await;
    match recorded {
        Ok(_) => format!(", and opens it in an editor over ssh as {}", shown(&crate::machines::shown_ssh(&ssh))),
        Err(e) => format!(
            "; its SSH address wasn't recorded ({}): `yori machines ssh {} {}` records it",
            shown(&format!("{e:#}")),
            shown(&machine.name),
            run.dest()
        ),
    }
}
