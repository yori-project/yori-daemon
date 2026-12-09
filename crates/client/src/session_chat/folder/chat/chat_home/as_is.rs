//! The chat key's file, `key`, kept as it is (its binding's label says
//! `v1`; a change is a new label and a new file): written for a fixed key
//! and device as its golden file (`chat/key`), and read back.

use super::{key_file, read_key};
use crate::legacy::samples::golden;
use yori_chat::ChatKey;
use yori_net::{DeviceKey, Secret};

const FILE: &str = "chat/key";

/// The device key the chat key is bound by: a fixed one, as `device.key`
/// holds it.
const DEVICE_KEY: &str = "-----BEGIN PRIVATE KEY-----
MFECAQEwBQYDK2VwBCIEIAUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUF
gSEAbnoc3Smwt4/ROvTFWY/v9O8qlxZuPKby5Pv8zYBQW/E=
-----END PRIVATE KEY-----
";

#[test]
fn as_is_the_chat_key_file() {
    let key = ChatKey::from_secret(&Secret::new([7; 32])).expect("the fixed chat key");
    let device = key.bind(&device_key());
    golden().check(FILE, &key_file(&key, &device));
    let (read, bound) = read_key(&golden().read(FILE)).expect("the chat key");
    assert_eq!((read.public(), bound), (key.public(), device), "read otherwise");
}

fn device_key() -> DeviceKey {
    let home = std::env::temp_dir().join(format!("yori-chat-key-golden-{}", std::process::id()));
    std::fs::create_dir_all(&home).expect("a scratch home");
    std::fs::write(yori_net::key::key_file(&home), DEVICE_KEY).expect("writing device.key");
    let key = yori_net::key::load(&home).expect("the fixed device key");
    std::fs::remove_dir_all(&home).expect("removing the scratch home");
    key
}
