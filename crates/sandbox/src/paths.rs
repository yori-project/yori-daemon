//! Daemon-owned sandbox filesystem layout and atomic private file helpers.

use crate::config::{LEGACY_SANDBOX_CONFIG_FILE, SANDBOX_CONFIG_FILE};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Maximum non-NUL Unix domain socket path length on macOS (`sizeof(sockaddr_un.sun_path) - 1`).
pub const MAX_CONTROL_SOCKET_PATH_BYTES: usize = 103;

/// Host-side directories owned by `yori-daemon` for sandbox state, plus
/// optional legacy v0.2.x desktop paths for non-breaking migration/adoption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPaths {
    pub yori_home: PathBuf,
    pub legacy_app_home: Option<PathBuf>,
    pub legacy_config_home: Option<PathBuf>,
    pub user_home: Option<PathBuf>,
    /// Install folder of `DaemonConfig::updater` so in-place daemon handovers
    /// running from `YORI_HOME/builds/<build>/yori` still locate `yori-vm`.
    pub updater_dir: Option<PathBuf>,
}

impl SandboxPaths {
    /// Standard daemon-owned sandbox paths under `yori_home`.
    pub fn for_daemon(
        yori_home: PathBuf,
        legacy_app_home: Option<PathBuf>,
        legacy_config_home: Option<PathBuf>,
        user_home: Option<PathBuf>,
        updater_dir: Option<PathBuf>,
    ) -> Self {
        Self { yori_home, legacy_app_home, legacy_config_home, user_home, updater_dir }
    }

    /// Root runtime state directory (`YORI_HOME/sandbox`).
    pub fn sandbox_root(&self) -> PathBuf {
        self.yori_home.join("sandbox")
    }

    /// Path to `YORI_HOME/sandbox/config.toml`.
    pub fn config_file(&self) -> PathBuf {
        self.sandbox_root().join(SANDBOX_CONFIG_FILE)
    }

    /// Optional legacy v0.2.x config file (`YORI_CONFIG_HOME/sandbox.toml`).
    pub fn legacy_config_file(&self) -> Option<PathBuf> {
        self.legacy_config_home.as_ref().map(|d| d.join(LEGACY_SANDBOX_CONFIG_FILE))
    }

    /// Optional legacy v0.2.x instance directory (`YORI_APP_HOME/sandbox/default`).
    pub fn legacy_instance_dir(&self) -> Option<PathBuf> {
        self.legacy_app_home.as_ref().map(|d| d.join("sandbox").join("default"))
    }

    /// Optional legacy v0.2.x base image directory (`YORI_APP_HOME/sandbox/images/debian-arm64`),
    /// omitted when a scratch `YORI_HOME` would point into the real user's image cache.
    pub fn legacy_image_dir(&self) -> Option<PathBuf> {
        let dir = self.legacy_app_home.as_ref()?.join("sandbox").join("images").join("debian-arm64");
        self.ensure_not_real_user_image_cache(&dir).ok()?;
        Some(dir)
    }

    /// Base Linux image directory (`YORI_HOME/sandbox/images/debian-arm64`),
    /// overridable via `YORI_SANDBOX_IMAGE_DIR` for tests and local builds.
    pub fn image_dir(&self) -> PathBuf {
        if let Some(over) = env_path("YORI_SANDBOX_IMAGE_DIR") {
            return over;
        }
        self.sandbox_root().join("images").join("debian-arm64")
    }

    /// Reject redirected image cache directories or scratch homes targeting
    /// the real user's native/legacy image cache before locking or publishing.
    pub(crate) fn ensure_unredirected_image_dir(&self) -> Result<(), SandboxError> {
        let image_dir = self.image_dir();
        let default_images = self.sandbox_root().join("images");
        if image_dir == default_images.join("debian-arm64") {
            check_no_symlink_dir(&self.sandbox_root(), "sandbox root")?;
            check_no_symlink_dir(&default_images, "sandbox images directory")?;
        }
        check_no_symlink_dir(&image_dir, "sandbox image directory")?;
        self.ensure_not_real_user_image_cache(&image_dir)
    }

