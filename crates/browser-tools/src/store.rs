//! On-disk browser tools store under `YORI_HOME/browser-tools/`, with shared
//! use locks, an exclusive work lock, atomic installs and safe pruning.

use crate::check::verify_dir;
use crate::package::unpack_zstd;
use crate::pins::Platform;
use crate::runs_here::verify_runtime_runs;
use anyhow::{Context as _, Result, bail};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const LEFTOVER_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// What [`Store::check_installed`] found.
#[derive(Debug)]
pub enum InstalledState {
    Ready(Installed),
    Missing,
    Damaged(String),
}

/// Verified unpacked tools, holding a shared use lock so the daemon never
/// deletes them while an MCP server is running.
#[derive(Debug)]
pub struct Installed {
    dir: PathBuf,
    _lock: FileLock,
}

impl Installed {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn node(&self) -> PathBuf {
        self.dir.join("node")
    }

    pub fn server_entry(&self) -> PathBuf {
        self.dir.join("server/out/Default/gen/src/bin/chrome-devtools-mcp.js")
    }
}

/// Manages `YORI_HOME/browser-tools/`.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn in_home(yori_home: &Path) -> Store {
        Store { root: yori_home.join("browser-tools") }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir_for(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn part_for(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.part"))
    }

    /// Create `YORI_HOME/browser-tools/` with mode `0700` if absent.
    pub fn ensure_root(&self) -> Result<()> {
        if !self.root.exists() {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.recursive(true).create(&self.root).with_context(|| format!("creating {}", self.root.display()))?;
        }
        Ok(())
    }

    /// Take a shared lock on `<id>.lock` and verify every file against `MANIFEST`.
    pub fn check_installed(&self, id: &str) -> Result<InstalledState> {
        anyhow::ensure!(crate::pins::is_sha256_hex(id), "invalid browser tools id: {id:?}");
        let dir = self.dir_for(id);
        if !dir.exists() {
            return Ok(InstalledState::Missing);
        }
        self.ensure_root()?;
        let lock = FileLock::shared(&self.lock_for(id))?;
        if !dir.exists() {
            return Ok(InstalledState::Missing);
        }
        match verify_dir(&dir, id) {
            Ok(_) => Ok(InstalledState::Ready(Installed { dir, _lock: lock })),
            Err(err) => Ok(InstalledState::Damaged(format!("{err:#}"))),
        }
    }

    /// True if another process currently holds `work.lock` (fetching/unpacking).
    pub fn is_work_in_progress(&self) -> bool {
        let path = self.root.join("work.lock");
        if !path.exists() {
            return false;
        }
        matches!(FileLock::try_exclusive(&path), Ok(None))
    }

    /// Acquire the exclusive work lock, unpack `reader` into `.new-...`, verify
    /// every file (and optionally run `node --version`), and atomically move it
    /// into `<id>/`.
    pub fn install_from_zstd<R: Read>(&self, id: &str, reader: R, check_runs: bool) -> Result<PathBuf> {
        anyhow::ensure!(crate::pins::is_sha256_hex(id), "invalid browser tools id: {id:?}");
        self.ensure_root()?;
        let _work = FileLock::exclusive(&self.root.join("work.lock"))?;
        let target = self.dir_for(id);
        if target.is_dir() && verify_dir(&target, id).is_ok() {
            return Ok(target);
        }
        let staging = self.make_staging_dir()?;
        let result = self.stage_and_swap(id, reader, check_runs, &staging, &target);
        if result.is_err() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }

    fn stage_and_swap<R: Read>(
        &self,
        id: &str,
        reader: R,
        check_runs: bool,
        staging: &Path,
        target: &Path,
    ) -> Result<PathBuf> {
        unpack_zstd(reader, id, staging)?;
        if check_runs {
            verify_runtime_runs(staging)?;
        }
        if target.exists() {
            let aside = self.root.join(format!(".damaged-{id}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&aside);
            fs::rename(target, &aside).with_context(|| format!("moving damaged {} aside", target.display()))?;
            let _ = fs::remove_dir_all(&aside);
        }
        fs::rename(staging, target).with_context(|| format!("moving {} into place", target.display()))?;
        Ok(target.to_path_buf())
    }

    /// Remove any unpacked id other than `keep_id` whose shared use lock isn't
    /// held, plus stale `.new-*` / `.damaged-*` / `.part` leftovers over 24h old.
    pub fn prune(&self, keep_id: Option<&str>) -> Result<()> {
        if !self.root.is_dir() {
            return Ok(());
        }
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                self.prune_entry(name, &entry.path(), keep_id);
            }
        }
        Ok(())
    }

    fn prune_entry(&self, name: &str, path: &Path, keep_id: Option<&str>) {
        if name == "work.lock" || keep_id.is_some_and(|keep| name == keep || name == format!("{keep}.lock")) {
            return;
        }
        if is_leftover(name) {
            if is_old(path) {
                remove_any(path);
            }
            return;
        }
        if path.is_dir() && crate::pins::is_sha256_hex(name) {
            let lock_path = self.lock_for(name);
            if let Ok(Some(_guard)) = FileLock::try_exclusive(&lock_path) {
                let _ = fs::remove_dir_all(path);
                let _ = fs::remove_file(&lock_path);
            }
        }
    }

    fn lock_for(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.lock"))
    }

    fn make_staging_dir(&self) -> Result<PathBuf> {
        let pid = std::process::id();
        for attempt in 0..64u32 {
            let candidate = self.root.join(format!(".new-{pid}-{attempt}"));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err).with_context(|| format!("creating {}", candidate.display())),
            }
        }
        bail!("couldn't create a staging folder in {}", self.root.display())
    }
}

