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
    let me = build_info("0.1.2+d4e5f6a", 1, 9, 15);
    let build = yori_proto::Build { release: "0.1.2".into(), build: me.build.clone() };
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
        left_alone: vec![],
        set_aside: vec![],
    };
    assert_eq!(
        summary(&me, &s, false),
        "restarted onto 0.1.2+d4e5f6a (build aaaaaaaaaaaa); 7 terminals kept; 1 old holder draining"
    );
    assert_eq!(
        summary(&me, &s, true),
        "restarted onto 0.1.2+d4e5f6a (build aaaaaaaaaaaa) in place (pid 1); 7 terminals kept; 1 old holder draining"
    );
    let quit = yori_proto::EndedTerminal { name: "quitter".into(), code: Some(7) };
    let s = DaemonStatus { ended: vec![quit], terminals: vec![], holders: vec![], ..s };
    assert_eq!(
        summary(&me, &s, false),
        "restarted onto 0.1.2+d4e5f6a (build aaaaaaaaaaaa); 0 terminals kept; ended meanwhile: quitter (exit code 7)"
    );
}

/// `yori holders`, whose first line `yori connect` reads from another
/// machine's `yori`: its daemon line and holder lines for each sample
/// status, a blank line after each.
#[test]
fn release_prints_its_holders() {
    let mut lines = Vec::new();
    for status in yori_golden::samples::<DaemonStatus>() {
        // And again with every holder answering, as sampled, then each
        // current or draining the other way.
        let mut answering = status.clone();
        answering.holders.iter_mut().for_each(|holder| holder.problem = None);
        let mut turned = answering.clone();
        turned.holders.iter_mut().for_each(|holder| holder.current = !holder.current);
        for status in [status, answering, turned] {
            lines.extend(holders::holders_lines(&status));
            lines.push(String::new());
        }
    }
    crate::golden::folder().check("cli/holders.txt", &crate::golden::text(lines));
}

/// `yori restart --check`'s exit codes and words, each line `exit <code>:`
/// then what it says: it can hand over (to stdout); the running daemon
/// is too old to (to stderr); and it refuses, for each reason a daemon
/// refuses (to stderr).
#[test]
fn release_says_whether_it_can_restart() {
    let running = build_info("0.1.1+a1b2c3d", 1, 9, 15);
    let me = build_info("0.1.2+d4e5f6a", 1, 9, 15);
    let said = yori_proto::Build { release: "0.1.1".into(), build: running.build.clone() };
    let mut lines = [2, 1].map(|terminals| format!("exit 0: {}", can_hand_over(&said, terminals, &me))).to_vec();
    let before_holders = anyhow::anyhow!("protocol 11 is not supported (this daemon speaks 1)");
    lines.push(format!("exit {TOO_OLD_TO_HAND_OVER}: {}", too_old_to_hand_over(&before_holders, &me.to_string())));
    let refused = [
        build_info("0.1.0+0a1b2c3", 1, 9, 15),
        build_info("0.1.2+d4e5f6a", 2, 9, 15),
        build_info("0.1.2+d4e5f6a", 1, 8, 15),
        build_info("0.1.2+d4e5f6a", 1, 9, 14),
    ];
    for successor in refused {
        let why = yori_daemon::version::refused(&running, &successor).expect("refused");
        lines.push(format!("exit {}: {}", crate::FAILED, crate::failed_saying(&anyhow::anyhow!(why))));
    }
    crate::golden::folder().check("cli/restart-check.txt", &crate::golden::text(lines));
}

fn build_info(version: &str, generation: u32, holder_revision: u32, state_format: u32) -> BuildInfo {
    BuildInfo { version: version.into(), build: "aaaaaaaaaaaa".into(), generation, holder_revision, state_format }
}
