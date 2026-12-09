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
//! The history files and the chat relay's files are held beside their
//! writers, which only their own modules reach (`history`'s and
//! `chat_relay`'s tests); every other kind is here.

use crate::worktrees::scratch::Scratch;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use yori_golden::{GoldenFolder, sample, samples, samples_of_variant, variant_names};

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

#[test]
fn release_writes_restart_state() {
    release_writes(&restart());
}

#[test]
fn reads_restart_state_until_legacy_goes() {
    reads_until_legacy_goes(&restart());
}

#[test]
fn release_writes_terminals_state() {
    release_writes(&terminals());
}

#[test]
fn reads_terminals_state_until_legacy_goes() {
    reads_until_legacy_goes(&terminals());
}

#[test]
fn release_writes_sessions_state() {
    release_writes(&sessions());
}

#[test]
fn reads_sessions_state_until_legacy_goes() {
    reads_until_legacy_goes(&sessions());
}

#[test]
fn release_writes_structure_state() {
    release_writes(&structure());
}

#[test]
fn reads_structure_state_until_legacy_goes() {
    reads_until_legacy_goes(&structure());
}

/// The exited terminal whose last screen is kept, and the screen.
const SCREEN_TERMINAL: u64 = 7;
const REDRAW: &[u8] = b"\x1b[H\x1b[2Jcargo test\r\n\x1b[32mok\x1b[0m";

#[test]
fn release_writes_a_screen() {
    let home = home();
    crate::state::save_screen(home.path(), SCREEN_TERMINAL, REDRAW).unwrap();
    holds(&screen_file(home.path()), &format!("screen/{SCREEN_TERMINAL:016x}.screen"));
}

#[test]
fn reads_a_screen_until_legacy_goes() {
    let home = home();
    std::fs::create_dir_all(crate::state::screens_dir(home.path())).unwrap();
    put(&format!("screen/{SCREEN_TERMINAL:016x}.screen"), &screen_file(home.path()));
    assert_eq!(crate::state::load_screen(home.path(), SCREEN_TERMINAL).as_deref(), Some(REDRAW), "read otherwise");
}

fn screen_file(home: &Path) -> PathBuf {
    crate::state::screens_dir(home).join(format!("{SCREEN_TERMINAL:016x}.screen"))
}

/// One `update.json` for each way an update ends, by its name: written,
/// and read back from its golden file.
#[test]
fn as_is_update_json() {
    for (number, name) in variant_names::<yori_proto::UpdateEnd>().iter().enumerate() {
        let file = format!("update/{name}.json");
        let mut record: crate::update::Record = sample();
        record.ended = Some(samples_of_variant(number).swap_remove(0));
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

/// One kind of state file: its golden files' folder, where a daemon
/// keeps it, and this build's writer and reader of it.
struct Kind<T> {
    name: &'static str,
    path: fn(&Path) -> PathBuf,
    save: fn(&Path, &T) -> anyhow::Result<()>,
    load: fn(&Path) -> T,
}

impl<T> Kind<T> {
    /// The golden file of the `number`th sample.
    fn file(&self, number: usize) -> String {
        format!("{0}/{0}-{number}.state", self.name)
    }
}

/// Each of the kind's samples written by this build into a home of its
/// own, as its golden file.
fn release_writes<T: DeserializeOwned>(kind: &Kind<T>) {
    for (number, sample) in (1..).zip(samples::<T>()) {
        let home = home();
        (kind.save)(home.path(), &sample).unwrap();
        holds(&(kind.path)(home.path()), &kind.file(number));
    }
}

/// Each of the kind's golden files, put in a home of its own, read by
/// this build to its sample; and no golden file without one.
fn reads_until_legacy_goes<T: DeserializeOwned + PartialEq + Debug>(kind: &Kind<T>) {
    let samples = samples::<T>();
    for (number, sample) in (1..).zip(&samples) {
        let home = home();
        put(&kind.file(number), &(kind.path)(home.path()));
        assert_eq!(&(kind.load)(home.path()), sample, "{}: read otherwise", kind.file(number));
    }
    assert_eq!(folder().names(kind.name).len(), samples.len(), "{}: golden files without a sample", kind.name);
}

fn restart() -> Kind<crate::state::Restart> {
    let load = |home: &Path| match crate::state::load_restart(home).unwrap() {
        crate::state::Loaded::Restart(read) => read,
        other => panic!("read as {other:?}"),
    };
    Kind { name: "restart", path: crate::state::restart_file, save: crate::state::save_restart, load }
}

fn terminals() -> Kind<crate::state::Terminals> {
    let load = |home: &Path| {
        let (read, moved) = crate::state::load_terminals(home).unwrap().expect("its own format");
        assert!(moved.is_empty(), "sessions moved out of it");
        read
    };
    Kind { name: "terminals", path: crate::state::terminals_file, save: crate::state::save_terminals, load }
}

fn sessions() -> Kind<crate::state::SessionsFile> {
    let load = |home: &Path| crate::state::load_sessions(home).unwrap().expect("its own format");
    Kind { name: "sessions", path: crate::state::sessions_file, save: crate::state::save_sessions, load }
}

fn structure() -> Kind<crate::structure::File> {
    let load = |home: &Path| match crate::structure::load(home).unwrap() {
        crate::structure::Loaded::Read(read) => read,
        other => panic!("read as {other:?}"),
    };
    Kind { name: "structure", path: crate::structure::file, save: crate::structure::save, load }
}
