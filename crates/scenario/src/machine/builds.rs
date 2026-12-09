//! The builds a machine runs: its build placed in its home as its end places
//! it ([`PlacesBuilds`]), new builds that behave the same with a different
//! salt, and the time spent getting them ready.

use super::Machine;
use crate::build_placing::PlacesBuilds;
use crate::paths;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The bytes `yori` keeps for this (`BUILD_SALT` in crates/yori): changing
/// them makes another build that behaves the same.
const SALT: &[u8] = b"yori-build-salt:";

impl Machine {
    /// A new build of `yori` for this machine (another build that behaves
    /// the same), on disk.
    pub async fn new_build(&self) -> Result<PathBuf> {
        let p = self.process()?;
        let (dir, from) = (p.builds_dir.clone(), p.binary.lock().unwrap().path.clone());
        let n = p.builds.fetch_add(1, Ordering::Relaxed) + 1;
        // Reading and writing a whole binary: off the async threads.
        tokio::task::spawn_blocking(move || new_build(&dir, &from, n)).await?
    }

    /// `bytes`, another `yori`, as a new build for this machine, on disk.
    pub(crate) async fn new_build_of(&self, bytes: Vec<u8>) -> Result<PathBuf> {
        let p = self.process()?;
        let n = p.builds.fetch_add(1, Ordering::Relaxed) + 1;
        let path = p.builds_dir.join(n.to_string()).join("yori");
        tokio::task::spawn_blocking(move || write_executable(&path, &bytes).map(|()| path)).await?
    }
}

/// Delete a machine's builds, and the run's folder above them once it is
/// empty (the last machine of the run to stop removes it).
pub fn remove_builds(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    if let Some(run) = dir.parent() {
        let _ = std::fs::remove_dir(run); // only if empty
    }
}

/// Where a machine's builds go: `<target>/scenario-builds/<scratch root>/<machine>`.
pub fn builds_dir(home: &Path, machine: &str) -> PathBuf {
    let root = home.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    paths::target_dir().join("scenario-builds").join(root).join(machine)
}

fn new_build(builds: &Path, bin: &Path, n: u32) -> Result<PathBuf> {
    let bytes = std::fs::read(bin).with_context(|| format!("reading {}", bin.display()))?;
    let bytes = salted(&bytes, n, bin)?;
    let dir = builds.join(n.to_string());
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("yori");
    write_executable(&path, &bytes)?;
    Ok(path)
}

/// The bytes of a `yori` binary (`bin`'s, for errors) with its salt set to
/// `n`: another build that behaves the same.
pub(crate) fn salted(bytes: &[u8], n: u32, bin: &Path) -> Result<Vec<u8>> {
    let mut bytes = bytes.to_vec();
    let at = bytes
        .windows(SALT.len())
        .position(|w| w == SALT)
        .with_context(|| format!("{} has no build salt to change", bin.display()))?;
    let digits = format!("{n:016}");
    bytes[at + SALT.len()..at + SALT.len() + 16].copy_from_slice(digits.as_bytes());
    Ok(bytes)
}

/// `bytes` as the next build: its build salt one more than it is now (a
/// copy salted again is another build each time).
pub(crate) fn salted_again(bytes: &[u8], bin: &Path) -> Result<Vec<u8>> {
    let at = bytes
        .windows(SALT.len())
        .position(|w| w == SALT)
        .with_context(|| format!("{} has no build salt to change", bin.display()))?;
    let digits = &bytes[at + SALT.len()..at + SALT.len() + 16];
    let now: u32 = std::str::from_utf8(digits).ok().and_then(|d| d.parse().ok()).unwrap_or(0);
    salted(bytes, now + 1, bin)
}

