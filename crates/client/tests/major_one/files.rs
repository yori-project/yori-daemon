//! Exec and files through the client in major 1: a command run with its
//! input, output and exit, a file read and a folder listed, each as the
//! same daemon answers a legacy client, and nothing at a path told as
//! `NotThere`, in the words legacy is told.

use super::in_major_one;
use crate::support::{Machine, within};
use bytes::Bytes;
use yori_client::files::EntryKind;
use yori_client::{Error, Exec};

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

/// Nothing at a path is `NotThere` with the path in major 1, and its words
/// are the ones a legacy client of the same daemon is told, as the
/// daemon's; something else at the path is the daemon's words in both.
#[tokio::test]
async fn nothing_at_a_path_is_not_there_in_major_one_in_the_words_legacy_is_told() {
    let m = Machine::new();
    let never = m.home.join("never");
    std::fs::write(m.home.join("file"), "x").unwrap();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;

    let listed = within("listing in major 1", one.list_folder(&never)).await;
    assert_eq!(listed, Err(Error::NotThere(never.clone())));
    let read = within("reading in major 1", one.read_file(&never)).await;
    assert_eq!(read, Err(Error::NotThere(never.clone())));
    let words = Error::NotThere(never.clone()).to_string();
    let in_legacy = within("listing in legacy", legacy.list_folder(&never)).await;
    assert_eq!(in_legacy, Err(Error::Refused(words.clone())));
    let in_legacy = within("reading in legacy", legacy.read_file(&never)).await;
    assert_eq!(in_legacy, Err(Error::Refused(words)));

    let a_file = within("a file listed in major 1", one.list_folder(m.home.join("file"))).await;
    assert!(matches!(&a_file, Err(Error::Refused(why)) if why.contains("isn't a folder")), "{a_file:?}");
}

#[tokio::test]
async fn an_owner_writes_a_file_with_stamp_check_and_flow_control() {
    let m = Machine::new();
    let path = m.home.join("note.txt");
    std::fs::write(&path, "first\n").unwrap();
    let one = in_major_one(&m, "alice").await;

    let initial = within("initial read", one.read_file(&path)).await.expect("read");
    // Multi-chunk write (> CHANNEL_CREDIT) to verify credit flow control.
    let large = "line of text\n".repeat(40_000);
    let written = within("write with matching stamp", one.write_file(&path, large.clone(), Some(initial.stamp)))
        .await
        .expect("written");
    assert_eq!(written.size, large.len() as u64);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), large);

    // Stale stamp is refused without modifying disk.
    let stale = within("write with stale stamp", one.write_file(&path, "nope", Some(initial.stamp))).await;
    assert!(matches!(&stale, Err(Error::Refused(why)) if why.contains("changed since it was read")), "{stale:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), large);

    // Empty write without stamp guard overwrites cleanly.
    let empty = within("overwrite empty", one.write_file(&path, Bytes::new(), None)).await.expect("empty");
    assert_eq!(empty.size, 0);
    assert_eq!(std::fs::read(&path).unwrap(), b"");
}
