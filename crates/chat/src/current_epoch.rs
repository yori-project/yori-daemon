//! A home keeps no past epoch's keys:
//! the relay orders each message in the epoch it was sealed in
//! ([`crate::ChatRelay::take`]), so a device takes every message with the
//! keys of the epoch it is in, and a state that kept earlier ones would
//! let whoever takes it read what was said before. Whatever store a
//! caller gives is wrapped in [`CurrentEpochOnly`], so the rule holds for
//! every store, which is then plain storage.

use mls_rs::GroupStateStorage;
use mls_rs_core::group::{EpochRecord, GroupState};
use zeroize::Zeroizing;

/// `G`, given each chat's state alone: the MLS library's records of past
/// epochs never reach it.
#[derive(Clone, Debug)]
pub(crate) struct CurrentEpochOnly<G>(pub(crate) G);

impl<G: GroupStateStorage> GroupStateStorage for CurrentEpochOnly<G> {
    type Error = G::Error;

    fn state(&self, group_id: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, Self::Error> {
        self.0.state(group_id)
    }

    /// None is kept.
    fn epoch(&self, _group_id: &[u8], _epoch_id: u64) -> Result<Option<Zeroizing<Vec<u8>>>, Self::Error> {
        Ok(None)
    }

    fn write(
        &mut self,
        state: GroupState,
        _inserts: Vec<EpochRecord>,
        _updates: Vec<EpochRecord>,
    ) -> Result<(), Self::Error> {
        self.0.write(state, Vec::new(), Vec::new())
    }

    /// None is kept.
    fn max_epoch_id(&self, _group_id: &[u8]) -> Result<Option<u64>, Self::Error> {
        Ok(None)
    }
}
