//! A relayed chat's files as 0.1.1 keeps them, held to golden bytes: its
//! `hot` file, the first generation of its cold file and one item, made
//! from fixed samples, written by the store as the chat is opened and an
//! item taken (until the writer stops being 0.1.1's), and read from the
//! golden files by the store (while a daemon reads 0.1.1's files).

use crate::chat_relay::disk::OnDisk;
use crate::chat_relay::held::Held;
use crate::chat_relay::relay_key;
use crate::chat_relay::session_chat::{ColdFile, HotFile};
use crate::chat_relay::store::switch::{Change, Superseded};
use crate::chat_relay::store::{Kept, Store, dir, encode_cold, encode_hot};
use crate::golden::{holds, put};
use crate::worktrees::scratch::Scratch;
use std::sync::Arc;
use yori_chat::RelayKey;
use yori_golden::sample;
use yori_net::Secret;

/// The session whose chat is kept.
const SESSION: u64 = 7;

#[test]
fn release_writes_a_chats_hot_cold_and_item_files() {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    let store = Store::new(home.path(), Arc::new(OnDisk));
    let (hot, cold, item) = kept();
    let hot_bytes = encode_hot(&hot).unwrap();
    store.open(SESSION, &encode_cold(&cold).unwrap(), &hot_bytes).unwrap();
    let taken = Change { items: vec![&item], cold: None, hot: hot_bytes, superseded: Superseded::default() };
    store.switch(SESSION, taken).unwrap();
    let folder = dir(home.path()).join(format!("{SESSION:016x}"));
    for (file, golden) in FILES {
        holds(&folder.join(file), golden);
    }
}

#[test]
fn reads_a_chats_hot_cold_and_item_files_until_legacy_goes() {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    let folder = dir(home.path()).join(format!("{SESSION:016x}"));
    std::fs::create_dir_all(&folder).unwrap();
    for (file, golden) in FILES {
        put(golden, &folder.join(file));
    }
    let (hot, cold, item) = kept();
    let store = Store::new(home.path(), Arc::new(OnDisk));
    let Kept::Chat { read, lost, unremoved } = store.read(SESSION) else { panic!("not read as a chat") };
    assert_eq!((read.hot, read.items, lost, unremoved), (hot, vec![item], Vec::new(), Vec::<String>::new()));
    assert_eq!(format!("{:?}", read.cold), format!("{cold:?}"), "its cold file read otherwise");
}

/// Each file of the chat's folder, and its golden file.
const FILES: [(&str, &str); 3] = [
    ("hot", "chat-relay-hot/hot"),
    ("cold-0000000000000001", "chat-relay-cold/cold-0000000000000001"),
    ("0000000000000001.item", "chat-relay-item/0000000000000001.item"),
];

/// An opened chat's hot file, its first cold file (which its hot file
/// names) and its first item.
fn kept() -> (HotFile, ColdFile<'static>, Held) {
    let mut hot: HotFile = sample();
    hot.generation = 1;
    let mut item: Held = sample();
    item.order = 1;
    assert!(item.order < hot.next_order(), "an item its hot file counts");
    (hot, sample(), item)
}

/// `chat-relay.key`, kept as it is: a fixed key's 32 secret bytes as its
/// writer writes them, and read back as that key.
#[test]
fn as_is_the_relay_key_file() {
    let key = RelayKey::from_secret(&Secret::new(std::array::from_fn(|i| i as u8))).unwrap();
    let home = Scratch::new();
    let path = home.path().join(relay_key::KEY_FILE);
    assert!(relay_key::write_new(&OnDisk, &path, key.secret().expose()).unwrap(), "a new file");
    holds(&path, RELAY_KEY_FILE);
    let home = Scratch::new();
    put(RELAY_KEY_FILE, &home.path().join(relay_key::KEY_FILE));
    let read = relay_key::load_or_make(Some((home.path(), &OnDisk))).unwrap();
    assert_eq!(read.public(), key.public(), "another key read");
}

const RELAY_KEY_FILE: &str = "chat-relay-key/chat-relay.key";
