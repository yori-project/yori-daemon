//! A device key as the relay protocol knows it: the protocol's `Key` holds
//! the rules for which keys and signatures count, and a device key proves
//! itself to a relay through its `Signer`.

use super::{DeviceKey, PublicKey, SIGNATURE};
use yori_relay_protocol::key::{Key, Signer};

/// The relay protocol's view of a key, which holds the rules for which
/// keys and signatures count.
impl From<PublicKey> for Key {
    fn from(key: PublicKey) -> Key {
        Key::from_bytes(key.0).expect("a public key is always a valid Ed25519 key")
    }
}

impl From<Key> for PublicKey {
    fn from(key: Key) -> PublicKey {
        PublicKey(*key.as_bytes())
    }
}

/// A device key proves itself to a relay with its own signatures; its
/// secret half never leaves it.
impl Signer for DeviceKey {
    fn key(&self) -> Key {
        self.public().into()
    }

    fn sign(&self, message: &[u8]) -> [u8; SIGNATURE] {
        DeviceKey::sign(self, message)
    }
}
