//! Who the trust store lets in now, and changing it: the connections it let
//! in, the keys whose trust is changing, one change at a time, and the
//! count of changes the network follows.

use crate::key_changing::ChangingKeys;
use crate::{Grant, TrustedConn};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use tokio::sync::watch;

/// The trust store as connections meet it.
pub(crate) struct TrustState {
    /// The connections the trust store let in, by member id: a change to
    /// the store reaches each at once.
    pub(crate) let_in: Mutex<BTreeMap<u64, TrustedConn>>,
    /// The member ids of the connections open now: each new one is random
    /// (so it counts nothing) and none of these.
    pub(crate) member_ids: Mutex<BTreeSet<u64>>,
    /// The keys whose trust is being changed now: no connection with one
    /// starts driving by itself meanwhile ([`crate::Daemon::changing_key`]).
    pub(crate) changing_keys: ChangingKeys,
    /// One change to the trust store at a time, written down and applied
    /// to every connection it reaches before the next.
    pub(crate) changing: tokio::sync::Mutex<()>,
    /// Bumped at every change to the trust store or the key: whether and
    /// where to listen on the network is decided again.
    pub(crate) changed: watch::Sender<u64>,
    /// The last of those the network has been made to match.
    pub(crate) listened_as_of: watch::Sender<u64>,
    /// The grants of keys a transport in this process chose, not the trust
    /// store ([`crate::Admission::keyed`]: the scenario harness's people,
    /// tests), by key: what a call from inside a terminal one of them
    /// started acts with. Empty in every shipped daemon, whose keys are
    /// all the trust store's.
    pub(crate) keyed: Mutex<BTreeMap<[u8; 32], Grant>>,
}

impl TrustState {
    /// Nobody let in yet, and no change made.
    pub(crate) fn new() -> TrustState {
        TrustState {
            let_in: Mutex::new(BTreeMap::new()),
            member_ids: Mutex::new(BTreeSet::new()),
            changing_keys: ChangingKeys::default(),
            changing: tokio::sync::Mutex::new(()),
            changed: watch::channel(0).0,
            listened_as_of: watch::channel(0).0,
            keyed: Mutex::new(BTreeMap::new()),
        }
    }
}
