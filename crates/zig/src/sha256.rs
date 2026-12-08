//! SHA-256 in lowercase hex, the form every pin is written in.

use sha2::{Digest, Sha256};

/// A SHA-256 taken over bytes as they arrive.
#[derive(Default)]
pub struct Sha256Stream(Sha256);

impl Sha256Stream {
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> String {
        self.0.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}
