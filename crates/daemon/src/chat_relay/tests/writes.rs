//! How the relay writes, through the file
//! interface's recording fake: the order of every operation of a post, a
//! commit, key packages, a report and an open; every state a power loss
//! leaves of each, read back at start; a failure at each operation
//! (`NotKept`, memory unchanged, `ChatAgain(Kept)` after the next good
//! write); and, on the real disk, the relay killed at every operation.

use super::fake_disk::{Failing, FakeDisk, Op};
use super::room::{Device, Machine, ROOMY, SESSION};
use crate::chat_relay::disk::{Disk, Entry, OnDisk, Read};
use crate::chat_relay::store;
use crate::worktrees::scratch::Scratch;
use bytes::Bytes;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use yori_chat::Text;
use yori_proto::chat::{MAX_KEY_PACKAGE, MAX_KEY_PACKAGES};
use yori_proto::{CannotFollow, ChatDevice, ChatPost, ChatRefusal};

/// What a test asks of a chat that Ana opened and let Ben into, Cy
/// waiting with a role and no key packages given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// Ana says something.
    Post,
    /// Ana lets Cy in, with a key package Cy gave her.
    Commit,
    /// Cy gives key packages.
    KeyPackages,
    /// Ben says he missed something of the chat's epoch.
    Report,
    /// Ana opens the chat of another session, which has none.
    Open,
}

const EVERY_ASK: [Ask; 5] = [Ask::Post, Ask::Commit, Ask::KeyPackages, Ask::Report, Ask::Open];

/// The session an open is asked of.
const OTHER: u64 = SESSION + 1;

/// A machine with the chat each ask starts from, on `disk`, and what the
/// ask needs of it, made ready: everything up to it lasting.
struct Scene {
    machine: Machine,
    ana: Device,
    ben: Device,
    cy: Device,
}

impl Scene {
    fn on(scratch: Scratch, disk: Arc<dyn Disk>) -> Scene {
        let machine = Machine::in_home(scratch, disk, ROOMY);
        let mut ana = Device::opening(&machine, SESSION);
        let mut ben = Device::new(&machine, false);
        ana.let_in(&machine, SESSION, &mut ben);
        let cy = Device::new(&machine, false);
        ana.say(&machine, SESSION, "before");
        Scene { machine, ana, ben, cy }
    }

    /// On the recording fake, everything so far lasting.
    fn faked() -> (Scene, Arc<FakeDisk>) {
        let scratch = Scratch::new();
        let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
        let scene = Scene::on(scratch, disk.clone());
        disk.settle();
        (scene, disk)
    }

    /// The session `ask` changes.
    fn session(ask: Ask) -> u64 {
        if ask == Ask::Open { OTHER } else { SESSION }
    }

    /// Ask it: what the relay answered, or refused.
    fn ask(&mut self, ask: Ask) -> Result<(), ChatRefusal> {
        let (machine, relays) = (&self.machine, &self.machine.relays);
        match ask {
            Ask::Post => {
                let sent = self.ana.chat.as_mut().unwrap().send(Text::new("asked").unwrap()).unwrap();
                relays.post(SESSION, &self.ana.key, ChatPost::ToChat(Bytes::from(sent.ciphertext))).unwrap().map(drop)
            }
            Ask::Commit => {
                let add = self.ana.adding(&self.cy);
                relays.post(SESSION, &self.ana.key, add).unwrap().map(drop)
            }
            Ask::KeyPackages => {
                let packages = vec![Bytes::from(self.cy.key_package())];
                relays.give_key_packages(SESSION, self.cy.key, packages).unwrap()
            }
            Ask::Report => {
                let chat = machine.chat_id(SESSION);
                let epoch = machine.epoch(SESSION);
                relays.cannot_follow(SESSION, &self.ben.key, &chat, (epoch, CannotFollow::Missed)).unwrap()
            }
            Ask::Open => {
                let id = machine.next_chat_id(OTHER);
                let chat = self.ana.home_create_as(machine, id);
                relays.open(OTHER, self.ana.key, &chat).unwrap()
            }
        }
    }
}

/// What the relay holds of `session`'s chat, as its files would say it:
/// its hot file, its cold file's bytes, and the orders of its items.
type Kept = Option<((Vec<u8>, Vec<u8>), Vec<u64>)>;

fn kept(machine: &Machine, session: u64) -> Kept {
    let inner = machine.relays.inner.lock().unwrap();
    let chat = inner.chats.get(&session)?;
    let hot = store::encode_hot(&chat.hot_file(), chat.carried().hot.as_ref()).unwrap().bytes;
    let cold = store::encode_cold(&chat.cold_file(), chat.carried().cold.as_ref()).unwrap().bytes;
    let mut items = chat.held_orders();
    items.sort_unstable();
    Some(((hot, cold), items))
}

