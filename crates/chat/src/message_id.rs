//! What identifies a sealed message as a relay takes it:
//! the digest of its bytes. The same bytes posted again are the same
//! message, so a relay that remembers the ids of what it took answers a
//! device that didn't hear back, and posts again, with the place it gave
//! the message the first time, and holds it once. An id says nothing of
//! what the message holds.

use sha2::{Digest as _, Sha256};

/// A sealed message's id: the SHA-256 of its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageId([u8; 32]);

impl MessageId {
    /// The id of the sealed message `sealed` (its ciphertext).
    pub fn of(sealed: &[u8]) -> MessageId {
        MessageId(Sha256::digest(sealed).into())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}
