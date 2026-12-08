//! Saying hello to a daemon of any restartable version, and what a restart says.

use super::*;
use std::path::PathBuf;
use yori_proto::{Greeting, HolderInfo, Role, Welcome};

/// A stand-in daemon on a socket in a scratch folder that speaks only
/// `speaks`: it refuses any other hello as a daemon does, saying which
/// it speaks. Returns where it listens and, once it has been said hello
/// to `hellos` times, the versions it was said hello in.
fn daemon_speaking(speaks: u32, hellos: usize) -> (PathBuf, tokio::task::JoinHandle<Vec<u32>>, PathBuf) {
    let mut template = *b"/tmp/yori-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let dir = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
    let socket = dir.join("daemon.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let task = tokio::spawn(async move {
        let mut said = Vec::new();
        for _ in 0..hellos {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
            let hello = proto::recv_hello(&mut rd).await.unwrap().unwrap();
            said.push(hello.version);
            let greeting = if hello.version == speaks {
                Greeting::Welcome(Welcome { client_id: 1, role: Role::Owner, capabilities: vec!["in-place".into()] })
            } else {
                Greeting::Refused(format!(
                    "protocol {} is not supported (this daemon speaks {speaks}); run `yori restart` with the new build",
                    hello.version
                ))
            };
            proto::send_greeting(&mut wr, &greeting).await.unwrap();
        }
        said
    });
    (socket, task, dir)
}

#[tokio::test]
async fn a_daemon_of_any_restartable_version_is_said_hello_to_in_the_one_it_speaks() {
    // Every one from the oldest up to the one before this build's (8,
    // the last M4 build's, 9 to 32, the number no version has, 33, 34,
    // 35, 36, a number no version has either, 37, and
    // 38): each asked in its own version, on a second
    // connection (an in-place restart that failed leaves the older
    // build answering).
    let restartable: Vec<u32> = (proto::OLDEST_RESTARTABLE..proto::PROTOCOL_VERSION).collect();
    assert_eq!(
        restartable,
        [
            8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34,
            35, 36, 37, 38
        ],
        "this build moves a version 8 to 38 daemon"
    );
    for speaks in restartable {
        let (socket, said, dir) = daemon_speaking(speaks, 2);
        let first = UnixStream::connect(&socket).await.unwrap();
        let reconnect = async || Ok(UnixStream::connect(&socket).await?);
        hello_restartable(first, reconnect).await.unwrap();
        assert_eq!(said.await.unwrap(), [proto::PROTOCOL_VERSION, speaks]);
        std::fs::remove_dir_all(dir).unwrap();
    }
    // One older than that is left to the bridge: refused, saying which
    // it speaks, and never asked again here.
    let older = proto::OLDEST_RESTARTABLE - 1;
    let (socket, said, dir) = daemon_speaking(older, 1);
    let first = UnixStream::connect(&socket).await.unwrap();
    let reconnect = async || -> Result<UnixStream> { bail!("asked again") };
    let Err(refused) = hello_restartable(first, reconnect).await else { panic!("let in") };
    assert_eq!(crate::speaks(&refused), Some(older));
    assert_eq!(said.await.unwrap(), [proto::PROTOCOL_VERSION]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_summary_says_what_happened() {
    let build = yori_daemon::version::info("bbbbbbbbbbbb");
    let holder = |b: &str, current: bool| HolderInfo {
        build: b.into(),
        version: "0.1.0".into(),
        generation: 1,
        revision: 1,
        pid: Some(1),
        terminals: 1,
        current,
        problem: None,
    };
    let terminal = |n: &str| yori_proto::TerminalStatus {
        name: n.into(),
        holder: "a".into(),
        approximate: None,
        unreachable: false,
    };
    let s = DaemonStatus {
        build,
        pid: 1,
        holders: vec![holder("aaaaaaaaaaaa", false)],
        terminals: (0..7).map(|i| terminal(&i.to_string())).collect(),
        lost: vec![],
        ended: vec![],
    };
    assert_eq!(
        summary(&s, false),
        format!(
            "restarted onto {} (build bbbbbbbbbbbb); 7 terminals kept; 1 old holder draining",
            yori_daemon::version::current()
        )
    );
    assert_eq!(
        summary(&s, true),
        format!(
            "restarted onto {} (build bbbbbbbbbbbb) in place (pid 1); 7 terminals kept; 1 old holder draining",
            yori_daemon::version::current()
        )
    );
    let quit = yori_proto::EndedTerminal { name: "quitter".into(), code: Some(7) };
    let s = DaemonStatus { ended: vec![quit], terminals: vec![], holders: vec![], ..s };
    assert_eq!(
        summary(&s, false),
        format!(
            "restarted onto {} (build bbbbbbbbbbbb); 0 terminals kept; ended meanwhile: quitter (exit code 7)",
            yori_daemon::version::current()
        )
    );
}
