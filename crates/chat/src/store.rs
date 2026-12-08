//! What a home keeps of its chats, as interfaces: this crate reads and
//! writes no file. The MLS library's two stores hold each chat's state
//! and the secrets of key packages not yet used; [`SentCounters`] holds
//! each chat's last sent counter.

use crate::error::{Error, Refusal, mls_failed};
use crate::id::ChatId;
use mls_rs::mls_rs_codec::{MlsDecode as _, MlsEncode as _};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

pub use mls_rs::error::IntoAnyError;
pub use mls_rs::storage_provider::in_memory::InMemoryKeyPackageStorage;
pub use mls_rs_core::group::{EpochRecord, GroupState, GroupStateStorage};
pub use mls_rs_core::key_package::{KeyPackageData, KeyPackageStorage};

/// A key package's secrets as the bytes a store on disk keeps (the MLS
/// encoding): what [`key_package_from_bytes`] reads back. Never print them.
pub fn key_package_to_bytes(secrets: &KeyPackageData) -> Result<Vec<u8>, Error> {
    secrets.mls_encode_to_vec().map_err(mls_failed)
}

/// The secrets [`key_package_to_bytes`] gave.
pub fn key_package_from_bytes(bytes: &[u8]) -> Result<KeyPackageData, Error> {
    KeyPackageData::mls_decode(&mut &*bytes).map_err(|_| Refusal::Malformed.into())
}

/// The last counter this home signed in each chat. A counter is recorded after
/// the chat's state is written and before the message is handed out, so one
/// that wasn't recorded was never seen by anyone.
pub trait SentCounters {
    type Error: std::fmt::Display;

    /// The last counter recorded for `chat`, if any was.
    fn last(&self, chat: &ChatId) -> Result<Option<u64>, Self::Error>;

    fn record(&mut self, chat: &ChatId, counter: u64) -> Result<(), Self::Error>;
}

/// A home's stores. Each is a handle: its clones read and write the one
/// store.
#[derive(Clone, Debug, Default)]
pub struct Stores<G, K, N> {
    /// Each chat's MLS state. It is given no past epoch's keys: a home
    /// keeps none.
    pub groups: G,
    /// The secrets of this home's key packages, until each is used.
    pub key_packages: K,
    pub counters: N,
}

/// Stores that keep everything in memory: for tests, and for a chat that
/// needn't outlive its process.
pub type MemoryStores = Stores<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;

/// Each chat's state in memory, and whatever past epochs it is given
/// (none, by a home). Its clones share one store.
#[derive(Clone, Debug, Default)]
pub struct MemoryGroups(Arc<Mutex<HashMap<Vec<u8>, MemoryGroup>>>);

#[derive(Debug, Default)]
struct MemoryGroup {
    state: Zeroizing<Vec<u8>>,
    /// Oldest first.
    epochs: VecDeque<EpochRecord>,
}

impl GroupStateStorage for MemoryGroups {
    type Error = std::convert::Infallible;

    fn state(&self, group_id: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, Self::Error> {
        Ok(self.0.lock().unwrap().get(group_id).map(|group| group.state.clone()))
    }

    fn epoch(&self, group_id: &[u8], epoch_id: u64) -> Result<Option<Zeroizing<Vec<u8>>>, Self::Error> {
        let groups = self.0.lock().unwrap();
        let epochs = groups.get(group_id).map(|group| &group.epochs);
        Ok(epochs.and_then(|epochs| epochs.iter().find(|epoch| epoch.id == epoch_id)).map(|epoch| epoch.data.clone()))
    }

    fn write(
        &mut self,
        state: GroupState,
        inserts: Vec<EpochRecord>,
        updates: Vec<EpochRecord>,
    ) -> Result<(), Self::Error> {
        let mut groups = self.0.lock().unwrap();
        let group = groups.entry(state.id).or_default();
        group.state = state.data;
        group.epochs.extend(inserts);
        for update in updates {
            if let Some(epoch) = group.epochs.iter_mut().find(|epoch| epoch.id == update.id) {
                *epoch = update;
            }
        }
        Ok(())
    }

    fn max_epoch_id(&self, group_id: &[u8]) -> Result<Option<u64>, Self::Error> {
        Ok(self.0.lock().unwrap().get(group_id).and_then(|group| group.epochs.back().map(|epoch| epoch.id)))
    }
}

/// [`SentCounters`] in memory.
#[derive(Clone, Debug, Default)]
pub struct MemoryCounters(Arc<Mutex<HashMap<ChatId, u64>>>);

impl SentCounters for MemoryCounters {
    type Error = std::convert::Infallible;

    fn last(&self, chat: &ChatId) -> Result<Option<u64>, Self::Error> {
        Ok(self.0.lock().unwrap().get(chat).copied())
    }

    fn record(&mut self, chat: &ChatId, counter: u64) -> Result<(), Self::Error> {
        self.0.lock().unwrap().insert(chat.clone(), counter);
        Ok(())
    }
}
