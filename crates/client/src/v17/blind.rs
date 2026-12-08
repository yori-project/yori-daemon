//! Keys typed blind ([`Blind`]): into an attachment while its machine
//! isn't answering.

use super::Core;
use crate::Error;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// The most keys passed to a terminal's connection while its machine isn't
/// answering, from when it stopped: the rest are refused,
/// [`Error::KeysNotSent`].
pub(crate) const BLIND_KEYS: usize = yori_net::quic::BLIND_KEYS;

impl Core {
    /// What keys typed blind into an attachment of this client are counted
    /// against.
    pub(crate) fn blind(&self) -> Blind {
        Blind { state: self.state.subscribe(), quiet: self.quiet.clone(), typed: Mutex::new((0, 0)) }
    }
}

/// Keys typed into one attachment while its machine isn't answering: at most
/// [`BLIND_KEYS`] are passed to the connection from when it stopped answering;
/// the rest are refused. They go on the same connection, in order, if it heals;
/// never on the next one.
pub(crate) struct Blind {
    state: watch::Receiver<crate::MachineState>,
    quiet: Arc<AtomicU64>,
    /// Since which stop, and how many bytes since.
    typed: Mutex<(u64, usize)>,
}

impl Blind {
    /// `bytes` more keys: passed on, or refused.
    pub(crate) fn take(&self, bytes: usize) -> Result<(), Error> {
        // Which stop, read with the state that says it: `hear` counts a
        // stop as it sets the state, so whoever sees it sees its count.
        let stop = {
            let state = self.state.borrow();
            // Not answering, or in doubt (offline with the connection
            // still open, [`Core::doubt`]): either way what is typed may
            // never arrive.
            if !matches!(*state, crate::MachineState::NotAnswering | crate::MachineState::Offline { .. }) {
                return Ok(());
            }
            self.quiet.load(Ordering::Relaxed)
        };
        let mut typed = self.typed.lock().unwrap();
        if typed.0 != stop {
            *typed = (stop, 0);
        }
        if typed.1.saturating_add(bytes) > BLIND_KEYS {
            return Err(Error::KeysNotSent);
        }
        typed.1 += bytes;
        Ok(())
    }

    /// `bytes` taken were never sent after all (the queue was full).
    pub(crate) fn give_back(&self, bytes: usize) {
        let mut typed = self.typed.lock().unwrap();
        typed.1 = typed.1.saturating_sub(bytes);
    }
}
