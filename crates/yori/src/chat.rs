//! `yori chat`: a session's chat at the
//! command line, through the protocol as the app's: the client crate
//! (`yori_client::session_chat`) does every step of the chat's
//! cryptography in this home, and keeps it in its chat folder; what is
//! here is the command line's: its flags, words and exit codes.
//!
//! - `yori chat <session> [--follow] [--json]`: the chat, one line per
//!   entry ([`read`]).
//! - `yori chat <session> <text|->`: send ([`send`]).
//! - `yori chat <session> --devices`, `--add <device> [--yes]`: who is
//!   in the chat and who waits, and letting one in by hand ([`devices`]).
//! - `yori chat <session> --accept <device>`: a person's acceptance of a
//!   welcome offered to this home ([`accept`]).
//! - `yori chat <session> --remove <device> [--yes]`: an owner's removal
//!   of a device from the chat ([`remove`]).
//! - `yori chat <session> --drop [--yes]`: an owner's drop of a chat
//!   stuck on its machine ([`drop`]).
//!
//! Each acts as this home, on the session's machine (`--on`, or this
//! one). From inside a terminal, `yori chat` is for this machine's own
//! sessions: the session's machine decides whether the terminal's starter
//! is its own user, so `--on` isn't taken
//! there. Exit codes and `--json` as
//! [`outcome`] says.

mod accept;
mod add;
mod devices;
mod drop;
mod joiner;
mod named;
mod outcome;
mod printed;
mod read;
mod remove;
mod send;
mod transcript;
mod words;

use crate::orchestrate::{Ended, usage};
pub use joiner::let_into_chat;
use outcome::{failed, refused};
pub use read::Reading;
use yori_client::session_chat::{Backlog, ChatEvent, ChatStatus, DeviceNames, SessionChat};
use yori_client::{Client, SessionId};

/// What was asked of a session's chat.
pub enum Asked {
    /// Print it, once or following it.
    Read(Reading),
    /// Send this text (`-`: stdin's).
    Send(String),
    /// The devices in it, and those waiting.
    Devices,
    /// Let the waiting device `who` names in, asking first or not.
    Add { who: String, confirm: add::Confirm },
    /// Take the device `who` names out of the chat, asking first or not.
    Remove { who: String, confirm: add::Confirm },
    /// Accept the welcome offered from the device `who` names.
    Accept { who: String },
    /// Drop the chat stuck on its machine, asking first or not.
    Drop { confirm: add::Confirm },
}

/// `yori chat`'s arguments.
#[derive(clap::Args)]
pub struct Args {
    /// The session: its name or id (`#9e3779b97f4a7c15`).
    session: String,
    /// Send this (`-` reads it from stdin), at most 4 KiB.
    text: Option<String>,
    /// Keep printing what is said, until the chat ends or Ctrl-C.
    #[arg(long, conflicts_with_all = ["text", "devices", "add", "remove"])]
    follow: bool,
    /// The devices in the chat, and those waiting to be let in.
    #[arg(long, conflicts_with_all = ["text", "add", "remove"])]
    devices: bool,
    /// Let a waiting device in: its name here, or at least 8 hex digits of its fingerprint.
    #[arg(long, value_name = "DEVICE", conflicts_with_all = ["text", "remove"])]
    add: Option<String>,
    /// Take a device out of the chat, at an owner's device: named as for --add. It keeps its role and waits.
    #[arg(long, value_name = "DEVICE", conflicts_with = "text")]
    remove: Option<String>,
    /// Accept the welcome a device offers this home into the chat: its name here, or at least 8 hex digits of its fingerprint.
    #[arg(long, value_name = "DEVICE", conflicts_with_all = ["text", "add", "remove", "devices", "follow", "drop"])]
    accept: Option<String>,
    /// Drop the session's chat that is stuck on its machine (its files can't be read there, or its relay keys can't be loaded): at an owner's device.
    #[arg(long, conflicts_with_all = ["text", "add", "remove", "devices", "follow"])]
    drop: bool,
    /// Let it in, take it out, or drop it, without asking.
    #[arg(long)]
    yes: bool,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    on: crate::On,
}

impl From<Args> for Chat {
    fn from(args: Args) -> Chat {
        let confirm = if args.yes { add::Confirm::Given } else { add::Confirm::Ask };
        let asked = match (args.text, args.add, args.remove) {
            (Some(text), ..) => Asked::Send(text),
            (None, Some(who), _) => Asked::Add { who, confirm },
            (None, None, Some(who)) => Asked::Remove { who, confirm },
            (None, None, None) if args.accept.is_some() => Asked::Accept { who: args.accept.unwrap_or_default() },
            (None, None, None) if args.drop => Asked::Drop { confirm },
            (None, None, None) if args.devices => Asked::Devices,
            (None, None, None) if args.follow => Asked::Read(Reading::Follow),
            (None, None, None) => Asked::Read(Reading::Once),
        };
        Chat { session: args.session, asked, on: args.on.on }
    }
}

/// `yori chat`, asked of `session` (its name or id), on `on`'s machine
/// or this one.
pub struct Chat {
    pub session: String,
    pub asked: Asked,
    pub on: Option<String>,
}

