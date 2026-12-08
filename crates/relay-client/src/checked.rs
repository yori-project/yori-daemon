//! How a relay's certificate is checked, as `crates/net` tells relays apart
//! by it.

use sha2::Digest as _;
use yori_net::relay::Checked;
use yori_relay_protocol::handshake::check::Check;

/// How `check` checks: roots of one's own by the SHA-256 of every one of
/// them, in order.
pub(crate) fn checked(check: &Check) -> Checked {
    match check {
        Check::Web => Checked::WebRoots,
        Check::Pinned(pin) => Checked::Pinned(*pin),
        Check::Roots(roots) => {
            let mut digest = sha2::Sha256::new();
            for anchor in &roots.roots {
                for part in [anchor.subject.as_ref(), anchor.subject_public_key_info.as_ref()] {
                    digest.update((part.len() as u64).to_be_bytes());
                    digest.update(part);
                }
            }
            Checked::OwnRoots(digest.finalize().into())
        }
    }
}
