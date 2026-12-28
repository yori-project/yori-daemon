//! Files in `YORI_HOME/state/`: what a daemon saves for the next one on a
//! planned restart, and the running terminals' records. Written atomically (a temp file, fsync, rename, fsync
//! the directory), private (0600 in a 0700 directory), and starting with
//! their file major, so a release never misreads a file it can't read
//! ([`file`]'s rules).

mod file;
mod restart;
mod screens;
mod sessions;
mod setup;
mod terminals;

use anyhow::{Context as _, Result, bail};
pub use file::{FILE_MAJOR, Loaded};
pub use restart::{
    Carried, LoadedRestart, Restart, RestartKept, SavedBy, SavedForward, SavedImage, SavedScreen, consumed_restart,
    load_restart, restart_file, restart_on_disk, save_restart,
};
pub use screens::{
    MAX_SAVED_SCREEN, ScreenLeft, load_screen, prune_screens, remove_screen, save_screen, screens_dir,
    write_legacy_screens_again,
};
pub use sessions::{
    ExitedEntry, LoadedSessions, MAX_SESSIONS_WRITTEN, MAX_STRING, SessionRecord, SessionsFile, SessionsKept,
    TerminalEntry, capped, load_sessions, save_sessions, sessions_file, sessions_kind,
};
use std::io::Write as _;
use std::path::{Path, PathBuf};
pub use terminals::{
    EndedToken, InSession, LEGACY_MAJOR, LoadedTerminals, Seer, TerminalRecord, Terminals, TerminalsKept,
    load_terminals, save_terminals, terminals_file,
};

pub(crate) use restart::restart_kind;
pub(crate) use setup::{SetupKept, Steps, load_setup, save_setup};
pub(crate) use terminals::terminals_kind;

/// The state files' kinds as they lie on disk, for a hand-over's check.
pub(crate) fn file_kinds() -> [yori_proto::keeping::FileKind; 4] {
    [restart::restart_kind(), terminals::terminals_kind(), sessions::sessions_file_kind(), screens::screen_kind()]
}

/// Remove the temp files a write left in `dir` when its process stopped
/// before renaming them (`.<name>.<pid>.tmp`): those of processes that no
/// longer run, never this one's (its own writes may be in progress).
pub fn clean_temps(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.filter_map(|e| e.ok()) {
        if is_stale_temp(&e.file_name().to_string_lossy()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Whether `name` is a temp file a write left when its process stopped
/// before renaming it (`.<name>.<pid>.tmp`): one of a process that no
/// longer runs, never this one's (its own writes may be in progress).
pub fn is_stale_temp(name: &str) -> bool {
    let Some(pid) = temp_pid(name) else { return false };
    if pid == std::process::id() {
        return false;
    }
    // A pid no process can have isn't asked about (nor is an errno read
    // that no call just set): the file is left as it is.
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: kill with signal 0 only checks that the process exists.
    let alive =
        unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    !alive
}

/// The pid in a temp file's name, `.<name>.<pid>.tmp`.
fn temp_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('.')?.strip_suffix(".tmp")?;
    rest.rsplit('.').next()?.parse().ok()
}

/// A state file's number (its file major, or legacy's format) and the rest
/// of its bytes, or `None` if it doesn't exist; at most `max` bytes read.
fn read_state(path: &Path, max: u64) -> Result<Option<(u32, Vec<u8>)>> {
    match std::fs::metadata(path) {
        Ok(m) if m.len() > max => bail!("{} is {} bytes, more than the {max} a daemon reads", path.display(), m.len()),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    let mut bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if bytes.len() < 4 {
        bail!("{} is too short to have a number", path.display());
    }
    let rest = bytes.split_off(4);
    Ok(Some((u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]), rest)))
}

/// Make `home/state` (0700), as a daemon does when it starts. Never the
/// home itself.
pub fn make_dir(home: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = home.join("state");
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(e).with_context(|| format!("making {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// Move a state file that can't be read out of the way, beside it as
/// `<name>.corrupt-<seconds since 1970>`, so nothing written later replaces
/// what it held. Returns where it went.
pub fn set_aside(path: &Path) -> Result<PathBuf> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = path.file_name().context("a state file needs a name")?.to_string_lossy();
    let mut aside = path.with_file_name(format!("{name}.corrupt-{secs}"));
    let mut n = 1;
    while aside.exists() {
        aside = path.with_file_name(format!("{name}.corrupt-{secs}-{n}"));
        n += 1;
    }
    std::fs::rename(path, &aside).with_context(|| format!("moving {} aside", path.display()))?;
    Ok(aside)
}

/// Write `bytes` to `path` so that a reader sees the old file or the whole
/// new one, never part of it: a private temp file beside it, fsync, rename
/// over, fsync the directory. Only into a folder that is there: a daemon
/// makes `state/` once, when it starts ([`make_dir`]), and the files are
/// written in the background as things change, so one written after its
/// home was removed (a daemon outliving a test's scratch home) never makes
/// the folder, or the home, again.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let dir = path.parent().context("a state file needs a directory")?;
    if !dir.is_dir() {
        bail!("{} is gone, so {} isn't written", dir.display(), path.display());
    }
    let name = path.file_name().context("a state file needs a name")?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)?;
        std::fs::File::open(dir)?.sync_all()
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod golden;
#[cfg(test)]
mod tests;
