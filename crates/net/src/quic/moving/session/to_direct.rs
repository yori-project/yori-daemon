//! Whether a session moves from the relay to a direct path now, at the
//! end that dialed it: what its holder shows as "moving
//! to direct", from when its mover begins such a move until that move is
//! over, however it ends.

use super::Session;
use std::sync::Arc;
use tokio::sync::watch;

/// Held while a move from the relay to a direct path is under way: the
/// session says so until it is dropped, however the move ends.
pub(crate) struct MovingToDirect(Arc<Session>);

impl Drop for MovingToDirect {
    fn drop(&mut self) {
        self.0.moving_to_direct.send_replace(false);
    }
}

impl Session {
    /// A move from the relay to a direct path begins: it is under way
    /// until what this returns is dropped.
    pub(crate) fn moves_to_direct(self: &Arc<Self>) -> MovingToDirect {
        self.moving_to_direct.send_replace(true);
        MovingToDirect(self.clone())
    }

    /// Whether a move from the relay to a direct path is under way.
    pub(crate) fn is_moving_to_direct(&self) -> bool {
        *self.moving_to_direct.borrow()
    }

    /// [`Session::is_moving_to_direct`] now, and each time it changes.
    pub(crate) fn moving_to_direct_changes(&self) -> watch::Receiver<bool> {
        self.moving_to_direct.subscribe()
    }
}