/// Find a bundled browser tools package beside the real `yori` executable
/// (`Yori.app/Contents/Resources/`, `/usr/lib/yori/`, or the same directory).
pub fn beside_yori(yori: &Path, platform: Platform) -> Option<PathBuf> {
    let real = yori.canonicalize().unwrap_or_else(|_| yori.to_path_buf());
    let name = platform.package_name();
    let mut candidates = Vec::new();
    if let Some(dir) = real.parent() {
        candidates.push(dir.join(&name));
        if let Some(contents) = dir.parent() {
            candidates.push(contents.join("Resources").join(&name));
        }
    }
    #[cfg(target_os = "linux")]
    candidates.push(PathBuf::from("/usr/lib/yori").join(&name));
    candidates.into_iter().find(|path| path.is_file())
}

/// Developer cache location for local builds (`~/.cache/yori/browser-tools/`).
pub fn local_cache_package(platform: Platform) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let path = home.join(".cache/yori/browser-tools").join(platform.package_name());
    path.is_file().then_some(path)
}

fn is_leftover(name: &str) -> bool {
    name.starts_with(".new-") || name.starts_with(".damaged-") || name.ends_with(".part")
}

fn is_old(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    let Ok(modified) = meta.modified() else { return false };
    SystemTime::now().duration_since(modified).is_ok_and(|age| age >= LEFTOVER_AGE)
}

fn remove_any(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

#[derive(Debug)]
struct FileLock {
    _file: File,
}

impl FileLock {
    fn shared(path: &Path) -> Result<FileLock> {
        let file = open_lock(path)?;
        flock(&file, LockMode::Shared)?;
        Ok(FileLock { _file: file })
    }

    fn exclusive(path: &Path) -> Result<FileLock> {
        let file = open_lock(path)?;
        flock(&file, LockMode::Exclusive)?;
        Ok(FileLock { _file: file })
    }

    fn try_exclusive(path: &Path) -> Result<Option<FileLock>> {
        let file = open_lock(path)?;
        if try_flock_exclusive(&file)? { Ok(Some(FileLock { _file: file })) } else { Ok(None) }
    }
}

fn open_lock(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("opening lock {}", path.display()))
}

enum LockMode {
    Shared,
    Exclusive,
}

#[cfg(unix)]
fn flock(file: &File, mode: LockMode) -> Result<()> {
    use std::os::fd::AsRawFd as _;
    let op = match mode {
        LockMode::Shared => libc::LOCK_SH,
        LockMode::Exclusive => libc::LOCK_EX,
    };
    loop {
        // SAFETY: `file` is a valid open file descriptor.
        let rc = unsafe { libc::flock(file.as_raw_fd(), op) };
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err.into());
        }
    }
}

#[cfg(unix)]
fn try_flock_exclusive(file: &File) -> Result<bool> {
    use std::os::fd::AsRawFd as _;
    loop {
        // SAFETY: `file` is a valid open file descriptor.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if err.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(false);
        }
        return Err(err.into());
    }
}

#[cfg(not(unix))]
fn flock(_file: &File, _mode: LockMode) -> Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn try_flock_exclusive(_file: &File) -> Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests;
