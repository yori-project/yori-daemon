//! The channel's credit: what the app has fed its screen, and what is
//! granted back for it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Notify;
use yori_proto as proto;

/// What the app has fed its screen since the attachment's task last
/// granted it back.
#[derive(Default)]
pub(crate) struct Fed {
    bytes: AtomicU64,
    pub(super) more: Notify,
}

impl Fed {
    pub fn add(&self, bytes: usize) {
        self.bytes.fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
        self.more.notify_one();
    }

    pub(super) fn take(&self) -> u64 {
        self.bytes.swap(0, Ordering::Relaxed)
    }
}

/// Credit owed for the bytes handed to the app, in the order it feeds
/// them. Each message cost its bytes plus
/// [`proto::MESSAGE_CREDIT`]; what the app feeds is granted back, and a
/// message's 64 once all of it has been fed. A message of a channel that
/// has gone (before a reconnect) is fed but owes nothing.
#[derive(Debug, Default)]
pub(super) struct Owed {
    /// Each message's bytes not fed yet, and whether its channel is the
    /// current one.
    messages: VecDeque<(usize, bool)>,
}

impl Owed {
    /// A message of `len` bytes was handed on. What to grant at once: an
    /// empty one has nothing to feed.
    pub fn sent(&mut self, len: usize) -> u64 {
        if len == 0 {
            return proto::MESSAGE_CREDIT as u64;
        }
        self.messages.push_back((len, true));
        0
    }

    /// The app fed `bytes` more: the credit they free.
    pub fn fed(&mut self, mut bytes: u64) -> u64 {
        let mut grant = 0;
        while bytes > 0 {
            let Some((left, live)) = self.messages.front_mut() else { break };
            let take = bytes.min(*left as u64);
            *left -= take as usize;
            bytes -= take;
            if *live {
                grant += take;
            }
            if *left == 0 {
                if *live {
                    grant += proto::MESSAGE_CREDIT as u64;
                }
                self.messages.pop_front();
            }
        }
        grant
    }

    /// The channel is gone: what was sent on it owes nothing any more.
    pub fn forget(&mut self) {
        for (_, live) in &mut self.messages {
            *live = false;
        }
    }
}
