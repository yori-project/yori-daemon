//! Keys whose trust is being changed: while a change is in progress none of
//! the key's connections is let in, so nothing it was given slips past the
//! change.

use crate::Daemon;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use yori_net::PublicKey;

/// The keys whose trust is being changed now (taken away, lowered or
/// given): while a key is here, no connection with it starts driving by
/// itself (attaching or typing while nobody drives), so one being untrusted
/// never drives, even for a moment.
pub(crate) type ChangingKeys = Arc<Mutex<BTreeSet<[u8; 32]>>>;

/// While it is kept, `key`'s trust is being changed ([`ChangingKeys`]).
pub(crate) struct KeyChanging {
    keys: ChangingKeys,
    key: [u8; 32],
}

impl Drop for KeyChanging {
    fn drop(&mut self) {
        self.keys.lock().unwrap().remove(&self.key);
    }
}

impl Daemon {
    /// `key`'s trust is about to change: until the guard goes, none of its
    /// connections starts driving by itself. Taken before the change is written
    /// and kept until every connection with the key has been told.
    pub(crate) fn changing_key(&self, key: &PublicKey) -> KeyChanging {
        let key = *key.as_bytes();
        self.trust.changing_keys.lock().unwrap().insert(key);
        let changing = KeyChanging { keys: self.trust.changing_keys.clone(), key };
        self.stops.while_changing_key();
        changing
    }
}
