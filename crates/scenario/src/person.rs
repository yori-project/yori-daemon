//! People: actors with a name and a client, whose steps and expectations
//! are written in the product's words.
//!
//! A person's client is a **protocol** client (speaks `yori-proto` to the
//! daemon directly), or with `w.person("alice").cli()` the real **`yori`
//! command line** in a real terminal (`cli.rs`; their steps and checks are
//! in `person/at_cli.rs`), or a client of a kind an end adds
//! ([`AddedClient`]: the app's end's app people, through the real app's
//! automation socket). The words are the same for all.
//!
//! Steps (`start`, `attach`, `types`, `asks_to_drive`, ...) do what a
//! person does and return once the daemon has answered, when it answers.
//! Expectations (`sees`, `drives`, `is_refused`, ...) return an [`Expect`]
//! that waits for its condition; `never_saw` and `was_never_asked` check
//! at once and belong after a positive check (see scenarios.md).

mod across;
pub(crate) mod added_client;
mod at_cli;
mod builder;
mod chat;
mod checked_end;
mod control_checks;
mod conversation;
mod describe;
mod downloads;
mod events;
mod forwards;
mod invites;
mod kept;
mod leaving;
mod listing_checks;
mod orchestrate;
mod pairing;
mod ports;
mod private;
mod program;
mod redraws;
mod releases;
mod remote;
mod restart_checks;
mod screen_checks;
mod session_history;
mod shown;
mod ssh;
mod structure;
mod terminal_steps;
mod trust;
mod typing_timed;
mod worktree_sizes;
mod worktrees;

pub use builder::BuilderParts;
pub use chat::ChatRead;
pub use forwards::Forward;
pub use invites::Invite;
pub use ports::StartedServer;
pub use program::Program;
pub use remote::{FileRead, Run};
pub use structure::Pane;
pub use worktrees::{Removal, Shows};

use crate::cli::Cli;
use crate::client::{Client, TermView};
use crate::transcript::Steps;
use crate::{Machine, World};
use added_client::AddedClient;
use anyhow::{Result, anyhow, bail};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use yori_proto::Role;

/// A terminal on a machine, by name: the first terminal of a session a
/// person started with that name, or another started in that session
/// ([`Person::starts_another`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    machine: String,
    /// The session it is in.
    session: String,
    /// What the story calls it: its session's name for the first
    /// (`yori attach <name>`), its address for another (`pair/2`).
    name: String,
    /// Its address by number, `<name>/1`: how protocol people ask for it,
    /// and what the daemon calls it when they attach.
    address: String,
}

impl Terminal {
    /// The one terminal of the new session `name` on `machine`.
    fn first_in(machine: &Machine, name: &str) -> Terminal {
        Terminal {
            machine: machine.name().into(),
            session: name.into(),
            name: name.into(),
            address: format!("{name}/1"),
        }
    }

    /// The same terminal as a window at another machine's command line
    /// calls it (`yori attach --on <machine>`: `<session> on <machine>`),
    /// for a CLI person there ([`Person::peeks_at`]).
    pub fn from_another_machine(&self) -> Terminal {
        Terminal { name: format!("{} on {}", self.session, self.machine), ..self.clone() }
    }

    /// The same terminal called by its number (`api/1`), as a story calls
    /// the first terminal of a session once the session has others: `yori
    /// attach api` is refused then, asking which.
    pub fn numbered(&self) -> Terminal {
        Terminal { name: self.address.clone(), ..self.clone() }
    }

    /// Another terminal of this one's session, by its number there (`api/3`),
    /// which the story calls by that address: a helper a program in this
    /// one started with `yori run`.
    pub fn numbered_in_session(&self, number: u32) -> Terminal {
        self.named_in_session(&number.to_string())
    }

    /// Another terminal of this one's session, by the name it was given
    /// (`api/t`), which the story calls by that address: a helper started
    /// with `yori run --name t`.
    pub fn named_in_session(&self, name: &str) -> Terminal {
        let address = format!("{}/{name}", self.session);
        Terminal { machine: self.machine.clone(), session: self.session.clone(), name: address.clone(), address }
    }

