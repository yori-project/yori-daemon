//! `yori connect <user@host>`: install Yori on
//! a server reached by SSH, for that user and without root, and pair it in
//! the same step; run again, update it; with `--uninstall`, take it away.
//!
//! It runs the system's `ssh` in the person's terminal (`connect/ssh.rs`),
//! looks at the server without changing anything, shows exactly what it
//! will do and where, and asks. Only on `y`, typed at a terminal after the
//! question (no terminal is a no, and what was typed ahead is thrown away,
//! as pairing does), does it change anything: the build for the server's
//! system goes over the connection's stdin and is checked there by its
//! SHA-256 (with the server's own `sha256sum`, so this catches a copy
//! damaged on the way, not a server that lies) before it is renamed into
//! `~/.local/bin/yori`; the daemon is kept running by a user unit (a
//! launch agent on macOS), or started detached where there is no user
//! manager, saying it won't survive a reboot; `yori trust add` there lets
//! this machine in as an owner, recorded as added by SSH,
//! and its answer (the server's key, name and port) is recorded here
//! (`MachineAdd`, on this machine's own socket only), with the
//! destination (and `--port`) it was run with as the machine's SSH address,
//! which the app opens its folders in an editor over (`MachineSsh`). SSH has
//! authenticated both ends, so no code is compared. One way, as pairing:
//! the server gets nothing that reaches this machine. Lingering is asked
//! about separately, and turned on only on a yes. Last, it dials the
//! server over QUIC and says how that went.
//!
//! A fresh install that fails part way (or is stopped with Ctrl-C) takes
//! back what this run did, and only that: it stops a daemon only if this
//! run started it, untrusts this machine if it was trusted, and says what
//! it couldn't take back. A server where Yori already runs some other way
//! is refused. An update that fails leaves the old build running.
//! Everything the server says is shown with its control characters
//! replaced: its bytes are untrusted.
//!
//! With `--events <file>` it also appends one JSON line per
//! step to that file (`connect/events.rs`), for the app's card to follow;
//! what it prints and asks is the same.

mod addresses;
mod asking;
mod called;
mod events;
mod install;
mod looking;
mod remote;
mod sending;
mod ssh;
mod uninstall;

use anyhow::{Result, bail};
use asking::stoppable;
use events::{Events, Finished};
use install::install;
/// The launch agent `yori connect` writes, which `yori stop` advises starting again.
pub(crate) use remote::AGENT;
use std::path::PathBuf;
use uninstall::uninstall;
use yori_net::name::shown_lines as shown;
use yori_proto::{ClientMsg, KeyInfo, ServerMsg};

/// What `yori connect` was asked to do.
pub struct Connect {
    /// Where ssh goes: `user@host`, or a host from the ssh config.
    pub destination: String,
    /// What to call the server here (what it calls itself otherwise).
    pub name: Option<String>,
    /// The SSH port, instead of the one ssh would use.
    pub port: Option<u16>,
    /// Take Yori away from the server instead.
    pub uninstall: bool,
    /// Where to append its events, one JSON line each.
    pub events: Option<PathBuf>,
    /// Answer its own questions yes.
    pub yes: bool,
    /// Trust a host key seen the first time.
    pub accept_new_host_key: bool,
    /// Skip running `yori setup-agents` on the server after installing.
    pub no_agents: bool,
}

/// A run that has reached the server: what it was asked, and what it has
/// learned on the way.
struct Reached<'a> {
    asked: &'a Connect,
    session: &'a ssh::Session,
    /// Where ssh went.
    at: &'a ssh::Resolved,
    /// This machine, as its daemon says.
    me: &'a KeyInfo,
    events: &'a Events,
}

impl Reached<'_> {
    /// Where ssh goes, as the person said it.
    fn dest(&self) -> &str {
        &self.asked.destination
    }
}

pub async fn run(c: Connect) -> Result<()> {
    let events = Events::open(c.events.as_deref())?;
    // Every run ends with exactly one of `done` and `failed`.
    let result = connect_to(&c, &events).await;
    match &result {
        Ok(finished) => events.done(finished),
        Err(e) => events.failed(e),
    }
    result.map(drop)
}

async fn connect_to(c: &Connect, events: &Events) -> Result<Finished> {
    let (mut here, me, session, at) = stoppable(events, async {
        let mut here = crate::connect().await?;
        let me = match here.request(|id| ClientMsg::Key { id, new: false }).await? {
            ServerMsg::Key { key, .. } => key,
            other => bail!("unexpected reply {other:?}"),
        };
        let ssh = ssh::Ssh::new(&c.destination, c.port)?.accepting_new_host_keys(c.accept_new_host_key);
        let at = ssh.resolve().await?;
        println!(
            "reaching {} by ssh ({}@{}, port {}): ssh asks you anything it needs",
            c.destination,
            shown(&at.user),
            shown(&at.host),
            at.port
        );
        events.reaching(&c.destination, &at.host, at.port);
        let session = ssh.open(&crate::home::dir()?).await?;
        Ok((here, me, session, at))
    })
    .await?;
    let run = Reached { asked: c, session: &session, at: &at, me: &me, events };
    let done = match c.uninstall {
        false => install(&run, &mut here).await,
        true => uninstall(&run, &mut here).await,
    };
    session.close().await;
    done
}
