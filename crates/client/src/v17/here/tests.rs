//! Reaching this machine's daemon, played on a socket in a scratch home:
//! an answer to the preamble that can't be read, and a refusal there, are
//! no daemon, never reached again; a daemon met in legacy is settled again
//! with the preamble when its release answers it, and kept when it is
//! 0.1.1.

use super::*;
use crate::Options;
use crate::fake::in_major_one;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixListener;
use yori_proto::settle::answer::Answer;
use yori_proto::settle::preamble::PREAMBLE_BYTES;
use yori_proto::{self as proto, ClientMsg, Greeting, Role, ServerMsg, Welcome};

const WAIT: Duration = Duration::from_secs(10);

/// A home in a scratch folder, and the socket its daemon is played on.
fn scratch_home() -> (PathBuf, UnixListener) {
    let mut template = *b"/tmp/yori-here-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
    let listener = UnixListener::bind(home.join("daemon.sock")).unwrap();
    (home, listener)
}

/// A client of `home` connecting: the client, or why it got none. It
/// never starts a daemon (there is no `yori` to), so one it doesn't reach
/// on the socket fails the test by the wait.
async fn connect(home: &std::path::Path) -> Result<Arc<Core>, Error> {
    let mut options = Options::new(home);
    (options.yori, options.env) = (Some("/nonexistent/yori".into()), Some(Vec::new()));
    let connected = tokio::time::timeout(WAIT, Core::connect(options)).await.expect("never connected nor gave up");
    connected.map(|(core, supervising)| {
        supervising.abort();
        core
    })
}

/// The client's first connection, its preamble answered with `answer`
/// (`YORI` and its bytes), then held open until the client goes.
async fn preamble_answered(listener: &UnixListener, answer: &[u8]) {
    let (stream, _) = listener.accept().await.unwrap();
    let (mut r, mut w) = stream.into_split();
    r.read_exact(&mut [0; PREAMBLE_BYTES]).await.unwrap();
    w.write_all(answer).await.unwrap();
    let _ = r.read_to_end(&mut Vec::new()).await;
}

#[tokio::test]
async fn an_answer_to_the_preamble_that_cant_be_read_is_no_daemon_and_never_reached_again() {
    let (home, listener) = scratch_home();
    // A major this client never offered.
    let serving = tokio::spawn(async move { preamble_answered(&listener, b"YORI\x07").await });
    let Err(Error::NoDaemon(why)) = connect(&home).await.map(|_| ()) else { panic!("connected") };
    assert_eq!(
        why,
        "its answer on which protocol major to speak couldn't be read: the daemon chose major 7, which this client didn't offer"
    );
    serving.abort();
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn a_refusal_at_the_preamble_is_no_daemon_in_its_words_and_never_reached_again() {
    let (home, listener) = scratch_home();
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut r, mut w) = stream.into_split();
        let refused = Answer::Refused("this daemon speaks majors 2 to 3: update this client".into());
        in_major_one::answer(&mut r, &mut w, &refused).await.expect("answered");
        let _ = r.read_to_end(&mut Vec::new()).await;
    });
    let Err(Error::NoDaemon(why)) = connect(&home).await.map(|_| ()) else { panic!("connected") };
    assert_eq!(why, "it refused this client: this daemon speaks majors 2 to 3: update this client");
    serving.abort();
    let _ = std::fs::remove_dir_all(&home);
}

/// A daemon of 0.1.1 going away as a later one takes its socket over: its
/// preamble unanswered, then a daemon of `release` met in legacy on the
/// next connection. A later release is reached a third time in major 1;
/// 0.1.1 is kept.
async fn met_in_legacy_mid_handover(release: &'static str) -> Option<Major> {
    let (home, listener) = scratch_home();
    let serving = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        first.read_exact(&mut [0; PREAMBLE_BYTES]).await.unwrap();
        drop(first);
        let (second, _) = listener.accept().await.unwrap();
        let in_legacy = tokio::spawn(served_in_legacy(second, release));
        let (third, _) = listener.accept().await.unwrap();
        let mut greeted = in_major_one::greeted(third).await.expect("greeted");
        let Some((0, ClientMsg::Subscribe { id, .. })) = in_major_one::recv(&mut greeted.rd).await else {
            panic!("no subscription")
        };
        let snapshot = ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None };
        in_major_one::send(&mut greeted.wr, 0, &snapshot).await.expect("answered");
        (in_legacy, greeted)
    });
    let core = connect(&home).await.expect("connected");
    let major = core.major();
    serving.abort();
    let _ = std::fs::remove_dir_all(&home);
    major
}

/// Serve `stream` in legacy as a daemon of `release` whose client is an
/// Owner: welcomed, subscribed, its status told; until the client goes.
async fn served_in_legacy(stream: tokio::net::UnixStream, release: &str) {
    let (r, w) = stream.into_split();
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    proto::recv_hello(&mut rd).await.unwrap().expect("a hello");
    let capabilities = proto::legacy::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let welcome = Welcome { client_id: 1, role: Role::Owner, capabilities };
    proto::send_greeting(&mut wr, &Greeting::Welcome(welcome)).await.unwrap();
    while let Ok(Some(frame)) = proto::recv_frame(&mut rd).await {
        let answer = match proto::decode_on::<ClientMsg>(&frame).unwrap() {
            (_, ClientMsg::Credit { .. }) => continue,
            (0, ClientMsg::Subscribe { id, .. }) => {
                ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None }
            }
            (0, ClientMsg::Status { id }) => status(id, release),
            other => panic!("not asked of a daemon met in legacy: {other:?}"),
        };
        let frame = proto::encode_on(0, &answer).unwrap();
        proto::send_frame(&mut wr, frame.into()).await.unwrap();
    }
}

/// The status of a daemon of `release` with nothing running, answering `id`.
fn status(id: u64, release: &str) -> ServerMsg {
    let status = proto::DaemonStatus {
        build: proto::Build { release: release.into(), build: "played".into(), made: proto::Made::Unsaid },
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

#[tokio::test]
async fn a_daemon_met_in_legacy_whose_release_answers_the_preamble_is_settled_again_in_major_one() {
    assert_eq!(met_in_legacy_mid_handover("0.1.2").await, Some(Major::One));
}

#[tokio::test]
async fn a_daemon_of_0_1_1_met_in_legacy_is_kept_in_legacy() {
    assert_eq!(met_in_legacy_mid_handover("0.1.1").await, Some(Major::Legacy));
}
