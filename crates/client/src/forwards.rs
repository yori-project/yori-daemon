//! Forwards (product.md, Forward): one of a machine's ports opened on this
//! device's loopback, held by this device's daemon. The [`Client`] calls
//! that open, stop and list them, and the list kept current
//! ([`ForwardList`]). Each is asked of this machine's own daemon, by an
//! Owner of it: the daemon decides, and says every refusal in its own
//! words (`nothing listens on build:3000`); nothing here checks first.

use crate::{Client, Error, Fingerprint, Runtime};
use std::sync::Arc;
use tokio::sync::watch;

/// One forward this device's daemon holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    /// The machine's name in this home (its short fingerprint when it has
    /// none).
    pub machine: String,
    /// The machine's fingerprint: whose port it is, whatever its name.
    pub fingerprint: Fingerprint,
    /// The port on the machine's loopback.
    pub port: u16,
    /// The port it listens at here, on `127.0.0.1` and `::1`.
    pub local: u16,
    /// Something listened at `port` on the machine when it last answered
    /// a TCP connection to it, as the answer came (when the forward was
    /// opened, before any). A forward whose
    /// port doesn't listen stays open, and each connection to it is
    /// refused at once.
    pub listening: bool,
}

/// A forward opened: what [`Client::forward`] gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forwarded {
    /// The forward, listening here.
    pub forward: Forward,
    /// Why it listens at another port than the machine's though no local
    /// port was asked for, in the daemon's words (`port 3000 is taken
    /// here: …`). `None` when it listens at the machine's port, at the one
    /// asked for, or was held already.
    pub elsewhere: Option<String>,
}

impl Client {
    /// Forward `port` on `machine` (its name, or a fingerprint prefix of at
    /// least 8 hex digits) to this device: this machine's daemon listens on
    /// its loopback at `local` when given, else at the same port when it is
    /// free here, else at one the system picks, and answers once it does.
    /// A forward it holds already is given as it is. On a client of this
    /// machine's daemon, an Owner of it (`yori forward`).
    pub async fn forward(&self, machine: &str, port: u16, local: Option<u16>) -> Result<Forwarded, Error> {
        let (core, machine) = (self.core.clone(), machine.to_string());
        self.runtime.run(async move { core.forward(machine, port, local).await }).await?
    }

    /// Stop forwarding `port` on `machine` (as [`Forward::machine`] names
    /// it, or as [`Client::forward`] takes it): it listens here no more,
    /// and its TCP connections end.
    pub async fn stop_forward(&self, machine: &str, port: u16) -> Result<(), Error> {
        let (core, machine) = (self.core.clone(), machine.to_string());
        self.runtime.run(async move { core.stop_forward(machine, port).await }).await?
    }

    /// Every forward this machine's daemon holds, asked now.
    pub async fn forwards(&self) -> Result<Vec<Forward>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.forwards().await }).await?
    }

    /// The forwards this machine's daemon holds, as it tells them, kept
    /// current: it tells every Owner's client of its own socket right after
    /// its `Welcome` and each time they change (one opened or stopped, by
    /// any client of this home, or its port found listening or not).
    /// Nothing is asked or polled. Its forwards end with the daemon, so
    /// none is told while there is no connection (`None`, as
    /// [`Client::build`]); a daemon that answers again tells its own.
    pub fn forward_list(&self) -> ForwardList {
        ForwardList { list: self.core.forwards_told(), _runtime: self.runtime.clone() }
    }
}

/// The forwards this machine's daemon holds, as it told them last:
/// [`Client::forward_list`].
pub struct ForwardList {
    list: watch::Receiver<Option<Vec<Forward>>>,
    _runtime: Arc<Runtime>,
}

impl ForwardList {
    /// The forwards told last; `None` until the daemon tells them (it tells
    /// an Owner of the machine only, on its own socket), and while there is
    /// no connection.
    pub fn now(&self) -> Option<Vec<Forward>> {
        self.list.borrow().clone()
    }

    /// What is told once it has changed (the latest, if it changed several
    /// times meanwhile; `None` while there is no connection); `None` once
    /// the client has shut down.
    pub async fn next(&mut self) -> Option<Option<Vec<Forward>>> {
        self.list.changed().await.ok()?;
        Some(self.list.borrow_and_update().clone())
    }
}
