//! A chat state store in memory that a test can make fail.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use yori_chat::store::{EpochRecord, GroupState, GroupStateStorage, IntoAnyError, MemoryGroups};

/// The in-memory store, refusing every write while `broken` is set.
#[derive(Clone, Default)]
pub struct FlakyGroups {
    inner: MemoryGroups,
    broken: Arc<AtomicBool>,
}

impl FlakyGroups {
    pub fn set_broken(&self, broken: bool) {
        self.broken.store(broken, Ordering::SeqCst);
    }
}

#[derive(Debug)]
pub struct DiskFull;

impl std::fmt::Display for DiskFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no space left")
    }
}

impl std::error::Error for DiskFull {}

impl IntoAnyError for DiskFull {
    fn into_dyn_error(self) -> Result<Box<dyn std::error::Error + Send + Sync>, Self> {
        Ok(Box::new(self))
    }
}

impl GroupStateStorage for FlakyGroups {
    type Error = DiskFull;

    fn state(&self, group_id: &[u8]) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, DiskFull> {
        Ok(self.inner.state(group_id).unwrap())
    }

    fn epoch(&self, group_id: &[u8], epoch_id: u64) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, DiskFull> {
        Ok(self.inner.epoch(group_id, epoch_id).unwrap())
    }

    fn write(
        &mut self,
        state: GroupState,
        inserts: Vec<EpochRecord>,
        updates: Vec<EpochRecord>,
    ) -> Result<(), DiskFull> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(DiskFull);
        }
        self.inner.write(state, inserts, updates).unwrap();
        Ok(())
    }

    fn max_epoch_id(&self, group_id: &[u8]) -> Result<Option<u64>, DiskFull> {
        Ok(self.inner.max_epoch_id(group_id).unwrap())
    }
}
