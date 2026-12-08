//! `yori trust`'s commands.

use super::invite_command::InviteRole;
use clap::Subcommand;

/// `yori trust`'s commands. Someone is named by their name
/// here, or by at least 8 hex digits of their fingerprint.
#[derive(Subcommand)]
pub(crate) enum TrustCommand {
    /// List the devices and members, with how each was added and when.
    Ls {
        #[arg(long)]
        json: bool,
    },
    /// Stop trusting someone: entirely, or only in one session. Says what
    /// ends first (their connections are cut off at once) and asks.
    Rm {
        who: String,
        /// Only their role in this session.
        #[arg(long)]
        session: Option<String>,
        /// Don't ask.
        #[arg(long)]
        yes: bool,
    },
    /// Call a device or member something else here (a label: everything is
    /// decided by key).
    Name { who: String, name: String },
    /// Change a member's role in one session where they have one: viewer
    /// (watch) or editor (also drive when given control, and start
    /// terminals). Every connection of theirs takes it at once: lowered to
    /// viewer while driving, they stop driving there and then.
    Role {
        who: String,
        /// The session.
        #[arg(long)]
        session: String,
        /// Their role there from now on.
        #[arg(value_enum)]
        role: InviteRole,
    },
    /// Trust a device as an owner of this machine (what `yori connect`
    /// runs on a server over SSH). Only on this machine, never over the
    /// network.
    Add {
        /// Its key, as `yori key` prints it there; `-` reads it from stdin.
        #[arg(long)]
        device: String,
        /// What to call it here; `-` reads it from stdin (after the key).
        #[arg(long)]
        name: String,
        /// Print one JSON object: this machine's name, fingerprint, key and
        /// the port it listens on (or why it doesn't), and the device as
        /// trusted here.
        #[arg(long)]
        json: bool,
    },
}
