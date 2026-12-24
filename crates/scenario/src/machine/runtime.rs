//! A machine's daemon of a kind an end adds. The core runs `yori daemon` as a
//! process itself; any other kind (the daemon's end's daemon in the harness's
//! own process, for people with exact roles) comes as a [`DaemonRuntime`],
//! started by its end's [`AddedKind`].

use anyhow::Result;
use futures_util::future::BoxFuture;
use std::any::Any;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::DuplexStream;
use yori_net::PublicKey;
use yori_proto::Role;

/// A person's grants in the sessions they join, as the daemon kind that
/// admitted them keeps them: the core holds them unread, and gives them back
/// for another connection of the same person's.
pub type Grants = Arc<dyn Any + Send + Sync>;

/// A machine's daemon of a kind an end adds, running.
pub trait DaemonRuntime: Any + Send + Sync {
    /// What its kind is called where the story and the report list the
    /// run's machines (`in-process`).
    fn kind_name(&self) -> &'static str;

    /// Admit a person as `role`, by `key`: the stream their client speaks
    /// on, and, for a role short of owner, their grants: `shared`, another
    /// of their connections', when given.
    fn admit(&self, role: Role, key: PublicKey, shared: Option<Grants>) -> Result<(DuplexStream, Option<Grants>)>;

    /// The person whose `grants` these are has `role` in the session called
    /// `session` from now on, if it exists.
    fn grant(&self, grants: &Grants, role: Role, session: &str);

    /// Whether it is still up.
    fn is_up(&self) -> bool;

    /// Its holders: whether they are processes, and in a slice of their own.
    fn holders(&self) -> AddedHolders;

    /// Stop it, its terminals ended and its people gone: `before`, the
    /// holders found running before its terminals were ended, are stopped
    /// too.
    fn stop(&self, before: Vec<u32>) -> BoxFuture<'_, ()>;

    /// Stop it at once, without waiting: its world was dropped unfinished.
    fn kill_now(&self);
}

/// An added daemon's holders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddedHolders {
    /// In the harness's process, no process of their own.
    InProcess,
    /// Processes, in a slice of the machine's own (`cgroups`), or not.
    Processes {
        /// Whether they run in a slice of the machine's own.
        cgroups: bool,
    },
}

/// A kind of machine an end adds: what the story says it starts, and how.
pub struct AddedKind {
    /// What the story says, as `starts (in-process daemon)`.
    pub says: String,
    /// Start its daemon, once the machine's home and settings are made.
    pub start: StartAdded,
}

/// How an added kind starts its daemon.
pub type StartAdded = Box<dyn FnOnce(AddedStart) -> BoxFuture<'static, Result<Box<dyn DaemonRuntime>>> + Send>;

/// What an added daemon starts with.
pub struct AddedStart {
    /// The machine's name.
    pub name: String,
    /// Its home, made, with its `config.toml` written.
    pub home: PathBuf,
    /// The run's LAN, which its daemon announces and browses on.
    pub lan: Option<SocketAddr>,
    /// Explicit fixture shell, when selected by `MachineBuilder::shell`.
    /// An added kind must honor it without global environment mutation or refuse.
    pub shell: Option<PathBuf>,
}
