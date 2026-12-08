//! The secrets of this home's key packages, one 0600 file
//! each in `key-packages/` until it is used to join a chat, or its
//! lifetime is over.
//!
//! The MLS library deletes a key package's secrets as it joins with it,
//! before this crate has written the chat's state: a deletion waits
//! ([`KeyPackages::apply_deletions`]) until the state is written, so a
//! client that dies between the two joins again with the same welcome.

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::StateError;
use crate::session_chat::folder::chat_folder::{Locked, hex};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use yori_chat::Time;
use yori_chat::store::{KeyPackageData, KeyPackageStorage, key_package_from_bytes, key_package_to_bytes};

const FOLDER: &str = "key-packages";
const MILLIS_IN_SECOND: u64 = 1000;

/// The key packages' files, under the folder's lock. Clones share the
/// deletions that wait.
#[derive(Clone)]
pub(crate) struct KeyPackages {
    locked: Arc<Locked>,
    /// The ids of key packages used, deleted once the step's state is
    /// written.
    deleting: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl KeyPackages {
    pub(crate) fn new(locked: Arc<Locked>) -> KeyPackages {
        KeyPackages { locked, deleting: Arc::default() }
    }

    /// Deletes the key packages used since: the state that used them is
    /// written.
    pub(crate) fn apply_deletions(&self) -> Result<(), Failure> {
        let deleting = std::mem::take(&mut *self.deleting.lock().unwrap());
        for id in deleting {
            self.locked.remove(&file(&id))?;
        }
        Ok(())
    }

    /// Deletes every key package whose lifetime ended before `now`:
    /// nobody can be added with one any more, so its secrets go.
    pub(crate) fn delete_expired(&self, now: Time) -> Result<(), Failure> {
        for name in self.locked.names(FOLDER.as_ref())? {
            let file = PathBuf::from(FOLDER).join(name);
            let Some(bytes) = self.locked.read(&file)? else { continue };
            let expired = match key_package_from_bytes(&bytes) {
                Ok(secrets) => secrets.expiration.saturating_mul(MILLIS_IN_SECOND) < now.unix_millis(),
                // What can't be read can't be joined with either.
                Err(_) => true,
            };
            if expired {
                self.locked.remove(&file)?;
            }
        }
        Ok(())
    }

    /// Deletes them all: they were bound to a device key this home no
    /// longer has.
    pub(crate) fn delete_all(&self) -> Result<(), Failure> {
        self.locked.remove(FOLDER.as_ref())
    }
}

fn file(id: &[u8]) -> PathBuf {
    PathBuf::from(FOLDER).join(hex(id))
}

impl KeyPackageStorage for KeyPackages {
    type Error = StateError;

    fn delete(&mut self, id: &[u8]) -> Result<(), StateError> {
        self.deleting.lock().unwrap().push(id.to_vec());
        Ok(())
    }

    fn insert(&mut self, id: Vec<u8>, secrets: KeyPackageData) -> Result<(), StateError> {
        let bytes = key_package_to_bytes(&secrets).map_err(|e| Failure::Chat(e.to_string()))?;
        Ok(self.locked.write(&file(&id), &bytes)?)
    }

    fn get(&self, id: &[u8]) -> Result<Option<KeyPackageData>, StateError> {
        if self.deleting.lock().unwrap().iter().any(|deleting| deleting == id) {
            return Ok(None);
        }
        let Some(bytes) = self.locked.read(&file(id))? else { return Ok(None) };
        let secrets = key_package_from_bytes(&bytes).map_err(|e| Failure::Chat(e.to_string()))?;
        Ok(Some(secrets))
    }
}
