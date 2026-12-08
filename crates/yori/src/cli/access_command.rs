//! Who this machine is and who may reach it: `yori key`, `net`, `trust` and
//! `machines`.

use super::On;
use super::trust_command::TrustCommand;
use crate::machines::{self, Target};
use crate::{connect, trust};
use anyhow::Result;
use clap::Subcommand;

/// The commands for who this machine is and who may reach it.
#[derive(Subcommand)]
pub(crate) enum AccessCommand {
    /// This machine's name, the fingerprint of its device key, and the key
    /// itself (to paste on another machine).
    Key {
        /// Make a new key in place of this one: every machine that trusts
        /// this one must pair with it again. Asks first.
        #[arg(long)]
        new: bool,
        /// With --new: don't ask.
        #[arg(long)]
        yes: bool,
        /// Print one JSON object: name, fingerprint, key.
        #[arg(long)]
        json: bool,
    },
    /// Whether this machine listens on the network (and why not), what it
    /// couldn't use of its settings, key or trust store, and each network
    /// connection.
    Net {
        #[arg(long)]
        json: bool,
    },
    /// Who may connect to this machine: its devices (owners of this
    /// machine) and members (roles in some sessions).
    Trust {
        #[command(subcommand)]
        command: TrustCommand,
        #[command(flatten)]
        on: On,
    },
    /// The machines this home dials: each with its fingerprint, addresses,
    /// what it gives this machine there, its SSH address, and whether it
    /// answers now (checked for at most 3 s).
    Machines {
        #[command(subcommand)]
        command: Option<machines::command::MachinesCommand>,
        #[arg(long)]
        json: bool,
        /// Don't check whether each answers.
        #[arg(long)]
        no_check: bool,
    },
}

impl AccessCommand {
    /// Run it.
    pub(crate) async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        match self {
            AccessCommand::Key { new, yes, json } => trust::key(connect().await?, new, yes, json).await,
            AccessCommand::Net { json } => trust::net(connect().await?, json).await,
            AccessCommand::Trust { command, on } => trust_on(command, on, dials).await,
            AccessCommand::Machines { command, json, no_check } => {
                machines::command::run(command, json, no_check, dials).await
            }
        }
    }
}

/// `yori trust`: one of its commands, on the machine `on` names.
async fn trust_on(command: TrustCommand, on: On, dials: &yori_client::Dials) -> Result<()> {
    let conn = Target::of(on.on.as_deref()).await?.connect(dials).await?;
    match command {
        TrustCommand::Ls { json } => trust::list(conn, json).await,
        TrustCommand::Rm { who, session, yes } => trust::remove(conn, who, session, yes).await,
        TrustCommand::Name { who, name } => trust::rename(conn, who, name).await,
        TrustCommand::Role { who, session, role } => trust::role(conn, who, session, role.into()).await,
        // Refused over the network by the daemon, which decides.
        TrustCommand::Add { device, name, json } => trust::add(conn, device, name, json).await,
    }
}
