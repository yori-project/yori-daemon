//! What a daemon the test plays says of itself without being asked: its
//! build, kept from the welcome, and the files it didn't read, told by one
//! that tells them, asked of `Status` once of one in major 1 that doesn't,
//! and not told once the connection is lost.

use super::major_one::{OneDaemon, Welcomed, establishing_on, establishing_welcomed};
use super::*;
use crate::v17::Transport;
use proto::{FileLeftAlone, FileSetAside, FilesNotRead, LeftAlone, Made, capability, m1};

/// A chat a later release wrote, left alone, and a damaged history set
/// aside.
fn not_read() -> FilesNotRead {
    let later = FileLeftAlone { kind: "chat-relay-hot".into(), why: LeftAlone::NewerMajor(3) };
    let aside = FileSetAside { kind: "history".into(), copy: Some("/h/history/7.log.corrupt-1".into()) };
    FilesNotRead { left_alone: vec![later], set_aside: vec![aside] }
}

/// A build of 0.1.3 the release pipeline made.
fn released() -> proto::Build {
    proto::Build {
        release: "0.1.3".into(),
        build: "0123456789ab".into(),
        made: Made::Released { commit: "a1b2c3d".into() },
    }
}

/// Every capability registered, `files-not-read-news` among them unless
/// `as_0_1_2`, whose daemons can't tell them.
fn capabilities(as_0_1_2: bool) -> Vec<String> {
    let listed = proto::CAPABILITIES.iter().filter(|c| !as_0_1_2 || **c != capability::FILES_NOT_READ_NEWS);
    listed.map(|c| c.to_string()).collect()
}

/// How an Owner's client of a daemon that tells them is welcomed.
fn telling() -> Welcomed {
    Welcomed { transport: LOCAL, capabilities: capabilities(false), build: released() }
}

/// The answer to subscription `id`: no sessions.
fn empty(id: u64) -> ServerMsg {
    ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None }
}

/// A client greeted in major 1 as `welcomed` says, its subscription
/// answered with an empty snapshot.
async fn connected(welcomed: Welcomed) -> (Arc<Core>, OneDaemon) {
    let answer = |id| m1::encode_server(0, &empty(id)).expect("major 1 carries it");
    let (core, established, d) = establishing_welcomed(welcomed, answer).await;
    established.unwrap();
    (core, d)
}

/// The build the client knows, as [`crate::Client::build`] gives it.
fn build(core: &Core) -> Option<proto::Build> {
    core.said.build.borrow().clone()
}

/// What the client keeps of the files not read, as
/// [`crate::Client::files_not_read`] gives it.
fn files_not_read(core: &Core) -> tokio::sync::watch::Receiver<Option<FilesNotRead>> {
    core.said.files_not_read.subscribe()
}

/// The files not read as told, once they change from what `told` saw.
async fn next_told(told: &mut tokio::sync::watch::Receiver<Option<FilesNotRead>>) -> Option<FilesNotRead> {
    tokio::time::timeout(Duration::from_secs(10), told.changed()).await.expect("nothing told").expect("shut down");
    told.borrow_and_update().clone()
}

/// The next request the daemon hears is `LastUpdate`, asked now: nothing
/// else was asked meanwhile.
async fn asks_nothing_more(core: &Arc<Core>, d: &mut OneDaemon) {
    let asking = tokio::spawn({
        let core = core.clone();
        async move { core.last_update().await }
    });
    let (0, ClientMsg::LastUpdate { id }) = d.next().await else { panic!("something else was asked") };
    d.send(0, &ServerMsg::LastUpdate { id, update: None }).await;
    asking.await.unwrap().unwrap();
}

#[tokio::test]
async fn the_build_and_the_files_not_read_a_daemon_tells_are_kept_until_its_connection_is_lost() {
    let (core, mut d) = connected(telling()).await;
    assert_eq!(build(&core), Some(released()), "as its welcome said it");
    let mut told = files_not_read(&core);
    assert_eq!(*told.borrow(), None, "not told yet");
    d.send(0, &ServerMsg::FilesNotRead(not_read())).await;
    assert_eq!(next_told(&mut told).await, Some(not_read()));
    asks_nothing_more(&core, &mut d).await;

    drop(d);
    assert_eq!(next_told(&mut told).await, None, "not told once the connection is lost");
    assert_eq!(build(&core), None, "no build without a connection");
}