#[test]
fn every_change_writes_what_nothing_names_then_switches_then_tidies_each_after_its_sync() {
    for ask in EVERY_ASK {
        let (mut scene, disk) = Scene::faked();
        assert_eq!(scene.ask(ask), Ok(()), "{ask:?}");
        let done = disk.done();
        check_order(&done, ask);
    }
}

/// The rule's order, of `done`: each file renamed was synced after its
/// last write and before its rename; each folder renamed was synced
/// before it; the switch (the last rename) comes after a sync of the
/// folders the renames before it went into, and is followed by a sync of
/// its own folder; and anything removed after it, only once that sync is
/// done.
fn check_order(done: &[Op], ask: Ask) {
    let renames: Vec<usize> = (0..done.len()).filter(|at| matches!(done[*at], Op::Rename(..))).collect();
    let switch = *renames.last().unwrap_or_else(|| panic!("{ask:?} renamed nothing: {done:#?}"));
    for at in &renames {
        let Op::Rename(from, to) = &done[*at] else { unreachable!() };
        let synced = |op: &Op| matches!(op, Op::SyncFile(p) | Op::SyncDir(p) if p == from);
        let last_write = done[..*at].iter().rposition(|op| matches!(op, Op::Write(p, _) if p == from));
        let synced_at = done[..*at].iter().rposition(synced);
        assert!(synced_at > last_write && synced_at.is_some(), "{ask:?}: {from:?} renamed unsynced: {done:#?}");
        if *at != switch {
            let into = to.parent().unwrap();
            let synced_into = done[*at..switch].iter().any(|op| matches!(op, Op::SyncDir(d) if d == into));
            assert!(synced_into, "{ask:?}: the switch came before {into:?} was synced: {done:#?}");
        }
    }
    // Every file written before the switch is synced before it, renamed
    // or not (an opening folder's files aren't).
    for (at, op) in done[..switch].iter().enumerate() {
        let Op::Write(path, _) = op else { continue };
        let synced = done[at..switch].iter().any(|op| matches!(op, Op::SyncFile(p) if p == path));
        assert!(synced, "{ask:?}: {path:?} unsynced at the switch: {done:#?}");
    }
    let Op::Rename(_, to) = &done[switch] else { unreachable!() };
    let folder = to.parent().unwrap();
    let synced = done[switch..].iter().position(|op| matches!(op, Op::SyncDir(d) if d == folder));
    let synced = switch + synced.unwrap_or_else(|| panic!("{ask:?}: never synced after the switch: {done:#?}"));
    let removed = done[switch..synced].iter().find(|op| matches!(op, Op::Remove(_)));
    assert!(removed.is_none(), "{ask:?}: tidied before the switch lasted: {done:#?}");
}

#[test]
fn every_state_a_power_loss_leaves_reads_back_as_the_chat_before_or_after_never_damaged() {
    for ask in EVERY_ASK {
        let (mut scene, disk) = Scene::faked();
        let session = Scene::session(ask);
        let before = kept(&scene.machine, session);
        assert_eq!(scene.ask(ask), Ok(()), "{ask:?}");
        let after = kept(&scene.machine, session);
        assert_ne!(before, after, "{ask:?} changed nothing");
        let states = disk.power_losses();
        assert!(states.len() > 1, "{ask:?}: a power loss can leave only one state?");
        // Once the last folder sync is done the change lasts: a loss from
        // then on reads it back.
        let done = disk.done();
        let lasting_from = done.iter().rposition(|op| matches!(op, Op::SyncDir(_))).map_or(done.len(), |at| at + 1);
        let mut machine = scene.machine;
        for state in states {
            let upto = state.upto;
            machine = machine.restarted_on(Arc::new(state.disk), ROOMY);
            let back = kept(&machine, session);
            assert!(back == before || back == after, "{ask:?}: read back as neither before nor after");
            assert!(upto < lasting_from || back == after, "{ask:?}: lost by a power loss after its last sync");
            let logged = machine.logged.lock().unwrap().join("\n");
            assert!(!logged.contains("moved aside") && !logged.contains("left as it is"), "{ask:?}: {logged}");
        }
    }
}