    /// The terminal's name on its machine.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name of the machine it runs on.
    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// The name of the session it is in.
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Its address on its machine, `<session>/<number or name>` (`api/1`).
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The terminal called `name` in the session `session` on this one's
    /// machine, which the story calls by its address (`#a1b2/1`): one this
    /// terminal went on in, moved to a session of its own.
    pub fn in_another_session(&self, session: &str, name: &str) -> Terminal {
        let address = format!("{session}/{name}");
        Terminal { machine: self.machine.clone(), session: session.into(), name: address.clone(), address }
    }
}

impl fmt::Display for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// A person in the world. Cheap to clone.
#[derive(Clone)]
pub struct Person(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    name: String,
    /// The machine whose daemon they're connected to.
    machine: Machine,
    /// The machine they're at: `machine` itself, unless they connected to
    /// it across the run's network (`person/across.rs`).
    at: Machine,
    /// Their device key: every connection of theirs to an in-process
    /// machine is handed to its daemon with it.
    key: yori_net::PublicKey,
    /// Where they dialed the machine across the run's network, if they did:
    /// the address they dial it at again.
    dialed: Option<std::net::SocketAddr>,
    /// A protocol person's connection; `None` at the command line. One who
    /// reconnects across the network gets a new one in its place.
    client: Option<Swap>,
    /// A CLI person's windows; `None` for a protocol person.
    cli: Option<Cli>,
    /// A client of a kind an end adds (an app person's app); `None` for
    /// everyone else.
    added: Option<Arc<dyn AddedClient>>,
    /// The connection a protocol person's app watches sessions on, once
    /// they subscribe (`person/events.rs`).
    events: std::sync::Mutex<Option<Arc<Client>>>,
    steps: Arc<Steps>,
    /// Replies before this belong to steps before the latest one.
    last_step: AtomicUsize,
}

/// A protocol person's connection now: replaced when they reconnect.
pub(crate) struct Swap(std::sync::Mutex<Arc<Client>>);

impl Swap {
    pub(crate) fn new(c: Client) -> Swap {
        Swap(std::sync::Mutex::new(Arc::new(c)))
    }

    pub(crate) fn get(&self) -> Arc<Client> {
        self.0.lock().unwrap().clone()
    }

    /// `c` from now on; the old one is handed back.
    pub(crate) fn replace(&self, c: Client) -> Arc<Client> {
        std::mem::replace(&mut *self.0.lock().unwrap(), Arc::new(c))
    }
}

/// `w.person("kai")`: then `.owner_on(&m)` or `.joins(&m, Role::Editor)`;
/// `w.person("alice").cli().owner_on(&m)` for someone at the command line.
pub struct PersonBuilder<'w> {
    world: &'w mut World,
    name: String,
    cli: bool,
    answering: Option<crate::Answering>,
    /// The `yori` they run at the command line, if not their machine's own
    /// (`cli_running`).
    yori: Option<std::path::PathBuf>,
    /// The machine they're at, for connecting to another (`on`).
    at: Option<Machine>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 16 && name.chars().all(|c| c.is_ascii_lowercase())
}

fn an(role: Role) -> &'static str {
    match role {
        Role::Viewer => "a viewer",
        Role::Editor => "an editor",
        Role::Owner => "an owner",
    }
}

fn role_word(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Editor => "editor",
        Role::Owner => "owner",
    }
}

impl fmt::Display for Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.name)
    }
}

