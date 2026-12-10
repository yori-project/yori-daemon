//! A listener that starts again is felt at once (D27: the daemon tells,
//! nobody guesses). A daemon that
//! is restarted without closing its connections (it crashed, or was
//! killed) comes back on the same port with nothing of them. Each machine
//! still sending on one hears, from the daemon there now, a QUIC
//! stateless reset (RFC 9000, 10.3) and dials again at once, rather than
//! after hearing nothing for its quiet time.
//!
//! An endpoint answers a packet for a connection it has no state for
//! with a reset only when its own connection ids would have named that
//! connection (they carry a check the endpoint makes under a key of its
//! own), and the reset carries a token the other end was given for that
//! id, made under the endpoint's reset key. quinn draws both keys at
//! random for each endpoint, so a restarted one would drop the packet as
//! noise. A listener's are made from its device key instead
//! ([`crate::key::DeviceKey::derive`]): the same across restarts, and
//! nobody else's. Only the listener's endpoint has them: a machine's
//! dialing endpoints never outlive their process at a port, and the
//! listener's never runs beside another of the same key on its port (a
//! daemon that hands over closes its connections first).

use crate::key::DeviceKey;
use std::sync::Arc;

/// The labels the keys are derived under.
const RESET_LABEL: &[u8] = b"yori stateless reset key 1";
const IDS_LABEL: &[u8] = b"yori connection id key 1";

/// The configuration of the endpoint a listener with `key` takes
/// connections on: one probes share ([`super::going_direct::probes_share`]),
/// with its reset key and its connection ids' key made from `key`.
pub(super) fn listener_endpoint_config(key: &DeviceKey) -> quinn::EndpointConfig {
    let reset = key.derive(RESET_LABEL);
    let reset = Arc::new(ring::hmac::Key::new(ring::hmac::HMAC_SHA256, reset.as_ref()));
    let mut config = super::going_direct::probes_share(quinn::EndpointConfig::new(reset));
    let ids = key.derive(IDS_LABEL);
    let ids = u64::from_le_bytes(ids[..8].try_into().expect("8 of 32 bytes"));
    config.cid_generator(move || Box::new(quinn_proto::HashedConnectionIdGenerator::from_key(ids)));
    config
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_agrees_with_legacy_on_the_derivation_labels() {
        use crate::legacy::quic as legacy;
        assert_eq!(
            [super::RESET_LABEL, super::IDS_LABEL],
            [legacy::RESET_LABEL, legacy::IDS_LABEL],
            "0.1.1 derives otherwise"
        );
    }
}
