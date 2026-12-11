//! Forwards as a change to the trust store leaves them, at once, before
//! the change is answered: a forward connection served to a key that is
//! an owner of this machine no more is closed, and a forward held to a
//! machine this home no longer dials is stopped, its TCP connections
//! ending with it.

use crate::{Daemon, log};

impl Daemon {
    /// Called at every change to the trust store.
    pub(crate) fn forwards_follow_trust(&self) {
        self.close_forwards_no_longer_owned();
        self.stop_forwards_to_machines_gone();
    }

    fn stop_forwards_to_machines_gone(&self) {
        let held = self.forwards.held();
        let Ok(gone) = self.store(|t| {
            held.iter().filter(|h| t.machine(&h.key).is_none()).map(|h| (h.key, h.port)).collect::<Vec<_>>()
        }) else {
            // While the trust store can't be read, no machine is known gone.
            return;
        };
        for at in &gone {
            self.forwards.stop(*at);
        }
        if !gone.is_empty() {
            log!(
                self.config.log,
                "yori: {} forwards stopped, as their machine isn't in this home any more",
                gone.len()
            );
        }
    }
}