/// A client closed for good keeps nothing its connection said.
#[tokio::test]
async fn a_client_closed_for_good_is_left_not_told() {
    let (core, mut d) = connected(telling()).await;
    let mut told = files_not_read(&core);
    d.send(0, &ServerMsg::FilesNotRead(not_read())).await;
    assert_eq!(next_told(&mut told).await, Some(not_read()));
    core.close_now();
    assert_eq!(*told.borrow(), None, "told by a connection closed for good");
}

/// What a connection tells is kept only once it is the client's: one
/// whose subscription is refused, never installed, leaves them not told.
#[tokio::test]
async fn the_files_not_read_a_connection_tells_before_its_subscription_is_refused_are_never_kept() {
    let core = new_core();
    let refusing = |mut d: OneDaemon, id| async move {
        d.send(0, &ServerMsg::FilesNotRead(not_read())).await;
        d.send(0, &ServerMsg::Error { id: Some(id), message: "not now".into() }).await;
        d
    };
    let (established, _d) = establishing_on(&core, telling(), refusing).await;
    assert!(established.is_err(), "the subscription was refused");
    assert_eq!(*files_not_read(&core).borrow(), None, "told by a connection that never was the client's");
}

/// A fresh connection dialed beside one in doubt tells its lists before it
/// is the client's; the old one is lost meanwhile, which clears what it
/// told; the new one's lists are kept once it is installed.
#[tokio::test]
async fn a_fresh_connection_beside_a_lost_one_keeps_what_it_told_before_it_was_installed() {
    let (core, mut old) = connected(telling()).await;
    let mut told = files_not_read(&core);
    let every_file_read = FilesNotRead { left_alone: Vec::new(), set_aside: Vec::new() };
    old.send(0, &ServerMsg::FilesNotRead(every_file_read.clone())).await;
    assert_eq!(next_told(&mut told).await, Some(every_file_read));
    let mut connection = core.link.subscribe();
    let mut latest = core.news.latest_release.subscribe();
    let telling_then_lost = |mut d: OneDaemon, id| async move {
        d.send(0, &ServerMsg::FilesNotRead(not_read())).await;
        // Read after the telling, so once it is kept the telling was read:
        // a release is kept whichever connection tells it.
        d.send(0, &ServerMsg::Release { latest: Some("0.1.9".into()) }).await;
        latest.wait_for(|l| l.is_some()).await.unwrap();
        drop(old);
        connection.wait_for(|l| l.is_none()).await.unwrap();
        d.send(0, &empty(id)).await;
        d
    };
    let (established, _new) = establishing_on(&core, telling(), telling_then_lost).await;
    established.unwrap();
    assert_eq!(*files_not_read(&core).borrow(), Some(not_read()), "what the new connection told");
}

#[tokio::test]
async fn an_owners_client_of_a_daemon_that_doesnt_tell_them_asks_its_status_once() {
    let welcomed = Welcomed { transport: LOCAL, capabilities: capabilities(true), build: released() };
    let (core, mut d) = connected(welcomed).await;
    let mut told = files_not_read(&core);
    let (0, ClientMsg::Status { id }) = d.next().await else { panic!("its status wasn't asked") };
    let ServerMsg::Status { status, limits, .. } = status(id) else { unreachable!() };
    let status = proto::DaemonStatus { left_alone: not_read().left_alone, set_aside: not_read().set_aside, ..status };
    d.send(0, &ServerMsg::Status { id, status, limits }).await;
    assert_eq!(next_told(&mut told).await, Some(not_read()), "as its status says them");
    asks_nothing_more(&core, &mut d).await;
}

#[tokio::test]
async fn a_members_client_never_asks_for_them() {
    let member = Transport { owns_machine: false };
    let (core, mut d) =
        connected(Welcomed { transport: member, capabilities: capabilities(true), build: released() }).await;
    asks_nothing_more(&core, &mut d).await;
    assert_eq!(*files_not_read(&core).borrow(), None);
}

/// The status of a daemon with nothing running and no file left unread,
/// answering `id`.
fn status(id: u64) -> ServerMsg {
    let status = proto::DaemonStatus {
        build: released(),
        pid: 1,
        holders: Vec::new(),
        terminals: Vec::new(),
        lost: Vec::new(),
        ended: Vec::new(),
        left_alone: Vec::new(),
        set_aside: Vec::new(),
    };
    let memory = proto::MemoryGuard::None { why: "played".into() };
    let limits = proto::LimitsStatus { memory, holders: Vec::new(), terminals: Vec::new() };
    ServerMsg::Status { id, status, limits }
}
