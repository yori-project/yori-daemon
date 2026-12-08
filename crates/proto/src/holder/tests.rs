//! The holder protocol's messages, frames and versions, as the docs promise them.

use super::*;
use crate::{recv, send};
use tokio::io::AsyncWriteExt as _;

#[tokio::test]
async fn every_message_round_trips() {
    let (a, b) = tokio::io::duplex(1 << 20);
    let mut w = writer(a);
    let mut r = reader(b);
    let hello = Hello::new("0.1.0", "0123456789ab");
    send(&mut w, &hello).await.unwrap();
    assert_eq!(recv::<_, Hello>(&mut r).await.unwrap(), Some(hello));

    let to = [
        ToHolder::Spawn {
            id: 1,
            name: "demo".into(),
            command: "cat".into(),
            argv: Some(vec!["cat".into()]),
            cwd: Some("/tmp".into()),
            env: vec![("A".into(), "b".into())],
            cols: 80,
            rows: 24,
        },
        ToHolder::Input { id: 1, bytes: b"hi\r".to_vec() },
        ToHolder::Resize { id: 1, cols: 100, rows: 30 },
        ToHolder::Kill { id: 1 },
        ToHolder::Watch { id: 1, from: 5 },
        ToHolder::Forget { id: 1 },
        ToHolder::Retire,
        ToHolder::Nudge { id: 1 },
        ToHolder::Release { id: 1 },
        ToHolder::Exec {
            id: 2,
            argv: vec!["make".into(), "test".into()],
            cwd: Some("/src".into()),
            env: vec![("YORI_TERMINAL_TOKEN".into(), "00".into())],
            stdin: true,
        },
        ToHolder::EndInput { id: 2 },
    ];
    for m in &to {
        send(&mut w, m).await.unwrap();
        assert_eq!(recv::<_, ToHolder>(&mut r).await.unwrap().as_ref(), Some(m));
    }
    let held = Held {
        id: 1,
        name: "demo".into(),
        command: "cat".into(),
        pid: 7,
        cols: 80,
        rows: 24,
        start: 3,
        end: 9,
        exited: Some(None),
    };
    let from = [
        FromHolder::Terminals(vec![held]),
        FromHolder::Spawned { id: 1, pid: 7 },
        FromHolder::Started(Started {
            id: 1,
            pid: 7,
            started: Some(42),
            cgroup: Some("/sys/fs/cgroup/x/terminal-1-ab".into()),
        }),
        FromHolder::SpawnFailed { id: 2, reason: "no such program".into() },
        FromHolder::Output { id: 1, at: 3, bytes: b"abc".to_vec() },
        FromHolder::Exited { id: 1, code: Some(0) },
        FromHolder::Busy,
        FromHolder::Limits(Limits {
            cap: ProcessCap::Cgroup { max: 4096 },
            terminals: vec![
                TerminalLimits { id: 1, cap: ProcessCap::Cgroup { max: 4096 }, hit: true },
                TerminalLimits { id: 2, cap: ProcessCap::Rlimit { max: 4096, why: "no cgroup".into() }, hit: false },
                TerminalLimits { id: 3, cap: ProcessCap::None { why: "no rlimit".into() }, hit: false },
            ],
        }),
        FromHolder::ExecOutput { id: 2, stderr: true, bytes: b"warning".to_vec() },
        FromHolder::ExecEnded { id: 2, code: None, signal: Some(15), stdout_cut: true, stderr_cut: false },
        FromHolder::Wrote { id: 1, bytes: 65536 },
        FromHolder::Program {
            id: 1,
            program: Some(crate::Program { name: "node".into(), script: Some("agent".into()) }),
        },
        FromHolder::Program { id: 1, program: None },
        FromHolder::Folder { id: 1, folder: Some("/home/me/src/api".into()) },
        FromHolder::Folder { id: 1, folder: None },
        FromHolder::StartedIn {
            started: Started { id: 3, pid: 8, started: Some(43), cgroup: None },
            folder: Some("/home/me".into()),
        },
        FromHolder::StartedIn { started: Started { id: 4, pid: 9, started: None, cgroup: None }, folder: None },
        FromHolder::StartedFolders(vec![
            StartedFolder { id: 3, folder: Some("/home/me".into()) },
            StartedFolder { id: 4, folder: None },
        ]),
    ];
    for m in &from {
        send(&mut w, m).await.unwrap();
        assert_eq!(recv::<_, FromHolder>(&mut r).await.unwrap().as_ref(), Some(m));
    }
}

#[tokio::test]
async fn an_oversized_frame_is_refused() {
    let (mut a, b) = tokio::io::duplex(1 << 16);
    let mut r = reader(b);
    // Only the length is sent: it alone must be enough to refuse.
    a.write_all(&u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes()).await.unwrap();
    assert!(recv::<_, FromHolder>(&mut r).await.is_err());
}

#[tokio::test]
async fn garbage_is_an_error_not_a_panic() {
    let (mut a, b) = tokio::io::duplex(1 << 16);
    let mut r = reader(b);
    a.write_all(&[0, 0, 0, 3, 0xff, 0xff, 0xff]).await.unwrap();
    assert!(recv::<_, FromHolder>(&mut r).await.is_err());
}

#[test]
fn the_hello_keeps_its_shape() {
    // Frozen forever: generation, revision, version, build, pid, instance.
    let hello = Hello { generation: 1, revision: 2, version: "v".into(), build: "b".into(), pid: 3, instance: 4 };
    assert_eq!(postcard::to_stdvec(&hello).unwrap(), [1, 2, 1, b'v', 1, b'b', 3, 4]);
}
