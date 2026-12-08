//! Each build's private copy of its binary, `YORI_HOME/builds/<build>/yori`:
//! holders always start from their build's copy, the same way on every OS, so
//! replacing the installed binary (`just install`) never changes which build a
//! daemon's holders are, and a draining holder keeps running from a file nobody
//! replaces.
//!
//! A daemon works out its build when it starts, from the hash of its own
//! binary, and makes the copy from the same open file unless that build's
//! copy is already there and checks out ([`prepare`]), so the build is
//! worked out once and never changes while it runs, and a daemon starting
//! again on the same build reads its binary but writes nothing. Before
//! starting a holder it checks the copy against the build ([`ensure`]);
//! a missing or damaged copy is made again from the daemon's binary if
//! that is still the same build, and otherwise reported. A copy is
//! removed once its build's holders have drained and no daemon of it runs
//! ([`prune`]).
//!
//! Copies are written atomically (a temp file, fsync, rename, fsync the
//! directory) in 0700 directories. A copy is never signed again on macOS:
//! it is byte for byte the binary the daemon is running, so it runs
//! wherever that one does, and signing it would change its bytes and so
//! its hash, and it would no longer check out as its build (untested on
//! macOS). Windows (later) uses the same path.

use crate::log::{Log, log};
use crate::version;
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_proto::BuildInfo;

/// Where the copies live.
pub fn dir(home: &Path) -> PathBuf {
    home.join("builds")
}

/// The copy of `build`'s binary.
pub fn binary(home: &Path, build: &str) -> PathBuf {
    dir(home).join(build).join("yori")
}

/// A directory (and its parents) with mode 0700.
fn make_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("making {} private", dir.display()))
}

/// Copies made by this process so far: each temp file's name has its own
/// number, so two copies at once (a restart in place and a holder start,
/// two holder starts) never write the same file.
static COPIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Copy `exe`, open as `from` (read from its start), to a temp file of its
/// own in `builds/` (`.yori.<pid>.<n>.tmp`), flushed to disk; the copy is
/// a new file. Says which build the bytes written are, hashed as they are
/// copied (one pass over the binary, not a copy and a second read).
fn copy_to_temp(home: &Path, from: &mut std::fs::File, exe: &Path) -> Result<(PathBuf, String)> {
    use std::io::Seek as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let dir = dir(home);
    make_private_dir(&dir)?;
    let n = COPIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = dir.join(format!(".yori.{}.{n}.tmp", std::process::id()));
    let copied = (|| -> Result<String> {
        from.rewind()?;
        let mut to = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(&tmp)?;
        let build = version::copy_build(from, &mut to, exe)?.build;
        to.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        to.sync_all()?;
        Ok(build)
    })();
    match copied {
        Ok(build) => Ok((tmp, build)),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e.context(format!("copying {} to {}", exe.display(), tmp.display())))
        }
    }
}

/// Rename the temp copy into place as `build`'s copy and flush the
/// directories.
fn put_in_place(home: &Path, tmp: &Path, build: &str) -> Result<PathBuf> {
    let dest = binary(home, build);
    let parent = dest.parent().context("a build's copy needs a directory")?;
    let placed = make_private_dir(parent).and_then(|()| {
        std::fs::rename(tmp, &dest)?;
        std::fs::File::open(parent)?.sync_all()?;
        std::fs::File::open(dir(home))?.sync_all()?;
        Ok(())
    });
    if let Err(e) = placed {
        let _ = std::fs::remove_file(tmp);
        return Err(e.context(format!("putting the copy of build {build} at {}", dest.display())));
    }
    Ok(dest)
}

/// When a daemon starts: work out its build from its binary `exe`, and
/// make that build's copy in `builds/` from the same open file. The copy
/// is hashed as it is written and refused unless it is that build, so it
/// is the bytes that were hashed (a binary changed or cut
/// short while it was read is never put in place under the wrong build).
/// Its holders start from that copy. An existing copy that checks out is
/// kept, and nothing is written: a 100 MB debug binary copied and flushed
/// on every start made a daemon on a busy machine take tens of seconds to
/// listen.
pub fn prepare(home: &Path, exe: &Path) -> Result<BuildInfo> {
    prepare_with(home, exe, || {})
}

/// [`prepare`], calling `between` after the binary is hashed and before
/// it is copied: tests change the binary there.
fn prepare_with(home: &Path, exe: &Path, between: impl FnOnce()) -> Result<BuildInfo> {
    make_private_dir(&dir(home))?;
    let mut file = std::fs::File::open(exe).with_context(|| format!("opening {}", exe.display()))?;
    let info = version::build_of_file(&mut file, exe)?;
    if !checks_out(home, &info.build) {
        between();
        let (tmp, copied) = copy_to_temp(home, &mut file, exe)?;
        if copied != info.build {
            let _ = std::fs::remove_file(&tmp);
            bail!(
                "{} changed while it was copied (it was build {}, the copy is build {copied}): nothing was put \
                 in place; start the daemon again",
                exe.display(),
                info.build
            );
        }
        put_in_place(home, &tmp, &info.build)?;
    }
    Ok(info)
}

/// One copy of a binary's build, made once by a process that starts many
/// daemons of that binary in fresh homes (tests, the scenario harness),
/// and put in each home as a hard link ([`Shared::place`]): a daemon
/// starting there finds its copy checks out and copies nothing, so it
/// listens without first writing 100 MB (a debug build) to disk.
#[derive(Debug)]
pub struct Shared {
    copy: PathBuf,
    build: BuildInfo,
}

