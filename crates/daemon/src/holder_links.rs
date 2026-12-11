//! The holders the daemon speaks to: those it found or started, those that
//! listen but aren't answering and the tasks trying them, and the locks
//! that keep adopting and starting holders one at a time.

use crate::link::Link;
use crate::{TaskGuard, Unanswered};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

/// The daemon's holders.
#[derive(Default)]
pub(crate) struct HolderLinks {
    /// Holders this daemon speaks to, in the order it found or started them.
    pub(crate) links: Mutex<Vec<Arc<Link>>>,
    /// Holders that listen but aren't answering, by socket: their
    /// terminals are unreachable while the daemon keeps trying them.
    pub(crate) unanswered: Mutex<BTreeMap<PathBuf, Unanswered>>,
    /// The task trying each ([`crate::Daemon::reach`]), by socket: one per
    /// holder.
    pub(crate) reaching: Mutex<BTreeMap<PathBuf, TaskGuard>>,
    /// Held while a holder that answered again is adopted, while the
    /// screens of unreachable terminals are written, and while handing
    /// over, so none of these overlap.
    pub(crate) adopting: tokio::sync::Mutex<()>,
    /// In-process holders (tests and in-process machines). Owned here but
    /// never stopped by the daemon: like holder processes, they outlive it
    /// on purpose, and each ends once its last terminal is forgotten.
    pub(crate) in_process: Mutex<Vec<JoinHandle<()>>>,
    /// One holder start at a time, so two new terminals don't start two.
    pub(crate) launching: tokio::sync::Mutex<()>,
    /// Waits for the holders this daemon started (it is their parent).
    pub(crate) reapers: Mutex<Vec<TaskGuard>>,
}