    pub(crate) fn ensure_not_real_user_image_cache(&self, image_dir: &Path) -> Result<(), SandboxError> {
        let Some(user_home) = self.user_home.as_deref() else { return Ok(()) };
        if crate::path_identity::paths_same_by_identity(&self.yori_home, &user_home.join(".yori")) {
            return Ok(());
        }
        let real_roots = [user_home.join(".yori/sandbox"), user_home.join("Library/Application Support/Yori")];
        let parent = image_dir.parent().unwrap_or(image_dir);
        for real in &real_roots {
            if crate::path_identity::paths_overlap_by_identity(image_dir, real)
                || crate::path_identity::paths_overlap_by_identity(parent, real)
            {
                return Err(SandboxError::Config(
                    "refusing to lock or modify the real user Yori image cache from a scratch YORI_HOME".into(),
                ));
            }
        }
        Ok(())
    }

    /// Container directory for the default sandbox instance (`YORI_HOME/sandbox/instances/default`).
    pub fn instance_root(&self) -> PathBuf {
        self.sandbox_root().join("instances").join("default")
    }

    /// Durable instance state file (`YORI_HOME/sandbox/instances/default/active.json`).
    pub fn active_state_file(&self) -> PathBuf {
        self.instance_root().join("active.json")
    }

    /// Immutable directory for one monotonic generation (`instances/default/gen-<N>`).
    pub fn generation_dir(&self, generation: u64) -> PathBuf {
        self.instance_root().join(format!("gen-{generation}"))
    }

    /// Default instance directory (used by helpers/tests when no generation is active yet).
    pub fn instance_dir(&self) -> PathBuf {
        self.instance_root()
    }

    /// Path to the detached helper's Unix control socket inside `dir`.
    pub fn control_socket_in(dir: &Path) -> PathBuf {
        dir.join("vm.sock")
    }

    /// Validate that `vm.sock` inside `dir` fits within macOS's `sun_path` limit
    /// before downloading images or allocating a new sandbox generation.
    pub fn validate_control_socket_path(dir: &Path) -> Result<PathBuf, SandboxError> {
        let sock = Self::control_socket_in(dir);
        let len = sock.as_os_str().as_encoded_bytes().len();
        if len > MAX_CONTROL_SOCKET_PATH_BYTES {
            return Err(SandboxError::Config(format!(
                "sandbox control socket path '{}' is {len} bytes (maximum {MAX_CONTROL_SOCKET_PATH_BYTES} bytes on macOS); use a shorter YORI_HOME path",
                sock.display()
            )));
        }
        Ok(sock)
    }

    /// Path to the mutable disk image inside `dir`.
    pub fn disk_image_in(dir: &Path) -> PathBuf {
        dir.join("disk.img")
    }

    /// Path to the read-only VirtioFS bootstrap directory inside `dir`.
    pub fn seed_dir_in(dir: &Path) -> PathBuf {
        dir.join("seed")
    }

    /// Path to the VM serial console log inside `dir`.
    pub fn console_log_in(dir: &Path) -> PathBuf {
        dir.join("console.log")
    }

    /// Legacy single-directory helpers retained for callers inspecting an explicit dir.
    pub fn control_socket(&self) -> PathBuf {
        Self::control_socket_in(&self.instance_dir())
    }

    pub fn disk_image(&self) -> PathBuf {
        Self::disk_image_in(&self.instance_dir())
    }

    pub fn seed_dir(&self) -> PathBuf {
        Self::seed_dir_in(&self.instance_dir())
    }

    pub fn state_file(&self) -> PathBuf {
        self.instance_dir().join("identity.json")
    }

