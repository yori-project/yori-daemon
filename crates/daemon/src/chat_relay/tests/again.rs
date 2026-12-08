//! What tells a chat's devices to ask again after `NotKept`, through
//! the file interface's fake: a
//! write of the session that succeeds, the relay's own tries among them,
//! which make every operation a write makes.

use super::fake_disk::{Failing, FakeDisk, Op};
use super::room::{Device, Machine, ROOMY, SESSION};
use crate::worktrees::scratch::Scratch;
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_proto::ChatRefusal;

/// A machine on the fake disk whose session has no chat, an owner's
/// device whose open of it the disk refused (no write of a file is
/// kept), and the public state it opened with.
fn open_refused() -> (Machine, Arc<FakeDisk>, (Device, Vec<u8>)) {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let mut ana = Device::new(&machine, true);
    let made = ana.home_create(&machine);
    disk.fail(Failing::When(Box::new(|op| matches!(op, Op::Write(..)))));
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Err(ChatRefusal::NotKept));
    (machine, disk, (ana, made))
}

/// Long after every try is due.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

#[test]
fn an_open_refused_not_kept_with_no_chat_hears_again_once_a_write_succeeds() {
    let (machine, disk, _) = open_refused();
    let mut woken = machine.relays.changes(SESSION);
    woken.borrow_and_update();
    disk.fail(Failing::None);
    // Nothing writes a session with no chat but the relay's own try.
    assert_eq!(machine.relays.retry_due(later()), None, "nothing left to try");
    assert!(woken.has_changed().unwrap(), "its watches were woken");
    assert_eq!(woken.borrow_and_update().kept_again, 1, "told to ask again");
    // The try left nothing behind.
    let relayed = machine.folder(SESSION).parent().unwrap().to_path_buf();
    assert!(disk.names(&relayed).iter().all(|name| !name.starts_with('.')), "{:?}", disk.names(&relayed));
}

#[test]
fn a_try_that_makes_a_folder_but_cant_write_a_file_tells_nothing_and_waits_longer() {
    let (machine, disk, _) = open_refused();
    let mut woken = machine.relays.changes(SESSION);
    woken.borrow_and_update();
    assert!(disk.done().iter().any(|op| matches!(op, Op::MakeDir(_))), "folders are made");
    let first = later();
    let next = machine.relays.retry_due(first).expect("tried again later");
    assert_eq!(woken.borrow().kept_again, 0, "told to ask again while nothing is kept");
    assert_eq!(next, first + Duration::from_secs(2), "a second, doubled");
    let next_again = machine.relays.retry_due(next).expect("tried again later");
    assert_eq!(next_again, next + Duration::from_secs(4));
    // Only due tries are made: none before then.
    assert_eq!(machine.relays.retry_due(next_again - Duration::from_secs(1)), Some(next_again));
}

#[test]
fn a_request_written_after_a_not_kept_tells_the_session_to_ask_again() {
    let (machine, disk, (ana, made)) = open_refused();
    let mut woken = machine.relays.changes(SESSION);
    woken.borrow_and_update();
    disk.fail(Failing::None);
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Ok(()));
    assert_eq!(woken.borrow().kept_again, 1, "the open, written, told it");
    assert_eq!(machine.relays.retry_due(later()), None, "nothing left to try");
}

#[test]
fn a_try_whose_folder_sync_fails_leaves_no_file_behind() {
    let (machine, disk, _) = open_refused();
    let relayed = machine.folder(SESSION).parent().unwrap().to_path_buf();
    let synced = relayed.clone();
    disk.fail(Failing::When(Box::new(move |op| matches!(op, Op::SyncDir(dir) if *dir == synced))));
    assert!(machine.relays.retry_due(later()).is_some(), "a try whose sync failed counted as kept");
    let left = disk.names(&relayed);
    assert!(left.iter().all(|name| !name.contains("write-test")), "{left:?}");
}

#[tokio::test]
async fn while_sealed_the_relay_tries_no_write_and_says_none_is_due_until_it_unseals() {
    let (machine, disk, _) = open_refused();
    disk.fail(Failing::None);
    let news = machine.relays.retry_news();
    // The refusal's own news, taken.
    news.notified().await;
    machine.relays.seal();
    assert_eq!(machine.relays.retry_due(later()), None, "a try due while nothing may be written");
    let refused = machine.relays.inner.lock().unwrap().refused_since.contains_key(&SESSION);
    assert!(refused, "tried while sealed");
    machine.relays.unseal();
    let told = tokio::time::timeout(Duration::ZERO, news.notified()).await;
    assert!(told.is_ok(), "the tries weren't told it unsealed");
    assert!(
        machine.relays.retry_due(later()).is_none()
            && !machine.relays.inner.lock().unwrap().refused_since.contains_key(&SESSION)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_is_told_to_ask_again_once_a_write_of_its_chat_is_kept() {
    use super::carry_on::{connect, open_as, start_session, started};
    use super::watching::{until, watch};
    use std::os::unix::fs::PermissionsExt as _;
    use yori_proto::{Again, ServerMsg};
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from writing in a folder");
        return;
    }
    let home = Scratch::new();
    let (d, _) = started(&home).await;
    let session = start_session(&home, &d).await;
    let own = d.identity.device_key().unwrap();
    let device = *own.public().as_bytes();
    let mut chat = open_as(&d, session, &own);
    let mut link = connect(&d).await;
    let watching = watch(&mut link, 1).await;
    assert!(matches!(watching, (on, ServerMsg::ChatWatching { .. }) if on != 0), "{watching:?}");

    let folder = crate::chat_relay::store::dir(home.path()).join(format!("{session:016x}"));
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let sent = chat.send(yori_chat::Text::new("not kept").unwrap()).unwrap();
    let post = yori_proto::ChatPost::ToChat(bytes::Bytes::from(sent.ciphertext));
    let refused = d.chat_relays.post(session, &device, post).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(refused, Err(ChatRefusal::NotKept));
    // The relay's own try, due by then, is kept: the watch is told.
    assert_eq!(d.chat_relays.retry_due(later()), None);
    let again = until(&mut link, |msg| matches!(msg, ServerMsg::ChatAgain(_))).await;
    assert_eq!(again, ServerMsg::ChatAgain(Again::Kept));
}
