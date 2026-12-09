//! A relayed chat's files as 0.1.1 keeps them (`golden/0.1.1/chat-relay-*/`),
//! while a daemon still reads them: the frozen types hold the golden bytes,
//! this build's store reads each to what 0.1.1 meant, value for value, and
//! a chat 0.1.1 kept is written in this release's formats as it is read,
//! before anyone is answered.

use super::room::{Device, Machine, ROOMY, SESSION, orders};
use crate::chat_relay::disk::{Disk, Entry, OnDisk, Read};
use crate::chat_relay::session_chat::{Legacy, ReadBack};
use crate::chat_relay::store::legacy::written::{self, Samples};
use crate::chat_relay::store::{Kept, Store, dir};
use crate::golden::put;
use crate::wire::yori::files::m1 as wire;
use crate::worktrees::scratch::Scratch;
use prost::Message as _;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Each kind of a chat's files: the folder of its golden files, and its
/// name in a chat's folder.
type Kind = (&'static str, &'static str);
const HOT: Kind = ("chat-relay-hot", "hot");
const COLD: Kind = ("chat-relay-cold", "cold-0000000000000001");
const ITEM: Kind = ("chat-relay-item", "0000000000000001.item");

/// The length of a hot or cold file's magic and format.
const HEADER: usize = 12;

#[test]
fn legacy_holds_the_chat_relay_files_of_0_1_1() {
    let Samples { hots, colds, items } = written::samples();
    holds(HOT, &hots, written::hot_bytes, HEADER);
    holds(COLD, &colds, written::cold_bytes, HEADER);
    holds(ITEM, &items, written::item_bytes, 0);
}

/// `samples` of `kind` encode as 0.1.1's to its golden files, and they
/// decode to them past their first `header` bytes.
fn holds<L: PartialEq + Debug + DeserializeOwned>(kind: Kind, samples: &[L], bytes: fn(&L) -> Vec<u8>, header: usize) {
    let golden = crate::golden::folder();
    for (n, sample) in samples.iter().enumerate() {
        let name = golden_name(kind, n);
        let kept = golden.read(&name);
        assert_eq!(bytes(sample), kept, "legacy encodes {name} otherwise");
        assert_eq!(&postcard::from_bytes::<L>(&kept[header..]).unwrap(), sample, "legacy reads {name} otherwise");
    }
}

/// What each file holds is what 0.1.1 meant, field by field, every variant
/// of every enum inside: the release's own types are laid out as legacy's
/// are, so their `Debug` says the same.
#[test]
fn reads_a_chats_hot_cold_and_item_files_until_legacy_goes() {
    let Samples { hots, colds, items } = written::samples();
    for (n, hot) in hots.iter().enumerate() {
        let read = read_golden([golden_name(HOT, n), golden_name(COLD, 0), golden_name(ITEM, 0)]);
        assert_eq!(format!("{:?}", read.hot), format!("{hot:?}"), "hot file {n} read otherwise");
    }
    for (n, cold) in colds.iter().enumerate() {
        let read = read_golden([golden_name(HOT, 0), golden_name(COLD, n), golden_name(ITEM, 0)]);
        assert_eq!(format!("{:?}", read.cold), format!("{cold:?}"), "cold file {n} read otherwise");
    }
    for (n, item) in items.iter().enumerate() {
        let read = read_golden([golden_name(HOT, 0), golden_name(COLD, 0), golden_name(ITEM, n)]);
        assert_eq!(format!("{:?}", read.items), format!("{:?}", [item]), "item {n} read otherwise");
        assert_eq!(read.legacy, Legacy { hot: true, cold: true, items: vec![1] });
    }
}

/// The golden file of sample `n` (from 0) of `kind`, named as in a chat's
/// folder: the first in the kind's folder, each other in a folder of its
/// own, by its number from 1.
fn golden_name((folder, file): Kind, n: usize) -> String {
    match n {
        0 => format!("{folder}/{file}"),
        n => format!("{folder}/{}/{file}", n + 1),
    }
}

/// What this build's store reads of a chat whose hot file, cold file and
/// item are the golden files `names`.
fn read_golden(names: [String; 3]) -> ReadBack {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    let folder = dir(home.path()).join(format!("{SESSION:016x}"));
    std::fs::create_dir_all(&folder).unwrap();
    for ((_, file), name) in [HOT, COLD, ITEM].into_iter().zip(&names) {
        put(name, &folder.join(file));
    }
    let store = Store::new(home.path(), Arc::new(OnDisk));
    let Kept::Chat { read, lost, unnamed } = store.read(SESSION) else { panic!("{names:?} not read as a chat") };
    assert_eq!((lost, unnamed), (Vec::new(), Vec::<String>::new()));
    *read
}

/// Ana opened the chat and let Ben in, then said two things Ben hasn't
/// taken: its hot file, a cold file and two items held.
fn kept_chat(machine: Machine) -> (Machine, Device, Device, [u64; 2]) {
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut ben);
    ben.take_all(&machine, SESSION);
    let said = [ana.say(&machine, SESSION, "one"), ana.say(&machine, SESSION, "two")];
    (machine, ana, ben, said)
}

