//! Exec and files through the client in major 1: a command run with its
//! input, output and exit, a file read and a folder listed, each as the
//! same daemon answers a legacy client.

use super::in_major_one;
use crate::support::{Machine, within};
use bytes::Bytes;
use yori_client::Exec;
use yori_client::files::EntryKind;

#[tokio::test]
async fn an_owner_in_major_one_runs_a_command_with_its_input_and_sees_its_output_and_exit() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let exec = Exec {
        argv: vec!["sh".into(), "-c".into(), "cat; printf ' and err' >&2; exit 4".into()],
        cwd: None,
        env: Vec::new(),
        stdin: Some(Bytes::from_static(b"in")),
        timeout: None,
    };
    let ran = within("running a command", one.exec(exec)).await.expect("ran");
    assert_eq!((ran.stdout.as_ref(), ran.stderr.as_ref()), (&b"in"[..], &b" and err"[..]));
    assert_eq!((ran.code, ran.signal, ran.timed_out), (Some(4), None, false));
}

#[tokio::test]
async fn an_owner_in_major_one_reads_a_file_and_lists_its_folder_as_in_legacy() {
    let m = Machine::new();
    let folder = m.home.join("notes");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("todo"), "milk\n").unwrap();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;

    let read = within("reading in major 1", one.read_file(folder.join("todo"))).await.expect("read");
    assert_eq!((read.bytes.as_ref(), read.size, read.cut), (&b"milk\n"[..], 5, false));
    let in_legacy = within("reading in legacy", legacy.read_file(folder.join("todo"))).await.expect("read");
    assert_eq!(read.stamp, in_legacy.stamp, "the same file, to the nanosecond");

    let listed = within("listing in major 1", one.list_folder(&folder)).await.expect("listed");
    let [entry] = &listed.entries[..] else { panic!("{listed:?}") };
    assert_eq!((entry.name.as_str(), entry.kind, entry.size, entry.link), ("todo", EntryKind::File, 5, false));
    let in_legacy = within("listing in legacy", legacy.list_folder(&folder)).await.expect("listed");
    assert_eq!(listed.entries, in_legacy.entries);
}
