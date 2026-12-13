//! Where the daemon is in handing over to its successor: whether a
//! hand-over is under way or done, the restart in place it is making, and
//! the holders it let go of.

use super::InPlace;
use crate::link::Link;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// The daemon's hand-over, from asked to done.
pub(crate) struct HandoverState {
    /// A hand-over is under way: requests that change what the daemon
    /// holds are refused meanwhile.
    pub(crate) under_way: AtomicBool,
    /// Set once the connection that asked for a handover has closed: the
    /// daemon's work is done and it should exit (or, in place, exec
    /// [`HandoverState::in_place`]).
    pub(crate) handed_over: watch::Sender<bool>,
    /// A handover in place: the successor's copy to exec, and its build.
    pub(crate) in_place: Mutex<Option<InPlace>>,
    /// The last handover in place's round (one more for each), kept with it
    /// in `in_place`: an earlier one's asker or wait never moves a later
    /// one along.
    pub(crate) in_place_round: AtomicU64,
    /// Held while builds' copies are pruned, and while a restart in place
    /// names the build it copies: pruning never removes that one.
    pub(crate) pruning: Mutex<()>,
    /// The holders a handover in place let go of, to reach again if the
    /// exec fails.
    pub(crate) released: Mutex<Vec<Arc<Link>>>,
    /// Whether [`crate::Daemon::serve_unix`] takes connections: not from a
    /// handover in place on (they wait in the socket's backlog for the
    /// next image, or for this one if its exec fails).
    pub(crate) accepting: watch::Sender<bool>,
}

impl HandoverState {
    /// None under way, taking connections.
    pub(crate) fn new() -> HandoverState {
        HandoverState {
            under_way: AtomicBool::new(false),
            handed_over: watch::channel(false).0,
            in_place: Mutex::new(None),
            in_place_round: AtomicU64::new(0),
            pruning: Mutex::new(()),
            released: Mutex::new(Vec::new()),
            accepting: watch::channel(true).0,
        }
    }
}
