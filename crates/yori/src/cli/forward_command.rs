//! `yori forward`: a machine's port opened on this device's loopback.

use crate::forward::{self, Forwarded};
use crate::machines::Target;
use anyhow::Result;

/// `yori forward`'s arguments: one forward to open, the list, or one to
/// stop.
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("what").required(true).args(["forward", "list", "stop"])))]
pub(crate) struct ForwardArgs {
    /// `<machine>:<port>`: the machine as `yori machines` names it, and a
    /// port on its loopback (`build:3000`).
    forward: Option<Forwarded>,
    /// Listen here at this port; without it, at the machine's port when it
    /// is free here, else at one the system picks.
    #[arg(long, value_name = "PORT", requires = "forward", value_parser = clap::value_parser!(u16).range(1..))]
    local: Option<u16>,
    /// List the forwards this device's daemon holds.
    #[arg(long)]
    list: bool,
    /// With --list: print a JSON array, each forward's machine, port,
    /// local port and whether its port listened when last tried.
    #[arg(long, requires = "list")]
    json: bool,
    /// Stop forwarding `<machine>:<port>`: it listens here no more and its
    /// connections end.
    #[arg(long, value_name = "MACHINE:PORT")]
    stop: Option<Forwarded>,
}

impl ForwardArgs {
    /// Ask this device's daemon.
    pub(crate) async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        let client = crate::attach::client_of(&Target::Here, dials).await?;
        let ForwardArgs { forward, local, list, json, stop } = self;
        match (forward, stop) {
            (Some(asked), _) => forward::open(&client, asked, local).await,
            (None, Some(asked)) => forward::stop(&client, asked).await,
            (None, None) if list => forward::list(&client, json).await,
            (None, None) => unreachable!("clap requires one of them"),
        }
    }
}
