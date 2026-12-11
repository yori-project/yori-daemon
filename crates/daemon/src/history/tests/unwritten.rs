//! A history whose whole write fails: nothing is appended to its file as
//! it is (it may still be in a legacy format), and the next entry writes
//! it whole once it can be written.

use super::*;
use crate::golden::put;
use std::os::unix::fs::PermissionsExt as _;

/// The format-2 history 0.1.1 wrote, of session 7.
const FORMAT_2: &str = "history/format-2/0000000000000007.log";

/// When the 0.1.1 history's entries happened, so the session it ended
/// hasn't expired.
const AT: u64 = 1_765_000_000_000;

/// A folder nothing can be made in nor renamed into, writable again when
/// this goes.
struct Unwritable(PathBuf);

impl Unwritable {
    fn new(folder: &Path) -> Unwritable {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        Unwritable(folder.to_path_buf())
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// Someone this history has never had in it.
fn newcomer(n: u8) -> Person {
    Person { name: format!("newcomer {n}"), fingerprint: Some(Fingerprint([n; 8])), you: false, this_device: false }
}

#[tokio::test]
async fn a_legacy_history_that_cant_be_written_again_as_the_daemon_starts_is_never_appended_to() {
    let home = Scratch::new();
    let folder = dir(&home.0);
    std::fs::create_dir_all(&folder).unwrap();
    let path = file(&folder, 7);
    put(FORMAT_2, &path);
    let legacy = std::fs::read(&path).unwrap();
    let kept = read_file(&path).unwrap().entries.len();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(AT).0);
    let unwritable = Unwritable::new(&folder);
    h.load();
    assert_eq!(std::fs::read(&path).unwrap(), legacy, "it couldn't be written again");
    h.people(7, "api", vec![(newcomer(9), Role::Editor)]);
    written(&h).await;
    assert_eq!(std::fs::read(&path).unwrap(), legacy, "nothing appended to it in another format");
    drop(unwritable);
    h.people(7, "api", vec![(newcomer(9), Role::Editor), (newcomer(10), Role::Editor)]);
    written(&h).await;
    let read = read_file(&path).unwrap();
    assert!(!read.older, "written whole in format {FORMAT}");
    let joined: Vec<String> = read.entries[kept..]
        .iter()
        .filter_map(|e| match &e.understood()?.what {
            Happened::Joined { who, .. } => Some(who.name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(joined, ["newcomer 9", "newcomer 10"], "every entry it had and both new ones");
}

#[tokio::test]
async fn after_a_whole_write_fails_nothing_is_appended_to_the_file_until_one_succeeds() {
    let home = Scratch::new();
    let folder = dir(&home.0);
    std::fs::create_dir_all(&folder).unwrap();
    let path = file(&folder, 7);
    std::fs::write(&path, b"as it was").unwrap();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(10).0);
    let unwritable = Unwritable::new(&folder);
    h.send(Op::Whole { id: 7, bytes: b"whole".to_vec() });
    h.send(Op::Append { id: 7, bytes: b", then more".to_vec() });
    written(&h).await;
    assert_eq!(std::fs::read(&path).unwrap(), b"as it was", "the entry waits for the next whole write");
    drop(unwritable);
    h.send(Op::Whole { id: 7, bytes: b"whole".to_vec() });
    h.send(Op::Append { id: 7, bytes: b", then more".to_vec() });
    written(&h).await;
    assert_eq!(std::fs::read(&path).unwrap(), b"whole, then more");
}
