//! `yori invite`'s commands, and the role an invite grants.

use super::On;
use crate::invite;
use crate::machines::Target;
use anyhow::{Result, bail};
use clap::Subcommand;
use yori_proto::Role;

/// The role an invite grants, or a member is given: never an owner.
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum InviteRole {
    Viewer,
    Editor,
}

impl From<InviteRole> for Role {
    fn from(r: InviteRole) -> Role {
        match r {
            InviteRole::Viewer => Role::Viewer,
            InviteRole::Editor => Role::Editor,
        }
    }
}

/// `yori invite`'s commands.
#[derive(Subcommand)]
pub(crate) enum InviteCommand {
    /// The live invites: each one's id, session, role and time left (never
    /// its key code, which isn't kept).
    Ls {
        #[arg(long)]
        json: bool,
    },
    /// Take an invite away: its key code lets nobody in from now on.
    Rm {
        /// Its id, from `yori invite ls`.
        id: String,
    },
}

/// `yori invite`'s arguments, or one of its commands.
#[derive(clap::Args)]
pub(crate) struct InviteArgs {
    #[command(subcommand)]
    command: Option<InviteCommand>,
    /// The session to invite them to.
    #[arg(required = true)]
    session: Option<String>,
    /// What they may do there: watch (viewer), or also drive when given
    /// control and start terminals (editor).
    #[arg(long, value_enum, default_value = "viewer")]
    role: InviteRole,
    /// How long the key code works: 10m, 90s, 1h (1 s to 1 h).
    #[arg(long, default_value = "10m", value_parser = invite::parse_expires)]
    expires: u32,
    /// For someone outside this machine's networks: the line they run
    /// names its `y1:` address, which goes through its relay.
    #[arg(long)]
    anywhere: bool,
    #[command(flatten)]
    on: On,
}

impl InviteArgs {
    /// List the live invites, take one away, or invite someone to a session.
    pub(super) async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        let InviteArgs { command, session, role, expires, anywhere, on } = self;
        match (command, session) {
            (Some(InviteCommand::Ls { json }), _) => {
                invite::list(Target::of(on.on.as_deref()).await?.connect(dials).await?, json).await
            }
            (Some(InviteCommand::Rm { id }), _) => {
                invite::remove(Target::of(on.on.as_deref()).await?.connect(dials).await?, id).await
            }
            (None, Some(session)) => {
                let asked = invite::Asked { session, role: role.into(), expires, anywhere };
                invite::invite(Target::of(on.on.as_deref()).await?, asked, dials).await
            }
            (None, None) => bail!("say which session to invite someone to: `yori invite <session>`"),
        }
    }
}
