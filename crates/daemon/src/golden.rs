//! The files a 0.1.1 daemon keeps in its home, held to golden bytes
//! (`golden/0.1.1/<kind>/`), in three kinds of test:
//!
//! - **writing** (`release_*`): each kind written by this build's own
//!   writer, which is still 0.1.1's, from fixed samples into a scratch
//!   home, and compared with its golden files (with `YORI_GOLDEN=write`,
//!   written as them). Once a writer stops being 0.1.1's, its test goes.
//! - **reading** (`reads_*_until_legacy_goes`): this build's own reader
//!   reads each golden file to its sample. These stay while a daemon still
//!   reads 0.1.1's files.
//! - **kept as they are** (`as_is_*`): a kind whose format never changes,
//!   written and read back alike, for good.
//!
//! The history files, the chat relay's files, the state files (the
//! restart file, the terminals' records, the sessions and the last screens)
//! and the structure file are held beside their writers, which only their
//! own modules reach (`history`'s, `chat_relay`'s, `state`'s and
//! `structure`'s tests); every other kind is here.

use crate::update::{Ended, Record};
use crate::worktrees::scratch::Scratch;
use std::path::Path;
use yori_golden::GoldenFolder;
use yori_proto::keeping::{OrUnknown, OtherKeys};

/// The golden files of the 0.1.1 release.
pub(crate) fn folder() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

/// The file at `path` holds the golden file `name`'s bytes (or, with
/// `YORI_GOLDEN=write`, is written as it).
pub(crate) fn holds(path: &Path, name: &str) {
    let written = std::fs::read(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    folder().check(name, &written);
}

/// Put the golden file `name` at `path`, as 0.1.1 left it there.
pub(crate) fn put(name: &str, path: &Path) {
    std::fs::write(path, folder().read(name)).unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
}

/// A scratch home with its `state/`, as a daemon makes it when it starts.
fn home() -> Scratch {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    home
}

/// One `update.json` for each way an update ends, by its name: written,
/// with nothing a later release kept, as 0.1.1 wrote it, and read back
/// from its golden file. What this release keeps of a later one's is held
/// beside the record's reader (`update`'s tests).
#[test]
fn as_is_update_json() {
    let other = OtherKeys::default;
    let ends = [
        ("Updated", Ended::Updated { version: "s1".into(), other: other() }),
        ("Failed", Ended::Failed { why: "s1".into(), other: other() }),
    ];
    for (name, end) in ends {
        let file = format!("update/{name}.json");
        let record = Record {
            asked: Some("s1".into()),
            started: u64::MAX - 2,
            pid: u32::MAX - 3,
            ended: Some(OrUnknown::Known(end)),
            other: other(),
        };
        let home = home();
        crate::update::write(home.path(), &record).unwrap();
        holds(&home.path().join(crate::update::RECORD), &file);
        let home = self::home();
        put(&file, &home.path().join(crate::update::RECORD));
        assert_eq!(crate::update::read(home.path()), Some(record), "{name}: read otherwise");
    }
}

/// The pid `daemon.lock`'s golden file names: the file a daemon writes
/// names its own, which no test can fix.
const GOLDEN_PID: u32 = 4242;

/// `daemon.lock` as a daemon writes it, its pid aside, and read: whoever
/// holds the lock is the pid it names.
#[test]
fn as_is_daemon_lock() {
    let home = home();
    let lock = crate::lock::DaemonLock::try_take(home.path()).unwrap().expect("nobody else holds it");
    let written = std::fs::read_to_string(crate::lock::path(home.path())).unwrap();
    let as_golden = written.replacen(&std::process::id().to_string(), &GOLDEN_PID.to_string(), 1);
    folder().check("daemon-lock/daemon.lock", as_golden.as_bytes());
    put("daemon-lock/daemon.lock", &crate::lock::path(home.path()));
    assert_eq!(crate::lock::holder(home.path()), Some(GOLDEN_PID), "the lock read otherwise");
    drop(lock);
}