/// The shared copies this process has made, by binary and folder.
static SHARED: std::sync::Mutex<Vec<(PathBuf, PathBuf, Arc<Shared>)>> = std::sync::Mutex::new(Vec::new());

impl Shared {
    /// `exe`'s copy for this process, made the first time it is asked
    /// for in `parent/shared-build-<pid>/` (`parent` must be on the same
    /// filesystem as the homes' `builds/`, or no hard link can be made).
    /// That folder is removed when this process exits, and those of
    /// processes gone are removed when this one makes its first.
    pub fn for_this_process(parent: &Path, exe: &Path) -> Result<Arc<Shared>> {
        let mut made = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, s)) = made.iter().find(|(p, e, _)| p == parent && e == exe) {
            return Ok(s.clone());
        }
        if made.is_empty() {
            extern "C" fn remove_shared() {
                if let Ok(made) = SHARED.try_lock() {
                    for (parent, _, _) in made.iter() {
                        let _ = std::fs::remove_dir_all(shared_dir(parent));
                    }
                }
            }
            // SAFETY: registers a plain function to run at exit.
            unsafe { libc::atexit(remove_shared) };
        }
        if !made.iter().any(|(p, _, _)| p == parent) {
            for entry in std::fs::read_dir(parent).into_iter().flatten().filter_map(Result::ok) {
                let name = entry.file_name();
                let pid = name.to_str().and_then(|n| n.strip_prefix("shared-build-")).and_then(|p| p.parse().ok());
                if pid.is_some_and(|pid| !running(pid)) {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        // Each binary in a folder of its own: a home of its own, to `prepare`.
        let dir = shared_dir(parent).join(made.len().to_string());
        let build = prepare(&dir, exe).with_context(|| format!("making a shared copy of {}", exe.display()))?;
        let shared = Arc::new(Shared { copy: binary(&dir, &build.build), build });
        made.push((parent.to_path_buf(), exe.to_path_buf(), shared.clone()));
        Ok(shared)
    }

    /// The build the copy is.
    pub fn build(&self) -> &BuildInfo {
        &self.build
    }

    /// Put the copy in `home`'s `builds/`, as a hard link, as if a daemon
    /// of this build had already run there. Nothing is written if it is
    /// there already.
    pub fn place(&self, home: &Path) -> Result<()> {
        let dest = binary(home, &self.build.build);
        if dest.exists() {
            return Ok(());
        }
        make_private_dir(dest.parent().context("a build's copy needs a directory")?)?;
        std::fs::hard_link(&self.copy, &dest)
            .with_context(|| format!("linking {} to {}", dest.display(), self.copy.display()))
    }
}

fn shared_dir(parent: &Path) -> PathBuf {
    parent.join(format!("shared-build-{}", std::process::id()))
}

/// Is `build`'s copy there and that build?
fn checks_out(home: &Path, build: &str) -> bool {
    version::build_of(&binary(home, build)).is_ok_and(|b| b.build == build)
}

/// Before starting a holder of `build`: its copy, checked against the
/// build. A missing or damaged copy is made again from `exe` (the daemon's
/// own binary) if that is still `build` (said in `log`); otherwise this
/// says why not.
pub fn ensure(home: &Path, exe: &Path, build: &str, log: &Log) -> Result<PathBuf> {
    let dest = binary(home, build);
    let what = match version::build_of(&dest) {
        Ok(b) if b.build == build => return Ok(dest),
        Ok(b) => format!("is damaged (it is build {} now)", b.build),
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {
            "is missing".to_string()
        }
        Err(e) => format!("can't be read ({:#})", e),
    };
    let mut file = std::fs::File::open(exe)
        .with_context(|| format!("opening {}", exe.display()))
        .with_context(|| format!("the copy of build {build} {what}"))?;
    let (tmp, now) = copy_to_temp(home, &mut file, exe).with_context(|| format!("the copy of build {build} {what}"))?;
    if now != build {
        let _ = std::fs::remove_file(&tmp);
        bail!(
            "the copy of build {build} ({}) {what}, and this daemon's binary {} is now build {now}, so it \
             can't be made again: run `yori restart` to move onto the new build",
            dest.display(),
            exe.display()
        );
    }
    log!(log, "yori: the copy of build {build} {what}; made it again from {}", exe.display());
    put_in_place(home, &tmp, build)
}

/// Remove every build's copy except those in `keep` (the running daemon's
/// build, and those whose holders still run), and temp files left by a
/// daemon that stopped while copying, saying in `log` which builds went.
/// A temp file of a process still running (this one, or the next daemon
/// copying its binary during a handover) is left. Never fails: what can't
/// be removed is left.
pub fn prune(home: &Path, keep: &BTreeSet<String>, log: &Log) {
    let Ok(entries) = std::fs::read_dir(dir(home)) else { return };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        // `.yori.<pid>.<n>.tmp` (and `.yori.<pid>.tmp`, from before).
        let temp = name.strip_prefix(".yori.").and_then(|n| n.strip_suffix(".tmp"));
        if let Some(pid) = temp.map(|t| t.split('.').next().unwrap_or_default()) {
            if !pid.parse().is_ok_and(running) {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        let is_build = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if is_build && !keep.contains(&name) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => log!(log, "yori: removed the copy of build {name}: its holders have drained"),
                Err(e) => log!(log, "yori: couldn't remove the copy of build {name} ({}): {e}", path.display()),
            }
        }
    }
}

/// Is there a process `pid` (this user's or not)? A pid no process can
/// have is not.
fn running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

#[cfg(test)]
mod tests;
