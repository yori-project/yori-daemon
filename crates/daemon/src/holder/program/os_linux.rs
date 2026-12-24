//! Linux: `/proc/<pid>/comm`, `exe`, `stat`, `cmdline` and `cwd`.

use crate::platform::procfs::Stat;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

/// The most of a command line read to find a script.
const MAX_ARGUMENTS: u64 = 64 << 10;

/// The command name is already the file name of the path a program
/// was executed by (a link's, not its target's): `argv[0]` isn't read
/// for it.
pub const NAMED_BY_ARGV0: bool = false;

/// The session `pid` is in.
pub fn session_of(pid: u32) -> Option<u32> {
    let raw = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getsid has no memory effects; -1 if there is no such process.
    u32::try_from(unsafe { libc::getsid(raw) }).ok()
}

pub fn parent_of(pid: u32) -> Option<u32> {
    Some(Stat::of(pid)?.parent)
}

/// When it started, in clock ticks since boot.
pub fn started(pid: u32) -> Option<u64> {
    Some(Stat::of(pid)?.started)
}

/// A stopped foreground job still owns its group but cannot supply a live chat.
pub fn running(pid: u32) -> bool {
    Stat::of(pid).is_some_and(|stat| !stat.has_exited() && !matches!(stat.state, 'T' | 't'))
}

/// The foreground process group of `pid`'s controlling terminal, if
/// it has one.
pub fn foreground_group(pid: u32) -> Option<u32> {
    Stat::of(pid)?.foreground_group
}

/// Its command name: the file name it was executed by, at most 15
/// bytes (or what it set since, as its own name).
pub fn command_name(pid: u32) -> Option<Vec<u8>> {
    let mut name = std::fs::read(format!("/proc/{pid}/comm")).ok()?;
    if name.last() == Some(&b'\n') {
        name.pop();
    }
    Some(name)
}

/// Its executable, every link resolved.
pub fn executable(pid: u32) -> Option<Vec<u8>> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let bytes = path.as_os_str().as_bytes();
    Some(bytes.strip_suffix(b" (deleted)").unwrap_or(bytes).to_vec())
}

/// Its arguments, `argv[0]` first, from at most [`MAX_ARGUMENTS`] bytes.
pub fn arguments(pid: u32) -> Option<Vec<Vec<u8>>> {
    let f = std::fs::File::open(format!("/proc/{pid}/cmdline")).ok()?;
    let mut bytes = Vec::new();
    f.take(MAX_ARGUMENTS).read_to_end(&mut bytes).ok()?;
    Some(super::split_nul(&bytes))
}

pub(super) fn checked_arguments(pid: u32) -> Option<Vec<Vec<u8>>> {
    let limit = super::source::image::MAX_CHECKED_ARGUMENTS;
    let file = std::fs::File::open(format!("/proc/{pid}/cmdline")).ok()?;
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes).ok()?;
    super::source::image::complete_arguments(&bytes)
}

pub(super) fn checked_executable(pid: u32) -> Option<super::source::image::FileIdentity> {
    super::source::image::FileIdentity::capture(Path::new(&format!("/proc/{pid}/exe")))
}

/// Its folder (`/proc/<pid>/cwd`), as it was if it has since been removed.
pub fn folder(pid: u32) -> Option<Vec<u8>> {
    let path = std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
    let bytes = path.as_os_str().as_bytes();
    Some(bytes.strip_suffix(b" (deleted)").unwrap_or(bytes).to_vec())
}

/// Follow the process's cwd itself, even when its former name has been reused.
pub fn folder_identity(pid: u32) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let cwd = std::fs::metadata(format!("/proc/{pid}/cwd")).ok()?;
    Some((cwd.dev(), cwd.ino()))
}

/// Whether `path` (as `pid` sees it: from its folder, if relative) is a file.
pub fn is_file(pid: u32, path: &[u8]) -> bool {
    let path = Path::new(std::ffi::OsStr::from_bytes(path));
    let full =
        if path.is_absolute() { path.to_path_buf() } else { PathBuf::from(format!("/proc/{pid}/cwd")).join(path) };
    std::fs::metadata(full).is_ok_and(|m| m.is_file())
}
