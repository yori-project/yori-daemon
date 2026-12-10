//! The exited terminals' last screens: one file each, kept,
//! read back, removed and pruned. Written once, so never rewritten: one in
//! legacy's format, its redraw alone after the header, is written in the
//! file major once, when a daemon starts.

use super::file::{
    FILE_MAJOR, FIRST_LEGACY_FORMAT, Found, LAST_LEGACY_FORMAT, read_file, read_number, state_kind, write_file,
};
use crate::file_body::file_body;
use crate::wire::yori::files::m1 as wire;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use yori_proto::keeping::{FileBody, FileKind};
use yori_proto::{FileLeftAlone, LeftAlone};

/// The exited terminals' last screens: one file each, written once when the
/// terminal exits and removed with it.
pub fn screens_dir(home: &Path) -> PathBuf {
    home.join("state").join("screens")
}

/// Exited terminal `id`'s last screen.
pub fn screen_file(home: &Path, id: u64) -> PathBuf {
    screens_dir(home).join(format!("{id:016x}.screen"))
}

/// The most of one exited terminal's last screen that is kept.
pub const MAX_SAVED_SCREEN: usize = 1 << 20;

/// The largest screen file a daemon reads: the screen, its header and its
/// body's framing.
const MAX_SCREEN_FILE: u64 = MAX_SAVED_SCREEN as u64 + 64;

/// Keep exited terminal `id`'s last screen (a redraw: its visible screen),
/// atomically and privately, its file major first. Makes `screens/`
/// (0700) inside `state/` if need be, never `state/` itself.
pub fn save_screen(home: &Path, id: u64, redraw: &[u8]) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    if redraw.len() > MAX_SAVED_SCREEN {
        bail!("its last screen is {} bytes, more than the {MAX_SAVED_SCREEN} kept", redraw.len());
    }
    if !home.join("state").is_dir() {
        bail!("{} is gone, so no screen is kept", home.join("state").display());
    }
    let dir = screens_dir(home);
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(e).with_context(|| format!("making {}", dir.display()));
        }
        _ => {}
    }
    write_new(&screen_file(home, id), redraw)
}

fn write_new(path: &Path, redraw: &[u8]) -> Result<()> {
    let body = wire::SavedScreen { required: Vec::new(), redraw: redraw.to_vec() };
    // A new file: nothing kept, so nothing replaced.
    write_file(path, MAX_SCREEN_FILE, screen_body(), &mut None, &body).map(drop)
}

/// Exited terminal `id`'s last screen, if it was kept and can be read: not
/// one of a newer file major, or one needing a feature this release lacks.
pub fn load_screen(home: &Path, id: u64) -> Option<Vec<u8>> {
    match read_file(&screen_file(home, id), MAX_SCREEN_FILE, screen_body()).ok()?? {
        Found::Legacy(_, redraw) => Some(redraw),
        Found::Read(screen, _) => Some(screen.redraw),
        Found::LeftAlone(_) => None,
    }
}

/// Write every last screen still in legacy's format in the file major, as
/// a daemon starts: before it answers anyone, each decided by its number
/// alone. Says each it couldn't write and each left as it is for being of
/// a newer file major.
pub fn write_legacy_screens_again(home: &Path) -> Vec<ScreenLeft> {
    let Ok(entries) = std::fs::read_dir(screens_dir(home)) else { return Vec::new() };
    let screens =
        entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "screen"));
    screens
        .filter_map(|path| match write_again(&path) {
            Ok(None) => None,
            Ok(Some(file)) => Some(ScreenLeft::Newer(path, file)),
            Err(why) => Some(ScreenLeft::Unwritten(format!("the last screen {}: {why:#}", path.display()))),
        })
        .collect()
}

/// A last screen that [`write_legacy_screens_again`] left as it was.
#[derive(Debug)]
pub enum ScreenLeft {
    /// It couldn't be written in the file major, in words.
    Unwritten(String),
    /// The screen at this path is a later release's: never written.
    Newer(PathBuf, FileLeftAlone),
}

/// The screen at `path` in the file major, if it is legacy's: one left as
/// it is for being a later release's says so, and an error why one
/// couldn't be written.
fn write_again(path: &Path) -> Result<Option<FileLeftAlone>> {
    match read_number(path)? {
        Some(number) if number > FILE_MAJOR => {
            Ok(Some(FileLeftAlone { kind: screen_body().kind().into(), why: LeftAlone::NewerMajor(number) }))
        }
        Some(number) if number > LAST_LEGACY_FORMAT => Ok(None),
        None => Ok(None),
        Some(_) => match read_file(path, MAX_SCREEN_FILE, screen_body())? {
            Some(Found::Legacy(_, redraw)) => {
                write_new(path, &redraw).context("it couldn't be written in this release's file major").map(|()| None)
            }
            _ => Ok(None),
        },
    }
}

/// The last screens as they lie on disk: every one of legacy's formats,
/// whose screen is its redraw alone.
pub(crate) fn screen_kind() -> FileKind {
    state_kind(screen_body(), FIRST_LEGACY_FORMAT, screen_files)
}

/// Every last screen in `home`: none when there is no folder of them.
fn screen_files(home: &Path) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(screens_dir(home)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let paths = entries.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<PathBuf>>>()?;
    Ok(paths.into_iter().filter(|p| p.extension().is_some_and(|x| x == "screen")).collect())
}

/// A last screen's body, as its schema describes it.
fn screen_body() -> &'static FileBody<wire::SavedScreen> {
    static BODY: OnceLock<FileBody<wire::SavedScreen>> = OnceLock::new();
    BODY.get_or_init(file_body)
}

/// Exited terminal `id` was removed: its last screen goes too.
pub fn remove_screen(home: &Path, id: u64) {
    let _ = std::fs::remove_file(screen_file(home, id));
}

/// Remove every saved screen but those of `keep` (the exited terminals
/// still listed): the screens of terminals removed while a daemon couldn't
/// remove them.
pub fn prune_screens(home: &Path, keep: &std::collections::BTreeSet<u64>) {
    let Ok(entries) = std::fs::read_dir(screens_dir(home)) else { return };
    for e in entries.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        let id = name.strip_suffix(".screen").and_then(|h| u64::from_str_radix(h, 16).ok());
        if id.is_some_and(|id| !keep.contains(&id)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