#[test]
fn a_failure_at_any_operation_is_not_kept_with_memory_as_before_or_stands_and_reads_back() {
    for ask in EVERY_ASK {
        let (mut dry, disk) = Scene::faked();
        disk.fail(Failing::None);
        dry.ask(ask).unwrap();
        let operations = disk.attempted();
        let mut seen = (false, false);
        for at in 0..operations {
            let (mut scene, disk) = Scene::faked();
            let session = Scene::session(ask);
            let before = kept(&scene.machine, session);
            let mut woken = scene.machine.relays.changes(session);
            woken.borrow_and_update();
            disk.fail(Failing::At(at));
            let answer = scene.ask(ask);
            disk.fail(Failing::None);
            match answer {
                Err(ChatRefusal::NotKept) => {
                    seen.0 = true;
                    assert_eq!(kept(&scene.machine, session), before, "{ask:?} at {at}: memory changed");
                    // The next good write tells the watches to ask again.
                    let next = scene.machine.relays.retry_due(Instant::now() + Duration::from_secs(3600));
                    assert_eq!(next, None, "{ask:?} at {at}: still to be tried");
                    assert_eq!(woken.borrow().kept_again, 1, "{ask:?} at {at}: told again");
                    let machine = scene.machine.restarted(ROOMY);
                    assert_eq!(kept(&machine, session), before, "{ask:?} at {at}: on disk");
                }
                Ok(()) => {
                    seen.1 = true;
                    let now = kept(&scene.machine, session);
                    assert_ne!(now, before, "{ask:?} at {at}: done, and nothing changed");
                    assert_eq!(woken.borrow().kept_again, 0, "{ask:?} at {at}: nothing was refused");
                    let machine = scene.machine.restarted(ROOMY);
                    assert_eq!(kept(&machine, session), now, "{ask:?} at {at}: done, and not on disk");
                }
                Err(other) => panic!("{ask:?} at {at}: refused {other:?}"),
            }
        }
        assert!(seen.0 && seen.1, "{ask:?}: failures were all of one kind: {seen:?}");
    }
}

#[test]
fn a_change_whose_last_sync_failed_stands_and_leaves_what_it_superseded() {
    let (mut scene, disk) = Scene::faked();
    let folder = scene.machine.folder(SESSION);
    let generation = |disk: &FakeDisk| disk.names(&folder).into_iter().filter(|name| name.starts_with("cold-")).count();
    // The sync after the switch is the last sync of a change.
    disk.fail(Failing::When(Box::new({
        let hot = folder.join("hot");
        let switched = Arc::new(Mutex::new(false));
        move |op| {
            let mut switched = switched.lock().unwrap();
            *switched |= matches!(op, Op::Rename(_, to) if *to == hot);
            *switched && matches!(op, Op::SyncDir(_))
        }
    })));
    assert_eq!(scene.ask(Ask::KeyPackages), Ok(()));
    assert_eq!(generation(&disk), 2, "the cold file it superseded stays");
    let logged = scene.machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains("a power loss may undo it"), "{logged}");
    disk.fail(Failing::None);
    let machine = scene.machine.restarted(ROOMY);
    assert_eq!(generation(&disk), 1, "named by nothing, removed at start");
    drop(machine);
}

#[test]
fn a_relay_killed_at_any_operation_on_the_disk_reads_back_what_it_answered() {
    for ask in EVERY_ASK {
        let operations = {
            let dying = Arc::new(Dying::default());
            let mut scene = Scene::on(Scratch::new(), dying.clone());
            dying.die_after(usize::MAX);
            scene.ask(ask).unwrap();
            dying.done()
        };
        for at in 0..operations {
            let dying = Arc::new(Dying::default());
            let mut scene = Scene::on(Scratch::new(), dying.clone());
            let session = Scene::session(ask);
            let before = kept(&scene.machine, session);
            dying.die_after(at);
            let answer = scene.ask(ask);
            let now = kept(&scene.machine, session);
            let machine = scene.machine.restarted_on(Arc::new(OnDisk), ROOMY);
            let back = kept(&machine, session);
            match answer {
                Err(ChatRefusal::NotKept) => assert_eq!(back, before, "{ask:?} killed at {at}: refused, yet kept"),
                Ok(()) => assert_eq!(back, now, "{ask:?} killed at {at}: answered, and lost"),
                Err(other) => panic!("{ask:?} killed at {at}: refused {other:?}"),
            }
        }
    }
}

