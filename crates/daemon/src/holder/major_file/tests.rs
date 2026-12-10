//! The major file: written private before the socket is bound, and removed
//! only with the holder it belongs to.

use super::*;
use crate::worktrees::scratch::Scratch;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn a_holder_says_its_major_privately_before_it_listens() {
    let home = Scratch::new();
    let socket = home.path().join("4242.sock");
    let _listener = listen(&socket).unwrap();
    assert_eq!(std::fs::read_to_string(major_file(&socket)).unwrap(), "1\n");
    assert_eq!((mode(&major_file(&socket)), mode(&socket)), (0o600, 0o600));
    assert_eq!(read_major(&socket).await.unwrap(), Some(1));

    // Written first: a socket that can't be bound still finds it there.
    let taken = home.folder("4343.sock");
    assert!(listen(&taken).is_err());
    assert_eq!(std::fs::read_to_string(major_file(&taken)).unwrap(), "1\n");
}

/// A dead holder's socket in `home`, and a major file beside it written
/// `after` the socket was (before it, if negative).
fn dead_socket_with_major(home: &Scratch, after: i64) -> PathBuf {
    let socket = home.path().join("4444.sock");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    let socket_made = modified(&socket).unwrap();
    let made = match after >= 0 {
        true => socket_made + Duration::from_secs(after.unsigned_abs()),
        false => socket_made - Duration::from_secs(after.unsigned_abs()),
    };
    let file = std::fs::File::create(major_file(&socket)).unwrap();
    file.set_modified(made).unwrap();
    socket
}

#[test]
fn a_dead_holders_major_file_goes_with_its_socket_and_a_newer_one_stays() {
    for (after, stays) in [(-1, false), (0, false), (1, true)] {
        let home = Scratch::new();
        let socket = dead_socket_with_major(&home, after);
        remove_dead(&socket);
        assert!(!socket.exists(), "{after}");
        assert_eq!(major_file(&socket).exists(), stays, "written {after} s after the socket");
    }
}

#[tokio::test]
async fn a_major_file_with_no_socket_beside_it_is_a_stray() {
    let home = Scratch::new();
    let listened = home.path().join("1.sock");
    let _listener = listen(&listened).unwrap();
    let stray = home.path().join("2.major");
    std::fs::write(&stray, "1\n").unwrap();
    let entries: Vec<PathBuf> = std::fs::read_dir(home.path()).unwrap().map(|e| e.unwrap().path()).collect();
    remove_strays(&entries);
    assert!(!stray.exists());
    assert!(major_file(&listened).exists());
}