    pub fn console_log(&self) -> PathBuf {
        Self::console_log_in(&self.instance_dir())
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Atomically write a private file (`0600` on Unix) via an exclusively created
/// sibling temp file + rename so pre-existing symlinks or broader-mode files
/// are never truncated or reused.
pub(crate) fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), SandboxError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| SandboxError::Io(format!("create dir {}: {e}", parent.display())))?;
    }
    let (tmp, mut f) = create_private_sibling_temp(path)?;
    use std::io::Write;
    f.write_all(bytes).and_then(|()| f.sync_all()).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        SandboxError::Io(format!("sync {}: {e}", tmp.display()))
    })?;
    drop(f);
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        SandboxError::Io(format!("rename to {}: {e}", path.display()))
    })?;
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Durably roll back `active.json` to `prev` (`0600`, fsynced rename + parent
/// dir sync) or remove it and sync the parent directory when it did not exist.
pub fn rollback_active_state_file(path: &Path, prev: Option<&[u8]>) -> Result<(), SandboxError> {
    if let Some(bytes) = prev {
        return atomic_write_private(path, bytes);
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(SandboxError::Io(format!("remove {}: {e}", path.display()))),
    }
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

fn create_private_sibling_temp(path: &Path) -> Result<(PathBuf, fs::File), SandboxError> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("tmp.{pid}.{seq}"));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(SandboxError::Io(format!("create {}: {e}", tmp.display()))),
        }
    }
    Err(SandboxError::Io(format!("could not allocate unique temp file for {}", path.display())))
}

/// Failure category when reading a bounded regular UTF-8 metadata file.
pub(crate) enum RegularReadError {
    Io(String),
    Malformed(String),
}

/// Open a file read-only with `O_NONBLOCK` on Unix so FIFOs never block startup.
pub(crate) fn open_nonblocking_readonly(path: &Path) -> std::io::Result<Option<fs::File>> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NONBLOCK);
    match opts.open(path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Non-blockingly read raw bytes from a regular file up to `max_bytes`,
/// returning `Ok(None)` when absent and rejecting FIFOs, non-regular entries,
/// and oversized files without blocking startup.
pub(crate) fn read_regular_bytes_bounded(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, RegularReadError> {
    use std::io::Read as _;
    let Some(file) =
        open_nonblocking_readonly(path).map_err(|e| RegularReadError::Io(format!("read {}: {e}", path.display())))?
    else {
        return match fs::symlink_metadata(path) {
            Ok(_) => Err(RegularReadError::Malformed(format!("{} is a dangling symlink", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(RegularReadError::Io(format!("inspect {}: {e}", path.display()))),
        };
    };
    let meta = file.metadata().map_err(|e| RegularReadError::Io(format!("inspect {}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(RegularReadError::Malformed(format!("{} is not a regular file", path.display())));
    }
    let mut buf = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| RegularReadError::Io(format!("read {}: {e}", path.display())))?;
    if buf.len() as u64 > max_bytes {
        return Err(RegularReadError::Malformed(format!("{} exceeds {max_bytes} bytes", path.display())));
    }
    Ok(Some(buf))
}

/// Non-blockingly read a regular UTF-8 file up to `max_bytes`.
pub(crate) fn read_regular_text_bounded(path: &Path, max_bytes: u64) -> Result<Option<String>, RegularReadError> {
    let Some(buf) = read_regular_bytes_bounded(path, max_bytes)? else { return Ok(None) };
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| RegularReadError::Malformed(format!("{} is not valid UTF-8: {e}", path.display())))
}

/// Truncate `text` to at most `max_bytes` on a UTF-8 boundary, appending `…`.
pub(crate) fn truncate_utf8_with_ellipsis(text: &mut String, max_bytes: usize) {
    if text.len() <= max_bytes {
        return;
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push('…');
}

/// Sync parent directory metadata after atomic rename so durable state reaches disk.
pub(crate) fn sync_dir(dir: &Path) -> Result<(), SandboxError> {
    let handle = fs::File::open(dir).map_err(|e| SandboxError::Io(format!("open dir {}: {e}", dir.display())))?;
    handle.sync_all().map_err(|e| SandboxError::Io(format!("sync dir {}: {e}", dir.display())))
}

fn check_no_symlink_dir(path: &Path, label: &str) -> Result<(), SandboxError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect {label} {}: {e}", path.display()))),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!(
            "refusing to use symlinked or non-directory {label} {}",
            path.display()
        )));
    }
    Ok(())
}
