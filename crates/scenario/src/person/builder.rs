//! How a person comes into a run: their client kind and their terminal's
//! answers, the machine they own or join with a role, and a person with a
//! client of a kind an end adds.

use crate::cli::CommandLineSetup;
use crate::person::{AddedClient, Inner, Person, PersonBuilder, Swap, an, at_cli, valid_name};
use crate::{Machine, World};
use anyhow::{Result, bail};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use yori_proto::Role;

/// What a [`PersonBuilder`] was told, handed to an end that makes a person
/// with a client of its own kind ([`PersonBuilder::into_parts`],
/// [`Person::with_added`]).
pub struct BuilderParts<'w> {
    /// The run they join.
    pub world: &'w mut World,
    /// Their name, not yet checked ([`Person::is_valid_name`]).
    pub name: String,
    /// The machine they're at (`on`), if it was said.
    pub at: Option<Machine>,
    /// Whether they were put at the command line (`cli`).
    pub cli: bool,
}

impl<'w> PersonBuilder<'w> {
    pub(crate) fn new(world: &'w mut World, name: &str) -> Self {
        PersonBuilder { world, name: name.into(), cli: false, answering: None, yori: None, at: None }
    }

    /// They use the real `yori` command line in a real terminal (80x24)
    /// with the machine's `YORI_HOME`. It reaches the daemon through the
    /// machine's socket, which makes everyone an owner.
    pub fn cli(mut self) -> Self {
        self.cli = true;
        self
    }

    /// At the command line, running `yori` (a release's, fetched and
    /// checked by its end) in place of their machine's own: what one
    /// release's command line does with another's daemon.
    pub fn cli_running(mut self, yori: &Path) -> Self {
        self.cli = true;
        self.yori = Some(yori.to_path_buf());
        self
    }

    /// At the command line, in a terminal that answers what it is asked,
    /// as real ones do (`yori attach` asks about the person's look): the
    /// first answer a window gives after `timing.first`, every later one
    /// after `timing.rest`. Without this their terminal answers nothing.
    pub fn answering(mut self, timing: crate::Answering) -> Self {
        self.cli = true;
        self.answering = Some(timing);
        self
    }

    /// What this builder was told, for an end that makes a person with a
    /// client of its own kind.
    pub fn into_parts(self) -> BuilderParts<'w> {
        let PersonBuilder { world, name, cli, at, .. } = self;
        BuilderParts { world, name, at, cli }
    }

    /// Join `machine` as one of its owners (on a process machine, through
    /// its local socket, like the person at that machine).
    pub async fn owner_on(self, machine: &Machine) -> Result<Person> {
        self.joins(machine, Role::Owner).await
    }

    /// Join `machine` with exactly `role`. Viewers and editors need an
    /// in-process machine until networking exists.
    pub async fn joins(self, machine: &Machine, role: Role) -> Result<Person> {
        let PersonBuilder { world, name, cli, answering, yori, at, .. } = self;
        if let Some(at) = at.filter(|at| at.name() != machine.name()) {
            bail!(
                "{name} is at {}: `.connects_to(&{})` reaches {} across the network; `joins` is for someone at it",
                at.name(),
                machine.name(),
                machine.name()
            );
        }
        let steps = world.steps();
        let mut what = format!("joins {} as {}", machine.name(), an(role));
        if cli {
            what.push_str(", at the yori command line");
        }
        if let Some(yori) = &yori {
            what.push_str(&format!(" running {}", yori.display()));
        }
        let person = steps
            .record(&name, what, async {
                if !valid_name(&name) {
                    bail!("a person's name is lower case letters, not {name:?}");
                }
                if world.has_person(&name) {
                    bail!("there is already a person called {name}");
                }
                let key = yori_net::DeviceKey::generate()?.public();
                let (client, cli) = if cli {
                    (None, Some(at_cli::joins(world, machine, &name, role, CommandLineSetup { answering, yori })?))
                } else {
                    let client = machine.connect_as(&name, role, key).await?;
                    if client.role != role {
                        bail!("{name} asked to join as {role:?} but the daemon granted {:?}", client.role);
                    }
                    (Some(client), None)
                };
                Ok(Person(Arc::new(Inner {
                    name: name.clone(),
                    machine: machine.clone(),
                    at: machine.clone(),
                    key,
                    dialed: None,
                    client: client.map(Swap::new),
                    cli,
                    added: None,
                    events: std::sync::Mutex::new(None),
                    steps: steps.clone(),
                    last_step: AtomicUsize::new(0),
                })))
            })
            .await?;
        world.add_person(person.clone());
        Ok(person)
    }
}

impl Person {
    /// Whether `name` may be a person's: 1 to 16 lower case letters.
    pub fn is_valid_name(name: &str) -> bool {
        valid_name(name)
    }

    /// `name`, at `at`, using `added`, a client of a kind an end adds: a
    /// person of `world` from now on. Their key is their own, which nothing
    /// uses: an added client's connections are its own.
    pub fn with_added(world: &mut World, name: &str, at: &Machine, added: Arc<dyn AddedClient>) -> Result<Person> {
        let key = yori_net::DeviceKey::generate()?.public();
        let person = Person(Arc::new(Inner {
            name: name.into(),
            machine: at.clone(),
            at: at.clone(),
            key,
            dialed: None,
            client: None::<Swap>,
            cli: None,
            added: Some(added),
            events: std::sync::Mutex::new(None),
            steps: world.steps(),
            last_step: AtomicUsize::new(0),
        }));
        world.add_person(person.clone());
        Ok(person)
    }
}