/// Run it: what it came to, for its exit code and `--json`.
pub async fn run(chat: Chat, json: bool, dials: &yori_client::Dials) -> Ended {
    ran(chat, json, dials).await.unwrap_or_else(|ended| ended)
}

async fn ran(chat: Chat, json: bool, dials: &yori_client::Dials) -> Result<Ended, Ended> {
    let Chat { session, asked, on } = chat;
    let open = |backlog| Opened::open(&session, on.as_deref(), backlog, dials);
    Ok(match asked {
        Asked::Read(reading) => read::read(open(Backlog::All).await?, reading, json).await,
        Asked::Send(given) => {
            let text = send::text(&given)?;
            send::send(open(Backlog::Nothing).await?, text).await
        }
        Asked::Devices => devices::list(open(Backlog::Nothing).await?).await,
        Asked::Add { who, confirm } => add::add(open(Backlog::Nothing).await?, &who, confirm).await,
        Asked::Remove { who, confirm } => remove::remove(open(Backlog::Nothing).await?, &who, confirm).await,
        Asked::Accept { who } => accept::accept(open(Backlog::Nothing).await?, &who).await,
        Asked::Drop { confirm } => drop::drop_stuck(open(Backlog::Nothing).await?, confirm).await,
    })
}

/// A session's chat, open as this home, and the names this home gives
/// devices.
pub struct Opened {
    chat: SessionChat,
    names: DeviceNames,
    /// The session as it was asked for.
    session: String,
    /// The clients the chat is open on, kept for as long as it is.
    _clients: (Client, Option<Client>),
}

/// This home's clients of `session`'s machine, not yet in its chat.
pub struct Connected {
    here: Client,
    /// The session's machine, when it isn't this one.
    there: Option<Client>,
    names: DeviceNames,
    session: String,
}

impl Connected {
    /// Reaches `session`'s machine as this home, through this process's
    /// `dials`: this one, or `on`, which is refused from inside a terminal.
    async fn to(session: &str, on: Option<&str>, dials: &yori_client::Dials) -> Result<Connected, Ended> {
        let options = crate::attach::options(dials).map_err(|e| refused("no_daemon", format!("{e:#}"), session))?;
        let here = Client::connect_with(options.clone()).await.map_err(|e| failed(&e, session))?;
        let names = DeviceNames::of(&here).await.map_err(|e| failed(&e, session))?;
        let there = match on {
            None => None,
            Some(machine) => {
                if here.caller().await.map_err(|e| failed(&e, session))?.is_some() {
                    return Err(usage("from inside a terminal, yori chat is for this machine's sessions: no --on"));
                }
                Some(Client::connect_to_with(options, machine).await.map_err(|e| failed(&e, session))?)
            }
        };
        Ok(Connected { here, there, names, session: session.to_string() })
    }

    /// The client of the session's machine.
    fn client(&self) -> &Client {
        self.there.as_ref().unwrap_or(&self.here)
    }

    /// Opens the session's chat as this home.
    fn open(self, backlog: Backlog) -> Result<Opened, Ended> {
        let chat =
            self.client().chat(&SessionId::new(&self.session), backlog).map_err(|e| failed(&e, &self.session))?;
        Ok(Opened { chat, names: self.names, session: self.session, _clients: (self.here, self.there) })
    }
}

impl Opened {
    /// Opens `session`'s chat as this home on its machine: this one's,
    /// or `on`'s, refused from inside a terminal.
    async fn open(
        session: &str,
        on: Option<&str>,
        backlog: Backlog,
        dials: &yori_client::Dials,
    ) -> Result<Opened, Ended> {
        Connected::to(session, on, dials).await?.open(backlog)
    }

    /// Takes what the chat tells until it is up to date: its status then;
    /// or how it ended, or that its machine isn't answering.
    async fn up_to_date(&mut self) -> Result<ChatStatus, Ended> {
        let mut status = None;
        loop {
            let Some(event) = self.chat.next().await else {
                return Err(refused("closed", format!("{}'s chat closed", self.session), &self.session));
            };
            match (event, &status) {
                (ChatEvent::Status(now), _) => status = Some(now),
                (ChatEvent::UpToDate, Some(now)) => return Ok(now.clone()),
                (event, _) => {
                    if let Some(ended) = self.over(event) {
                        return Err(ended);
                    }
                }
            }
        }
    }

    /// How a one-off command ends on `event`, if it does: the chat ended
    /// or failed, or its machine isn't answering.
    fn over(&self, event: ChatEvent) -> Option<Ended> {
        let session = &self.session;
        let why = match event {
            ChatEvent::Ended(end) => words::end(&end, session),
            ChatEvent::Failed(failure) => words::failure(&failure),
            ChatEvent::Away => words::Why { why: "away", words: format!("{session}'s machine isn't answering") },
            _ => return None,
        };
        Some(refused(why.why, why.words, session))
    }

    /// Why the chat is over, once the client crate said so (`error`): how
    /// it ended, in its words, when it said.
    async fn why_over(&mut self, error: &yori_client::Error) -> Ended {
        while let Some(event) = self.chat.next().await {
            if let Some(ended) = self.over(event) {
                return ended;
            }
        }
        failed(error, &self.session)
    }
}
