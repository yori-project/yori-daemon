//! A relayed chat's files held to golden bytes:
//!
//! - **This file major's** (`golden/0.1.2/chat-relay-*/`): this build
//!   writes a chat's `hot` file, the first generation of its cold file and
//!   two items, from fixed examples, as the chat is opened and its items
//!   taken, as their golden files, and reads each golden file back to its
//!   example. Every later release of the major reads them.
//! - **Kept as it is** (`golden/0.1.1/chat-relay-key/`): the relay key's
//!   file, for good.
//!
//! 0.1.1's files, which only the legacy readers read, are held in
//! [`super::legacy`].

use crate::chat_relay::disk::OnDisk;
use crate::chat_relay::held::Held;
use crate::chat_relay::relay_key;
use crate::chat_relay::session_chat::{ColdFile, HotFile, Legacy};
use crate::chat_relay::store::switch::{Change, Superseded};
use crate::chat_relay::store::{Kept, Store, dir, encode_cold, encode_hot};
use crate::golden::{holds, put};
use crate::wire::yori::files::m1 as wire;
use crate::worktrees::scratch::Scratch;
use std::sync::Arc;
use wire::chat_relay_hot::reads::sent::reader::Reader;
use wire::chat_relay_item::passed::What;
use wire::chat_relay_item::to::To;
use yori_chat::RelayKey;
use yori_golden::GoldenFolder;
use yori_net::Secret;

/// The session whose chat is kept.
const SESSION: u64 = 7;

/// Two devices of the chat, in the order their keys sort.
const ANA: [u8; 32] = [0xa1; 32];
const BEN: [u8; 32] = [0xb2; 32];

/// When the examples' items were taken.
const TAKEN_AT: u64 = 1_794_873_600_000;

/// This release's golden files.
fn this_release() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

#[test]
fn release_writes_a_chats_hot_cold_and_item_files() {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    let store = Store::new(home.path(), Arc::new(OnDisk));
    let (hot, cold, items) = examples();
    let hot = HotFile::from_wire(hot).unwrap();
    let hot_bytes = encode_hot(&hot, None).unwrap().bytes;
    let cold_bytes = encode_cold(&ColdFile::from_wire(cold).unwrap(), None).unwrap().bytes;
    store.open(SESSION, &cold_bytes, &hot_bytes).unwrap();
    let items: Vec<Held> = items.into_iter().map(|item| Held::from_wire(item).unwrap()).collect();
    let items = items.iter().collect();
    let taken = Change { items, converted: Vec::new(), cold: None, hot: hot_bytes, superseded: Superseded::default() };
    store.switch(SESSION, taken).unwrap();
    let folder = dir(home.path()).join(format!("{SESSION:016x}"));
    for (file, golden) in FILES {
        let written = std::fs::read(folder.join(file)).unwrap();
        this_release().check(golden, &written);
    }
}

#[test]
fn reads_a_chats_hot_cold_and_item_files_of_their_file_major() {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    let folder = dir(home.path()).join(format!("{SESSION:016x}"));
    std::fs::create_dir_all(&folder).unwrap();
    for (file, golden) in FILES {
        std::fs::write(folder.join(file), this_release().read(golden)).unwrap();
    }
    let store = Store::new(home.path(), Arc::new(OnDisk));
    let Kept::Chat { read, lost, unnamed } = store.read(SESSION) else { panic!("not read as a chat") };
    assert_eq!((lost, unnamed), (Vec::new(), Vec::<String>::new()));
    // Items come in the order their folder lists them: the relay orders them.
    let mut items: Vec<wire::ChatRelayItem> = read.items.iter().map(Held::to_wire).collect();
    items.sort_by_key(|item| item.order);
    assert_eq!((read.hot.to_wire(), read.cold.to_wire(), items), examples(), "read otherwise");
    assert_eq!(read.carried.not_understood(), 0);
    assert_eq!(read.legacy, Legacy::default(), "nothing of it is legacy's");
}

/// Each file of the chat's folder, and its golden file.
const FILES: [(&str, &str); 4] = [
    ("hot", "chat-relay-hot/hot"),
    ("cold-0000000000000001", "chat-relay-cold/cold-0000000000000001"),
    ("0000000000000002.item", "chat-relay-item/0000000000000002.item"),
    ("0000000000000003.item", "chat-relay-item/0000000000000003.item"),
];

/// A chat Ana opened and let Ben into, as its files' messages: its hot
/// file, its first cold file (which the hot file names) and the two items
/// it holds, every kind of part set somewhere.
fn examples() -> (wire::ChatRelayHot, wire::ChatRelayCold, Vec<wire::ChatRelayItem>) {
    (hot_example(), cold_example(), item_examples())
}