// Plumbing.
impl Person {
    /// Take a step called `what`: record it in the run's story as theirs,
    /// with how it ended. An end's own steps take theirs through this.
    pub async fn step<T>(&self, what: String, step: impl Future<Output = Result<T>>) -> Result<T> {
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// The steps of the run they are in, for an end's own steps and
    /// expectations to record theirs in ([`Expect::new`](crate::Expect::new)).
    pub fn steps(&self) -> &Arc<Steps> {
        &self.0.steps
    }

    /// Their client of a kind an end adds, if they use one: the end reaches
    /// its own kind through [`std::any::Any`].
    pub fn added_client(&self) -> Option<&dyn AddedClient> {
        self.0.added.as_deref()
    }

    /// Replies (titles, at the command line) from here on answer this
    /// step (for `is_refused`).
    fn begin_step(&self) {
        match (&self.0.client, &self.0.cli) {
            (Some(c), _) => self.0.last_step.store(c.get().mark(), Ordering::Relaxed),
            (None, Some(cli)) => cli.begin_step(),
            (None, None) => {}
        }
    }

    fn on_machine_of(&self, t: &Terminal) -> Result<()> {
        // A terminal on another machine, reached at the command line with
        // `--on` (its window is called `<session> on <machine>`).
        if self.0.cli.is_some() && t.name == format!("{} on {}", t.session, t.machine) {
            return Ok(());
        }
        if t.machine != self.0.machine.name() {
            bail!("{t} is on {}, and {self} is on {}", t.machine, self.0.machine.name());
        }
        Ok(())
    }

    /// Their protocol client.
    fn protocol(&self) -> Result<Arc<Client>> {
        if let Some(added) = &self.0.added {
            bail!("{self} uses {}, not a protocol client: this step isn't one they take", added.called());
        }
        let c =
            self.0.client.as_ref().ok_or_else(|| anyhow!("{self} is at the yori command line, not a protocol client"));
        c.map(Swap::get)
    }

    /// `p`'s member id in a terminal this protocol person sees: their own
    /// connection's, or for a CLI person (whose connection is their `yori`
    /// process's) the member with their name.
    fn member_id(&self, tv: &TermView) -> Option<u64> {
        match &self.0.client {
            Some(c) => Some(c.get().id),
            None => tv.presence.as_ref()?.members.iter().find(|m| m.name == self.0.name).map(|m| m.id),
        }
    }

    /// Whom to hand `t` over to: `to`'s member id as this person sees it.
    fn id_of(&self, to: &Person, t: &Terminal) -> Result<u64> {
        if let Some(c) = &to.0.client {
            to.client_for(t)?;
            return Ok(c.get().id);
        }
        let id = self.protocol()?.with(|v| v.terminal(&t.address).and_then(|tv| to.member_id(tv)));
        id.ok_or_else(|| anyhow!("{self} doesn't see {to} in {t}"))
    }

    fn client_on(&self, machine: &Machine) -> Result<Arc<Client>> {
        if machine.name() != self.0.machine.name() {
            bail!("{self} is on {}, not {}", self.0.machine.name(), machine.name());
        }
        self.protocol()
    }

    fn client_for(&self, t: &Terminal) -> Result<Arc<Client>> {
        if t.machine != self.0.machine.name() {
            bail!("{t} is on {}, and {self} is on {}", t.machine, self.0.machine.name());
        }
        self.protocol()
    }

    /// Their client, if it's attached to `t`: steps inside a terminal need that.
    fn attached_to(&self, t: &Terminal) -> Result<Arc<Client>> {
        let c = self.client_for(t)?;
        if c.with(|v| v.is_attached(&t.address)) {
            return Ok(c);
        }
        match c.with(|v| v.channels.values().cloned().collect::<Vec<_>>()) {
            others if others.is_empty() => bail!("{self} isn't attached to {t}"),
            others => bail!("{self} isn't attached to {t} (only to {})", others.join(", ")),
        }
    }

    pub(crate) fn has_name(&self, name: &str) -> bool {
        self.0.name == name
    }
}

/// How a step says someone types `text`, whatever their client: `types
/// "echo hi" and presses Enter`.
pub fn typing(text: &str) -> String {
    match text.strip_suffix('\r') {
        Some(line) if !line.chars().any(char::is_control) => format!("types {line:?} and presses Enter"),
        _ => format!("types {text:?}"),
    }
}

#[cfg(test)]
mod tests;