#[test]
fn a_chat_0_1_1_kept_is_written_in_this_releases_formats_before_anyone_is_answered() {
    let (machine, _, mut ben, said) = kept_chat(Machine::new(ROOMY));
    let before = machine.look(SESSION, &ben.key);
    let cold = cold_named(&machine);
    as_0_1_1_left_it(&machine.folder(SESSION));

    let machine = machine.restarted_unanswered();
    every_file_in_this_major(&machine);
    assert!(!machine.files(SESSION).contains(&cold), "its cold file is written as a new generation");
    let after = machine.look(SESSION, &ben.key);
    assert_eq!(orders(&after), said);
    assert_eq!((after.status, after.items), (before.status, before.items));
    assert_eq!(ben.take_all(&machine, SESSION).len(), 2, "both messages open for him");
}

#[test]
fn a_conversion_cut_short_reads_back_with_items_of_both_formats() {
    let (machine, _, ben, said) = kept_chat(Machine::new(ROOMY));
    let before = machine.look(SESSION, &ben.key);
    let folder = machine.folder(SESSION);
    let converted = folder.join(format!("{:016x}.item", said[1]));
    let item_in_this_major = std::fs::read(&converted).unwrap();
    as_0_1_1_left_it(&folder);
    // The conversion wrote one item before it was cut: the legacy cold
    // file is still the one named.
    std::fs::write(&converted, item_in_this_major).unwrap();

    let machine = machine.restarted_unanswered();
    every_file_in_this_major(&machine);
    let after = machine.look(SESSION, &ben.key);
    assert_eq!((after.status, after.items), (before.status, before.items));
}

#[test]
fn a_chat_0_1_1_kept_that_cant_be_written_now_goes_on_and_its_next_change_writes_it() {
    let (machine, mut ana, ben, said) = kept_chat(Machine::new(ROOMY));
    let folder = machine.folder(SESSION);
    as_0_1_1_left_it(&folder);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let machine = machine.restarted_unanswered();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains("in an earlier release's formats, couldn't be written"), "{logged}");
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), said, "read, and in memory");
    assert!(std::fs::read(folder.join("hot")).unwrap().starts_with(b"yorichat\0\0\0\x01"), "still 0.1.1's");

    let third = ana.say(&machine, SESSION, "three");
    every_file_in_this_major(&machine);
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), [said[0], said[1], third]);
}

#[test]
fn a_conversion_whose_cold_file_cant_be_written_keeps_every_item_and_the_next_finishes_it() {
    let disk = Arc::new(ColdUnwritable::default());
    let (machine, _, ben, said) = kept_chat(Machine::on(disk.clone(), ROOMY));
    let before = machine.look(SESSION, &ben.key);
    as_0_1_1_left_it(&machine.folder(SESSION));
    disk.failing.store(true, Ordering::SeqCst);

    let machine = machine.restarted_unanswered();
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains("in an earlier release's formats, couldn't be written"), "{logged}");
    let files = machine.files(SESSION);
    assert!(said.iter().all(|order| files.contains(&format!("{order:016x}.item"))), "an item went: {files:?}");
    disk.failing.store(false, Ordering::SeqCst);
    let machine = machine.restarted(ROOMY);
    every_file_in_this_major(&machine);
    let after = machine.look(SESSION, &ben.key);
    assert_eq!((after.status, after.items), (before.status, before.items));
}

/// The disk itself, but no cold file can be written while `failing`.
#[derive(Default)]
struct ColdUnwritable {
    failing: AtomicBool,
}

impl Disk for ColdUnwritable {
    fn write_synced(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let cold = path.file_name().is_some_and(|name| name.to_string_lossy().contains("cold-"));
        if cold && self.failing.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("no room for a cold file"));
        }
        OnDisk.write_synced(path, bytes)
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        OnDisk.rename(from, to)
    }

    fn link(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        OnDisk.link(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
        OnDisk.sync_dir(dir)
    }

    fn make_dir(&self, dir: &Path) -> std::io::Result<()> {
        OnDisk.make_dir(dir)
    }

    fn remove(&self, path: &Path) -> std::io::Result<()> {
        OnDisk.remove(path)
    }

    fn read(&self, path: &Path, most: u64) -> Read {
        OnDisk.read(path, most)
    }

    fn list(&self, dir: &Path) -> std::io::Result<Vec<Entry>> {
        OnDisk.list(dir)
    }
}

/// The name of the cold file `SESSION`'s chat keeps.
fn cold_named(machine: &Machine) -> String {
    machine.files(SESSION).into_iter().find(|name| name.starts_with("cold-")).expect("a cold file")
}

/// Every file of `SESSION`'s chat in this release's file major.
fn every_file_in_this_major(machine: &Machine) {
    for name in machine.files(SESSION) {
        let bytes = std::fs::read(machine.folder(SESSION).join(&name)).unwrap();
        let magic: &[u8] = match name.as_str() {
            "hot" => b"yorichat",
            name if name.starts_with("cold-") => b"yorichgr",
            _ => b"yoriitem",
        };
        assert!(bytes.starts_with(&[magic, &2u32.to_be_bytes()].concat()), "{name} isn't in file major 2");
    }
}

/// Write each file of the chat's `folder` again as 0.1.1 would have left
/// the same chat.
fn as_0_1_1_left_it(folder: &Path) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let body = &bytes[12..];
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let legacy = match name.as_str() {
            "hot" => written::hot_bytes(&written::hot_of(&wire::ChatRelayHot::decode(body).unwrap())),
            name if name.starts_with("cold-") => {
                written::cold_bytes(&written::cold_of(&wire::ChatRelayCold::decode(body).unwrap()))
            }
            _ => written::item_bytes(&written::item_of(&wire::ChatRelayItem::decode(body).unwrap())),
        };
        std::fs::write(&path, legacy).unwrap();
    }
}