fn hot_example() -> wire::ChatRelayHot {
    let follower = |device: [u8; 32], taken, until, again_from, behind| wire::chat_relay_hot::Follower {
        device: device.to_vec(),
        taken,
        until,
        again_from,
        behind,
    };
    let taken = |order, message: u8| wire::chat_relay_hot::Taken { order, message: vec![message; 32], at: TAKEN_AT };
    let sent = |order, reader| wire::chat_relay_hot::reads::Sent {
        order,
        from: Some(wire::chat_relay_hot::reads::sent::Reader { reader: Some(reader) }),
    };
    let reads = wire::chat_relay_hot::Reads {
        owners: Some(wire::chat_relay_hot::reads::ReadMark { through: 1, unread: 1 }),
        members: vec![wire::chat_relay_hot::reads::MemberMark { device: BEN.to_vec(), through: 2, unread: 0 }],
        lately: vec![
            sent(1, Reader::Owners(wire::chat_relay_hot::reads::sent::reader::Owners {})),
            sent(2, Reader::Member(BEN.to_vec())),
        ],
        forgotten_through: 0,
    };
    wire::ChatRelayHot {
        required: Vec::new(),
        id: b"the chat's id, sixteen and more".to_vec(),
        generation: 1,
        next_order: 4,
        followers: vec![follower(ANA, 3, None, None, false), follower(BEN, 1, Some(5), Some(4), true)],
        recent: vec![taken(1, 0x11), taken(2, 0x22)],
        reads: Some(reads),
    }
}

fn cold_example() -> wire::ChatRelayCold {
    let unfollowable = wire::chat_relay_cold::Unfollowable {
        commits: vec![wire::chat_relay_cold::unfollowable::Commit {
            order: 3,
            epoch: 1,
            by: ANA.to_vec(),
            reporters: vec![BEN.to_vec()],
        }],
        let_in: vec![wire::chat_relay_cold::unfollowable::LetIn { device: BEN.to_vec(), epoch: 1, welcome: 2 }],
        reported: vec![wire::chat_relay_cold::unfollowable::Report {
            device: BEN.to_vec(),
            why: wire::chat_relay_cold::unfollowable::report::CannotFollow::Commit.into(),
            epoch: 1,
        }],
        holds: vec![wire::chat_relay_cold::unfollowable::ReAdd {
            device: BEN.to_vec(),
            next_wait: 120_000,
            hold: Some(wire::chat_relay_cold::unfollowable::re_add::Hold {
                ends_at: TAKEN_AT + 60_000,
                length: 60_000,
            }),
            undo: Some(wire::chat_relay_cold::unfollowable::re_add::Undo { epoch: 1, wait_before: 60_000 }),
        }],
    };
    let took = wire::chat_relay_cold::fetched::Of { device: BEN.to_vec(), package: b"ben's first package".to_vec() };
    wire::ChatRelayCold {
        required: Vec::new(),
        id: b"the chat's id, sixteen and more".to_vec(),
        relay_identity: b"the relay key's binding, as signed".to_vec(),
        relay_state: b"the chat's public state and the proposals that wait".to_vec(),
        key_packages: vec![wire::chat_relay_cold::KeyPackages {
            device: BEN.to_vec(),
            packages: vec![b"ben's first package".to_vec(), b"ben's second package".to_vec()],
        }],
        fetched: vec![wire::chat_relay_cold::Fetched { asker: ANA.to_vec(), took: vec![took] }],
        asked: vec![BEN.to_vec()],
        unfollowable: Some(unfollowable),
    }
}

/// Ben's welcome, from Ana; and the relay's own request, to everyone.
fn item_examples() -> Vec<wire::ChatRelayItem> {
    let item = |order, from: Option<[u8; 32]>, to, what| wire::ChatRelayItem {
        required: Vec::new(),
        order,
        at: TAKEN_AT + order,
        from: from.map(|device| device.to_vec()),
        to: Some(wire::chat_relay_item::To { to: Some(to) }),
        what: Some(wire::chat_relay_item::Passed { what: Some(what) }),
    };
    vec![
        item(2, Some(ANA), To::Device(BEN.to_vec()), What::Welcome(b"ben's welcome".to_vec())),
        item(
            3,
            None,
            To::Everyone(wire::chat_relay_item::to::Everyone {}),
            What::ToChat(b"the relay's request".to_vec()),
        ),
    ]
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
