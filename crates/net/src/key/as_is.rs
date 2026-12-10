//! `device.key`, a file kept as it is for good: written for a fixed key
//! as its golden file (`key/device.key`), and that file read back to the
//! key. Not legacy's to drop: every release writes and reads it alike.

use super::{DeviceKey, key_file, load};
use crate::fs::tests::Scratch;
use crate::legacy::tests::golden;
use ed25519_dalek::SigningKey;

pub(crate) const KEY_FILE: &str = "key/device.key";

/// The secret half of the fixed key, which legacy's tests derive
/// secrets from too.
pub(crate) const SECRET: [u8; 32] = [5; 32];

#[test]
fn as_is_writes_device_key() {
    let key = DeviceKey { signing: SigningKey::from_bytes(&SECRET) };
    golden().check(KEY_FILE, key.to_pem().expect("its text").as_bytes());
}

#[test]
fn as_is_reads_device_key() {
    let home = Scratch::new("as-is-key-file");
    std::fs::write(key_file(&home.0), golden().read(KEY_FILE)).expect("writing device.key");
    let key = load(&home.0).expect("the key read");
    let public = SigningKey::from_bytes(&SECRET).verifying_key().to_bytes();
    assert_eq!(key.public().as_bytes(), &public, "another key read");
}
