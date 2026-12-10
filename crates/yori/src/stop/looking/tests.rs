//! Looking at a home whose daemon goes away while it is looked at.

use super::*;
use std::path::PathBuf;

/// A scratch home, as `yori stop` names it.
fn scratch_home() -> Home {
    let mut template = *b"/tmp/yori-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let dir = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
    Home::at(&dir).unwrap()
}

/// A daemon stopping as `yori stop` connects: it stops listening with the
/// connection still waiting to be taken, then lets go of its lock. The
/// connection is reset before `connect` has returned it, which is the
/// daemon gone, so the look finds nothing listening and the next finds
/// none running.
///
/// Deterministic on a runtime of one thread: connecting waits once for
/// the socket to be writable, after the kernel has queued the connection,
/// and `join!` drops the listener in that wait.
#[tokio::test]
async fn a_daemon_that_stops_listening_as_it_is_connected_to_has_stopped() {
    let home = scratch_home();
    let lock = yori_daemon::lock::DaemonLock::try_take(&home.dir).unwrap().expect("the lock was free");
    let listener = std::os::unix::net::UnixListener::bind(&home.socket).unwrap();
    let stopping = async {
        drop(listener);
        drop(lock);
    };
    let (found, ()) = tokio::join!(find(&home, Instant::now() + Duration::from_secs(5)), stopping);
    match found.unwrap() {
        Finding::Done(Outcome::NotRunning) => {}
        Finding::Done(other) => panic!("found {other:?}"),
        Finding::Found(found) => panic!("found pid {}", found.pid),
    }
    std::fs::remove_dir_all(&home.dir).unwrap();
}