/// `bin`'s next build, written at `to` as a machine's new build is
/// ([`Machine::new_build`]): its build salt one more, an executable, signed
/// again ad hoc on macOS. Its bytes as made, before that signing: they
/// differ from `bin`'s in the salt alone. Blocking.
pub fn next_build_of(bin: &Path, to: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(bin).with_context(|| format!("reading {}", bin.display()))?;
    let next = salted_again(&bytes, bin)?;
    write_executable(to, &next)?;
    Ok(next)
}

/// Write an executable binary at `path` (making its folder), 0755. On
/// macOS it is signed again (ad hoc), as the linker signs every build there.
pub fn write_executable(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written by a child process, never opened for writing here: a child
    // this process forks meanwhile (another run starting a daemon) holds
    // every descriptor until it execs, and running the new build while
    // one is open for writing fails with "text file busy".
    let mut cat = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\""])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .context("writing a new build")?;
    {
        use std::io::Write as _;
        let mut stdin = cat.stdin.take().context("writing a new build")?;
        stdin.write_all(bytes).context("writing a new build")?;
    }
    if !cat.wait()?.success() {
        bail!("writing {} failed", path.display());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    if cfg!(target_os = "macos") {
        // A one-line platform quirk: macOS refuses to run a binary whose signature doesn't match.
        let signed =
            std::process::Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(path).status()?;
        if !signed.success() {
            bail!("signing {} failed ({signed})", path.display());
        }
    }
    Ok(())
}

/// A copy of the `yori` at `from`, written at `to` as a new build is
/// ([`write_executable`]), off the async threads: reading and writing a
/// whole binary.
pub(super) async fn copy_build(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&from).with_context(|| format!("reading {}", from.display()))?;
        write_executable(&to, &bytes)
    })
    .await?
}

/// Put `bin`'s build in `home` as `builds` places it, before its daemon
/// starts, counted as time spent getting `yori` ready.
pub(super) async fn place_build(builds: &Arc<dyn PlacesBuilds>, bin: &Path, home: &Path) -> Result<()> {
    let (builds, bin, home) = (builds.clone(), bin.to_path_buf(), home.to_path_buf());
    let _preparing = Preparing::begin();
    tokio::task::spawn_blocking(move || builds.place(&bin, &home)).await?
}

/// How long this process has spent getting `yori` ready for its runs: the
/// build, if it had to make one, and the one copy of it every machine's
/// home links to (read, hashed, copied and synced to disk, about 100 MB for
/// a debug build). The first machine of a process's first run waits for it,
/// which on a machine busy writing to its disk has taken over half a
/// minute; it isn't the story's time, so a run's budget leaves it out
/// ([`crate::run`]).
/// The time spent so far, how many are getting it ready now, and since
/// when the first of them began: overlapping preparations count once.
/// Process-wide, as the copy is: a run whose machines wait for another
/// run's preparation is given the time too.
static PREPARED: std::sync::Mutex<(std::time::Duration, usize, Option<std::time::Instant>)> =
    std::sync::Mutex::new((std::time::Duration::ZERO, 0, None));

/// While one lives, `yori` is being got ready ([`PREPARED`]): time a run's
/// budget leaves out.
pub struct Preparing;

impl Preparing {
    /// Getting `yori` ready begins, until this is dropped.
    pub fn begin() -> Preparing {
        let mut p = PREPARED.lock().unwrap_or_else(|e| e.into_inner());
        p.1 += 1;
        p.2.get_or_insert_with(std::time::Instant::now);
        Preparing
    }
}

impl Drop for Preparing {
    fn drop(&mut self) {
        let mut p = PREPARED.lock().unwrap_or_else(|e| e.into_inner());
        p.1 = p.1.saturating_sub(1);
        if p.1 == 0
            && let Some(since) = p.2.take()
        {
            p.0 += since.elapsed();
        }
    }
}

/// How long this process has spent getting `yori` ready so far, the part
/// under way now included.
pub(crate) fn time_preparing() -> std::time::Duration {
    let p = PREPARED.lock().unwrap_or_else(|e| e.into_inner());
    p.0 + p.2.map(|since| since.elapsed()).unwrap_or_default()
}
