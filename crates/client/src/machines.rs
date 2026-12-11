//! The machines this home dials, and how the one a client reaches is
//! doing: the [`Client`] calls that ask for and change them, and the
//! lists kept current ([`MachineList`], [`MachineStates`]).

use crate::{Build, Client, Error, Machine, MachineState, Runtime, SshAddress, ThisMachine, session_chat, v17};
use std::sync::Arc;
use tokio::sync::watch;

impl Client {
    /// The machines this home dials (on a client of this machine's
    /// daemon), each with what it gives this home there.
    pub async fn machines(&self) -> Result<Vec<Machine>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.machines().await }).await?
    }

    /// Ask the daemon to update its machine to `version` (the latest
    /// release with none): it starts its
    /// own `yori update`, detached, and answers once it has. An Owner of
    /// the machine only; [`Feature::Update`](crate::Feature::Update) says whether it can.
    pub async fn update(&self, version: Option<String>) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.update(version).await }).await?
    }

    /// How the machine's last update went, as its daemon now says.
    pub async fn last_update(&self) -> Result<Option<yori_proto::UpdateReport>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.last_update().await }).await?
    }

    /// The daemon's build, as `Status` says it: its release (`0.2.0`), the
    /// hash of its binary and how it was made, the same whichever major the
    /// connection speaks. An Owner of the machine only.
    pub async fn version(&self) -> Result<Build, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.version().await }).await?
    }

    /// The machines this home dials (on a client of this machine's daemon,
    /// an Owner of it), kept current: read once, then again
    /// whenever its daemon says they changed (one added, removed, renamed,
    /// its addresses changed, or a refusal kept or cleared, by this client or
    /// any other, the command line's included) and after every reconnect.
    /// Nothing is polled.
    pub fn machine_list(&self) -> MachineList {
        let (machines, first) = self.core.subscribe_machines();
        if first && let Some(rt) = self.runtime.rt.as_ref() {
            let task = rt.spawn(v17::machines::keep_machines(Arc::downgrade(&self.core), self.core.reread()));
            self.runtime.tasks.lock().unwrap().push(task);
        }
        MachineList { machines, _runtime: self.runtime.clone() }
    }

    /// Read the machines this home dials again now, for its
    /// [`Client::machine_list`] (a backstop: its daemon says when they
    /// change). Reads are made one at a time, in order, so a list is never
    /// replaced by an older one.
    pub fn read_machines_again(&self) {
        self.core.reread().notify_one();
    }

    /// Dial the machine `machine` no more (on a client of this machine's
    /// daemon, an Owner of it): its name, or a fingerprint prefix of at
    /// least 8 hex digits. Its sessions stay as they are there; this home
    /// just stops reaching it (`yori machines rm`).
    pub async fn forget(&self, machine: &str) -> Result<(), Error> {
        let (core, machine) = (self.core.clone(), machine.to_string());
        self.runtime.run(async move { session_chat::forget_machine(&core, &machine).await }).await?
    }

    /// Dial the machine whose key is `key` (as `yori key` prints it there:
    /// a pasted device key) as `name`, at `addresses` (a host name or an
    /// IP address each, with a port if it isn't 4710), from now on: on a
    /// client of this machine's daemon, an Owner of it (`yori machines
    /// add`). That machine must already trust this one
    /// (`yori trust add` there): it decides, and refuses this home's key
    /// otherwise. A machine dialed already keeps its name and gets these
    /// addresses first. The machine as this home dials it now.
    pub async fn add_machine(&self, key: &str, name: &str, addresses: &[String]) -> Result<Machine, Error> {
        let key = *yori_net::PublicKey::parse(key.trim()).map_err(|e| Error::NotAnswered(format!("{e:#}")))?.as_bytes();
        if addresses.is_empty() {
            return Err(Error::NotAnswered("where is it? a machine needs an address to be dialed at".into()));
        }
        let (core, name, addresses) = (self.core.clone(), name.to_string(), addresses.to_vec());
        self.runtime.run(async move { core.add_machine(key, &name, &addresses).await }).await?
    }

    /// Give the machine `machine` (its name, or a fingerprint prefix of at
    /// least 8 hex digits) the SSH address this home opens its folders in
    /// an editor over, or with `None` take it away (on a client of this
    /// machine's daemon, an Owner of it: `yori machines ssh`).
    /// One that can't be an address ([`SshAddress::problem`]) is refused,
    /// saying why, changing nothing. Every client of this home hears it
    /// ([`Client::machine_list`]).
    pub async fn set_ssh(&self, machine: &str, ssh: Option<SshAddress>) -> Result<(), Error> {
        if let Some(why) = ssh.as_ref().and_then(SshAddress::problem) {
            return Err(Error::NotAnswered(why));
        }
        let (core, machine) = (self.core.clone(), machine.to_string());
        self.runtime.run(async move { core.set_ssh(&machine, ssh).await }).await?
    }

    /// Call the machine `machine` (its name, or a fingerprint prefix of at
    /// least 8 hex digits: the app gives its whole fingerprint, so a rename
    /// made elsewhere meanwhile can't send this one to another machine)
    /// `name` here, on a client of this machine's daemon, an Owner of it
    /// (`yori machines name`). A name is a label: the machine
    /// is still dialed by its key. The daemon's rules decide: it keeps the
    /// name cleaned (`/` and `:` made `-`, unsafe characters dropped, cut
    /// at 64 characters), refuses one that is blank, reads as a key or is
    /// another machine's, and a refusal comes back in its words, changing
    /// nothing. Every client of this home hears what it keeps
    /// ([`Client::machine_list`]).
    pub async fn name_machine(&self, machine: &str, name: &str) -> Result<(), Error> {
        let (core, machine, name) = (self.core.clone(), machine.to_string(), name.to_string());
        self.runtime.run(async move { core.name_machine(&machine, &name).await }).await?
    }

    /// This machine's name and fingerprint, as other machines know it.
    pub async fn key(&self) -> Result<ThisMachine, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.key().await }).await?
    }

    /// How the machine this client reaches is doing:
    /// [`MachineState::Local`] for this machine's daemon; for another,
    /// `Connecting`, `Online` with its round trip, `NotAnswering` once
    /// nothing has come from it for 10 s, `Offline` with why, or
    /// `NotTrusted` once it has refused this home's key (it is then tried
    /// no more), now and at each change. Checked only while this client is kept.
    pub fn state(&self) -> MachineStates {
        MachineStates { state: self.core.state(), _runtime: self.runtime.clone() }
    }
}

/// How a machine is doing, kept current: [`Client::state`].
pub struct MachineStates {
    state: watch::Receiver<MachineState>,
    _runtime: Arc<Runtime>,
}

impl MachineStates {
    /// As it is now.
    pub fn now(&self) -> MachineState {
        self.state.borrow().clone()
    }

    /// The next change: `None` once the client has gone.
    pub async fn next(&mut self) -> Option<MachineState> {
        self.state.changed().await.ok()?;
        Some(self.state.borrow_and_update().clone())
    }
}

/// The machines this home dials, kept current: [`Client::machine_list`].
pub struct MachineList {
    machines: watch::Receiver<Option<Vec<Machine>>>,
    _runtime: Arc<Runtime>,
}

impl MachineList {
    /// The machines as last read (`None` before the first read).
    pub fn now(&self) -> Option<Vec<Machine>> {
        self.machines.borrow().clone()
    }

    /// The machines once they have changed (the latest, if they changed
    /// several times meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Vec<Machine>> {
        loop {
            self.machines.changed().await.ok()?;
            if let Some(list) = self.machines.borrow_and_update().clone() {
                return Some(list);
            }
        }
    }
}