#[test]
fn a_message_post_writes_its_item_and_the_hot_file_alone() {
    let (mut scene, disk) = Scene::faked();
    // Devices wait with all the key packages they may give, each as big as
    // it may be: what a cold file holds, never written for a message.
    let packages = vec![Bytes::from(vec![7; MAX_KEY_PACKAGE]); MAX_KEY_PACKAGES];
    for n in 0..ROOMY.waiting {
        let device: ChatDevice = [&[0xee; 24][..], &n.to_be_bytes()].concat().try_into().unwrap();
        scene.machine.give_role(device, false);
        scene.machine.relays.give_key_packages(SESSION, device, packages.clone()).unwrap().unwrap();
    }
    disk.settle();
    assert_eq!(scene.ask(Ask::Post), Ok(()));
    let written: Vec<(String, usize)> = disk
        .done()
        .iter()
        .filter_map(|op| match op {
            Op::Write(path, bytes) => Some((name(path), bytes.len())),
            _ => None,
        })
        .collect();
    let bytes: usize = written.iter().map(|(_, len)| len).sum();
    eprintln!("a message post with {} devices waiting wrote {bytes} bytes: {written:?}", ROOMY.waiting);
    assert_eq!(written.len(), 2, "its item and the hot file: {written:?}");
    assert!(written.iter().all(|(name, _)| !name.contains("cold-")), "{written:?}");
    assert!(bytes < 32 << 10, "{bytes} bytes for a message");
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// The disk, until it dies: from then on every operation fails, as a
/// relay killed there would do nothing more.
#[derive(Default)]
pub(super) struct Dying {
    /// How many more operations it does; `None`: no end.
    left: Mutex<Option<usize>>,
    done: Mutex<usize>,
}

impl Dying {
    /// It dies after `count` more operations.
    pub(super) fn die_after(&self, count: usize) {
        *self.left.lock().unwrap() = Some(count);
        *self.done.lock().unwrap() = 0;
    }

    /// The operations done since it was told when to die.
    pub(super) fn done(&self) -> usize {
        *self.done.lock().unwrap()
    }

    fn alive(&self) -> std::io::Result<()> {
        let mut left = self.left.lock().unwrap();
        match left.as_mut() {
            Some(0) => Err(std::io::Error::other("the relay was killed")),
            Some(count) => {
                *count -= 1;
                *self.done.lock().unwrap() += 1;
                Ok(())
            }
            None => Ok(()),
        }
    }
}

impl Disk for Dying {
    /// Two operations, as the fake counts them: killed between them, the
    /// file is written and its sync never answered.
    fn write_synced(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        self.alive()?;
        if let Err(killed) = self.alive() {
            let _ = OnDisk.write_synced(path, bytes);
            return Err(killed);
        }
        OnDisk.write_synced(path, bytes)
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.alive().and_then(|()| OnDisk.rename(from, to))
    }

    fn link(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.alive().and_then(|()| OnDisk.link(from, to))
    }

    fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
        self.alive().and_then(|()| OnDisk.sync_dir(dir))
    }

    fn make_dir(&self, dir: &Path) -> std::io::Result<()> {
        self.alive().and_then(|()| OnDisk.make_dir(dir))
    }

    fn remove(&self, path: &Path) -> std::io::Result<()> {
        self.alive().and_then(|()| OnDisk.remove(path))
    }

    fn read(&self, path: &Path, most: u64) -> Read {
        OnDisk.read(path, most)
    }

    fn list(&self, dir: &Path) -> std::io::Result<Vec<Entry>> {
        OnDisk.list(dir)
    }
}

#[test]
fn a_tend_that_couldnt_be_written_ends_no_chat_and_the_next_that_is_does() {
    let (scene, disk) = Scene::faked();
    let machine = &scene.machine;
    // No owner's device has its role: the chat ends, once its tend lasts.
    machine.take_role(&scene.ana.key);
    disk.fail(Failing::When(Box::new(|op| matches!(op, Op::Write(..)))));
    machine.relays.tend();
    assert!(machine.look(SESSION, &scene.ben.key).status.open().is_some(), "ended by a tend that wasn't written");
    disk.fail(Failing::None);
    machine.relays.tend();
    assert_eq!(machine.look(SESSION, &scene.ben.key).status.open(), None, "never ended");
}

#[test]
fn the_relay_key_is_made_through_the_file_interface_synced_then_linked_then_its_folder_synced() {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let home = machine.scratch.path().to_path_buf();
    let key = home.join(crate::chat_relay::relay_key::KEY_FILE);
    let done = disk.done();
    let linked = done.iter().position(|op| matches!(op, Op::Link(_, to) if *to == key));
    let linked = linked.unwrap_or_else(|| panic!("not linked through the file interface: {done:#?}"));
    assert!(matches!(&done[linked - 1], Op::SyncFile(_)), "linked unsynced: {done:#?}");
    assert!(done[linked..].iter().any(|op| matches!(op, Op::SyncDir(dir) if *dir == home)), "{done:#?}");
    // A power loss once it is made keeps it.
    for loss in disk.power_losses().into_iter().filter(|loss| loss.upto == done.len()) {
        assert!(matches!(loss.disk.read(&key, 64), Read::Bytes(bytes) if bytes.len() == 32), "lost");
    }
}
