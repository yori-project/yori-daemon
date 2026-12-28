//! Sharing sessions and machines: `yori invite`, `history`, `chat`, `join`,
//! `pair` and `connect`.

use super::On;
use super::invite_command::InviteArgs;
use crate::machines::Target;
use crate::{chat, connect, history, join, orchestrated, pair, saying};
use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;

/// The commands that share sessions and machines.
#[derive(Subcommand)]
pub(crate) enum SharingCommand {
    /// Invite someone to a session with a key code, as a viewer (the
    /// default) or an editor: prints the code, then asks you to confirm
    /// each person who joins with it by comparing a code on both screens.
    /// The code works for 10 minutes and one join. Treat it as known to
    /// whatever machine the joiner reaches with it: the code you both
    /// compare is what lets only them in. `yori invite ls` lists the live
    /// invites, `yori invite rm <id>` takes one away. With `--on`, a session
    /// on another machine this home is an owner of: its key code is that
    /// machine's, and joins are confirmed here.
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Invite(InviteArgs),
    /// A session's history, as its machine keeps it (an owner of the
    /// machine only): who joined and left, who drove what and when, roles
    /// given, changed and taken away, invites made, used and ended, and
    /// terminals started and ended; never what was typed or shown. Oldest
    /// first, one line each; `--json`, one object per entry, is the export.
    /// `--ended` lists the sessions removed whose history is kept (30
    /// days), or reads one of them (by its name or id).
    History {
        /// The session: its name or id (`#9e3779b97f4a7c15`).
        session: Option<String>,
        /// The sessions that ended (removed) whose history is still kept.
        #[arg(long)]
        ended: bool,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        on: On,
    },
    /// A session's chat, end to end encrypted: print it, or
    /// send to it; `--devices` lists who is in it and who waits to be
    /// let in, `--add` lets one in.
    Chat(chat::Args),
    /// Join a session with the key code someone gave you (`yori invite`
    /// there): you both compare a code on your screens, and once you both
    /// say yes you are attached to it. The machine you reach can learn the
    /// key code, so only say yes when the codes match.
    Join {
        /// The key code, like otter-lamp-49-river.
        code: String,
        /// Where the machine that invited you is: a host name or an IP
        /// address, with a port if it isn't 4710, or its `y1:` address.
        #[arg(long)]
        at: Option<String>,
        /// The name you are shown by there (this machine's name if not given).
        #[arg(long)]
        name: Option<String>,
    },
    /// Pair this machine with another by matching a six-digit code shown on
    /// both screens. With no address, wait here for a machine to dial in
    /// (for 5 minutes, or one pairing): it will be let in as an owner of
    /// this machine. With an address, pair with the machine there, which
    /// must be waiting: it will let this machine in as its owner.
    Pair {
        /// Where the other machine is: a host name or an IP address, with a
        /// port if it isn't 4710, or the `y1:` address it showed.
        address: Option<String>,
        /// Its key, as `yori key` prints it there: any other is refused.
        #[arg(long, requires = "address")]
        key: Option<String>,
        /// Both ways: each machine lets the other in as an owner.
        #[arg(long)]
        both: bool,
        /// What to call it here (what it calls itself otherwise).
        #[arg(long)]
        name: Option<String>,
        /// List the machines announcing themselves on this network, and pair
        /// with the one you pick.
        #[arg(long, conflicts_with_all = ["address", "key"])]
        nearby: bool,
        /// Wait for a machine outside this one's networks: shows the `y1:`
        /// address it pairs with, through this machine's relay.
        #[arg(long, conflicts_with_all = ["address", "nearby"])]
        anywhere: bool,
        #[command(flatten)]
        on: On,
    },
    /// Install Yori on a server you reach by SSH, for your user there (in
    /// its home; no root, never sudo), and let this machine in there as its
    /// owner, in one step. ssh asks you whatever it needs (host keys,
    /// passwords); then this shows what it will do and asks. A Linux server
    /// gets the static build (`just server-builds`), a Mac of this Mac's
    /// kind this build. Run it again to update the server, keeping its
    /// terminals; `--uninstall` takes Yori off it.
    Connect {
        /// Where ssh goes: `user@host`, or a host from your ssh config.
        destination: String,
        /// What to call the server here (what it calls itself otherwise).
        #[arg(long)]
        name: Option<String>,
        /// The SSH port, if it isn't the one ssh would use.
        #[arg(long)]
        port: Option<u16>,
        /// Take Yori off the server: end its terminals, stop its daemon and
        /// remove everything it put there. Says what ends first, and asks.
        #[arg(long, conflicts_with = "name")]
        uninstall: bool,
        /// Also append what it does to FILE, one JSON object a line, as it
        /// goes (for the app to follow; made private if missing, never
        /// truncated). What it prints and asks is the same.
        #[arg(long, value_name = "FILE")]
        events: Option<PathBuf>,
        /// Answer its own questions yes, as if typed (the plan's "Go on?",
        /// and turning lingering on), saying so: what the app's Add a
        /// machine does. ssh's own questions are still ssh's.
        #[arg(long)]
        yes: bool,
        /// Trust the server's host key the first time it's seen, without
        /// asking (ssh's `StrictHostKeyChecking=accept-new`); a key that
        /// changes later is still refused.
        #[arg(long)]
        accept_new_host_key: bool,
        /// Leave coding agents' settings on the server untouched instead of
        /// running `yori setup-agents` after installing.
        #[arg(long, conflicts_with = "uninstall")]
        no_agents: bool,
    },
}

impl SharingCommand {
    /// Run it.
    pub(crate) async fn run(self, dials: &yori_client::Dials, saying: &saying::Saying) -> Result<()> {
        match self {
            SharingCommand::Invite(asked) => asked.run(dials).await,
            SharingCommand::Chat(args) => {
                let json = args.json;
                orchestrated(json, chat::run(args.into(), json, dials), dials).await
            }
            SharingCommand::Join { code, at, name } => join::join(code, at, name, dials, saying).await,
            SharingCommand::History { session, ended, json, on } => {
                history::run(Target::of(on.on.as_deref()).await?, session, ended, json, dials).await
            }
            SharingCommand::Connect {
                destination,
                name,
                port,
                uninstall,
                events,
                yes,
                accept_new_host_key,
                no_agents,
            } => {
                connect::run(connect::Connect {
                    destination,
                    name,
                    port,
                    uninstall,
                    events,
                    yes,
                    accept_new_host_key,
                    no_agents,
                })
                .await
            }
            SharingCommand::Pair { address, key, both, name, nearby, anywhere, on } => {
                pair::run(on.on.as_deref(), dials, pair::Pair { address, key, both, name, nearby, anywhere }).await
            }
        }
    }
}
