//! A terminal channel's credit: the bytes of redraws and
//! output it may be sent before the client feeds them back.

use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_proto::CHANNEL_CREDIT;

/// A terminal channel's credit: the bytes of redraws and
/// output the daemon may still send it before the client grants more,
/// [`CHANNEL_CREDIT`] at most. A redraw is sent whole, so it can take the
/// credit below zero.
pub(crate) struct Credit {
    left: Mutex<i64>,
    /// Bumped on every grant, to wake a channel that is behind.
    pub(crate) returned: watch::Sender<u64>,
}

impl Credit {
    pub(crate) fn new() -> Arc<Credit> {
        Arc::new(Credit { left: Mutex::new(i64::from(CHANNEL_CREDIT)), returned: watch::channel(0).0 })
    }

    /// The client fed `bytes` more: credit back, up to the whole window.
    pub(crate) fn grant(&self, bytes: u32) {
        let mut left = self.left.lock().unwrap();
        *left = (*left + i64::from(bytes)).min(i64::from(CHANNEL_CREDIT));
        drop(left);
        self.returned.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Take `n` bytes if they fit in what is left.
    pub(crate) fn take(&self, n: usize) -> bool {
        let n = i64::try_from(n).unwrap_or(i64::MAX);
        let mut left = self.left.lock().unwrap();
        if *left < n {
            return false;
        }
        *left -= n;
        true
    }

    /// Take `n` bytes whatever is left (a redraw).
    pub(crate) fn take_whole(&self, n: usize) {
        let mut left = self.left.lock().unwrap();
        *left = left.saturating_sub(i64::try_from(n).unwrap_or(i64::MAX));
    }

    /// Everything sent so far has been granted back: the client has fed
    /// all of it, so it has caught up.
    pub(crate) fn is_whole(&self) -> bool {
        *self.left.lock().unwrap() >= i64::from(CHANNEL_CREDIT)
    }
}
