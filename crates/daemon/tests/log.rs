//! Where a daemon and its in-process holders log: `Config::log`, stderr unless
//! set. The scenario harness sets it so an in-process machine's daemon logs to
//! `<home>/daemon.log`.

use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;
use yori_daemon::holder::Holder;
use yori_daemon::{Config, Daemon, Launch, Log, version};
use yori_proto as proto;
use yori_proto::holder::{self as hp, Hello};

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch dir `/tmp/yori-XXXXXX`, deleted on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A log that hands every message to the returned receiver.
fn captured() -> (Log, mpsc::UnboundedReceiver<String>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Log::to(move |m| drop(tx.send(m.to_string()))), rx)
}

async fn next(rx: &mut mpsc::UnboundedReceiver<String>) -> String {
    timeout(WAIT, rx.recv()).await.expect("nothing was logged").expect("the log went away")
}

#[tokio::test]
async fn a_daemon_logs_to_the_log_in_its_config() {
    let scratch = Scratch::new();
    let (log, mut logged) = captured();
    let mut config = Config::new(None, None, version::info("in-process"), Launch::InProcess);
    config.log = log;
    let daemon = Daemon::start(config).await.unwrap();
    let socket = scratch.0.join("daemon.sock");
    let listener = Daemon::bind_unix(&socket).unwrap();
    let serving = tokio::spawn(daemon.serve_unix(listener));

    // A legacy client of a version this build doesn't speak: refused, and
    // the daemon logs it.
    let (r, w) = tokio::net::UnixStream::connect(&socket).await.unwrap().into_split();
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    proto::send_hello(&mut wr, &proto::Hello { version: 999, name: "from-the-future".into() }).await.unwrap();
    let reply = timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap().unwrap();
    assert!(matches!(reply, Some(proto::Greeting::Refused(_))), "{reply:?}");
    let line = next(&mut logged).await;
    assert!(line.starts_with("yori: connection ended: this machine runs Yori"), "{line}");
    serving.abort();
}

#[tokio::test]
async fn a_holder_logs_to_the_log_it_was_given() {
    let scratch = Scratch::new();
    let (log, mut logged) = captured();
    let holder = Holder::with_log("0.1.0", "aaaaaaaaaaaa", log);
    let socket = scratch.0.join("holder.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let serving = tokio::spawn(holder.serve_unix(listener));

    // A daemon of another generation: told who the holder is, then hung up on.
    let (r, w) = tokio::net::UnixStream::connect(&socket).await.unwrap().into_split();
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    let theirs = Hello { generation: hp::GENERATION + 1, ..Hello::new("0.1.0", "aaaaaaaaaaaa") };
    proto::send(&mut wr, &theirs).await.unwrap();
    let mine: Option<Hello> = timeout(WAIT, proto::recv(&mut rd)).await.unwrap().unwrap();
    assert!(mine.is_some());
    let line = next(&mut logged).await;
    assert!(line.starts_with("yori holder: daemon connection ended: a generation"), "{line}");
    serving.abort();
}
