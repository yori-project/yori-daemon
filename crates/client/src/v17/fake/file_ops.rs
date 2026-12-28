//! What `file-ops` added, from a daemon the test plays in major 1: an
//! older one is never sent it, refused here saying which release has it;
//! each refusal told as a value is its own error; and a read is never
//! longer than was asked for.

use super::major_one::{OneDaemon, Welcomed, establishing_welcomed};
use super::*;
use proto::file_ops::FileOpAsk;
use proto::{FileInfo, Modified, Refusal, capability, m1};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

const NEW: &str = "/home/kai/new";

/// A client greeted in major 1 by a daemon listing every registered
/// capability, but `file-ops` if it is `older`.
async fn connected(older: bool) -> (Arc<Core>, OneDaemon) {
    let listed = proto::CAPABILITIES.iter().filter(|c| !older || **c != capability::FILE_OPS);
    let build = proto::Build { release: "0.1.46".into(), build: "played".into(), made: proto::Made::Unsaid };
    let welcomed = Welcomed { transport: LOCAL, capabilities: listed.map(|c| c.to_string()).collect(), build };
    let empty = |id| ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None };
    let answer = |id| m1::encode_server(0, &empty(id)).expect("major 1 carries it");
    let (core, established, d) = establishing_welcomed(welcomed, answer).await;
    established.unwrap();
    (core, d)
}

#[tokio::test]
async fn an_older_daemon_is_sent_none_of_it_and_the_error_names_the_release() {
    let (core, mut d) = connected(true).await;
    let new = Path::new(NEW);
    let refused = [
        core.create_file(new).await.err(),
        core.create_folder(new, true).await.err(),
        core.rename_path(new, new).await.err(),
        core.delete_path(new, true).await.err(),
        core.write_file_create_new(new, Bytes::from_static(b"x")).await.err(),
        core.read_file_up_to(new, NonZeroU64::MIN).await.err(),
    ];
    for error in refused {
        let Some(Error::Unsupported(why)) = &error else { panic!("{error:?}") };
        assert!(why.contains(capability::FILE_OPS_SINCE), "{why}");
    }
    // The next thing it hears is the next request: none of those was sent.
    let listing = tokio::spawn(async move { core.list_folder(Path::new("/")).await });
    assert!(matches!(d.next().await, (0, ClientMsg::ListFolder { .. })));
    listing.abort();
}

#[tokio::test]
async fn each_refusal_told_as_a_value_is_its_own_error() {
    let (core, mut d) = connected(false).await;
    let path = || NEW.to_string();
    let cases = [
        (Refusal::AlreadyExists { path: path() }, Error::AlreadyExists(PathBuf::from(NEW))),
        (Refusal::NotEmpty { path: path() }, Error::NotEmpty(PathBuf::from(NEW))),
        (Refusal::NotThere { path: path() }, Error::NotThere(PathBuf::from(NEW))),
    ];
    for (refusal, error) in cases {
        let deleting = tokio::spawn({
            let core = core.clone();
            async move { core.delete_path(Path::new(NEW), false).await }
        });
        let (0, ClientMsg::FileOp(FileOpAsk::DeletePath { id, .. })) = d.next().await else { panic!("not asked") };
        d.send(0, &ServerMsg::Refused { id, refusal }).await;
        let answered = tokio::time::timeout(Duration::from_secs(10), deleting).await.expect("never answered");
        assert_eq!(answered.unwrap(), Err(error));
    }
}

#[tokio::test]
async fn an_upload_that_fails_as_it_ends_is_the_error_its_value_says() {
    let (core, mut d) = connected(false).await;
    let writing =
        tokio::spawn(async move { core.write_file_create_new(Path::new(NEW), Bytes::from_static(b"x")).await });
    let (0, ClientMsg::FileOp(FileOpAsk::WriteFileNew { id, .. })) = d.next().await else { panic!("not asked") };
    d.send(5, &ServerMsg::Ready { id }).await;
    let there = Some(Refusal::AlreadyExists { path: NEW.into() });
    d.send(5, &ServerMsg::Failed { message: "in words".into(), refusal: there }).await;
    let written = tokio::time::timeout(Duration::from_secs(10), writing).await.expect("never answered").unwrap();
    assert_eq!(written, Err(Error::AlreadyExists(PathBuf::from(NEW))));
}

/// A daemon that sends past the limit, or past the size it said of a file
/// read whole, isn't read on without end.
#[tokio::test]
async fn a_read_sent_more_than_it_asked_for_fails() {
    for most in [NonZeroU64::new(3), None] {
        let (core, mut d) = connected(false).await;
        let reading = tokio::spawn(async move {
            match most {
                Some(most) => core.read_file_up_to(Path::new(NEW), most).await,
                None => core.read_file_full(Path::new(NEW)).await,
            }
        });
        let (0, ClientMsg::FileOp(FileOpAsk::ReadFile { id, max_bytes, .. })) = d.next().await else {
            panic!("not asked")
        };
        assert_eq!(max_bytes, most.map_or(0, NonZeroU64::get));
        let time = Modified { secs: 0, nanos: 0 };
        let file = FileInfo { path: NEW.into(), size: 3, modified: time, mode: 0o644, inode: 1, changed: time };
        d.send(5, &ServerMsg::Reading { id, file }).await;
        d.send(5, &ServerMsg::Data(Bytes::from_static(b"four"))).await;
        let read = tokio::time::timeout(Duration::from_secs(10), reading).await.expect("read on").unwrap();
        assert!(matches!(&read, Err(Error::NotAnswered(why)) if why.contains("more of the file")), "{read:?}");
    }
}
