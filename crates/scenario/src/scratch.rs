//! The scratch root of one run, `/tmp/yori-<random>`, and the machine
//! homes inside it. Nothing the harness starts gets a home anywhere else.

use anyhow::{Context as _, Result, bail};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

/// Unix socket paths are limited to about 104 bytes (macOS) or 108
/// (Linux); keep every home well inside that.
const MAX_HOME: usize = 80;

pub(crate) struct Scratch {
    root: PathBuf,
}

impl Scratch {
    /// A fresh private directory `/tmp/yori-XXXXXX`. `/tmp` rather than
    /// `TMPDIR`, which is too long on macOS for socket paths.
    pub fn new() -> Result<Scratch> {
        let mut bytes = b"/tmp/yori-XXXXXX\0".to_vec();
        // SAFETY: `bytes` is a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
        if made.is_null() {
            return Err(std::io::Error::last_os_error()).context("making a scratch directory in /tmp");
        }
        bytes.pop(); // the NUL
        Ok(Scratch { root: PathBuf::from(OsString::from_vec(bytes)) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a machine called `name` has its home, `<root>/<name>`,
    /// refused if it would be outside the root or too long.
    pub fn home(&self, name: &str) -> Result<PathBuf> {
        let home = self.root.join(name);
        self.check_inside(&home)?;
        if home.as_os_str().len() > MAX_HOME {
            bail!("the home {} is too long for a socket path", home.display());
        }
        Ok(home)
    }

    /// Make that home, private (0700), without blocking the async threads.
    pub async fn make_home(&self, name: &str) -> Result<PathBuf> {
        let home = self.home(name)?;
        tokio::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .await
            .with_context(|| format!("making {}", home.display()))?;
        Ok(home)
    }

    /// Refuse any path that isn't strictly inside the scratch root, so a
    /// bug can't point a daemon at a real home.
    pub fn check_inside(&self, path: &Path) -> Result<()> {
        let inside = path.is_absolute()
            && path.starts_with(&self.root)
            && path != self.root
            && path.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::RootDir));
        if !inside {
            bail!("refusing to use {}: it isn't inside the scratch root {}", path.display(), self.root.display());
        }
        Ok(())
    }

    /// Delete the root and everything in it.
    pub fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A scratch root for a unit test, deleted when it is dropped, so a test
/// that fails part way leaves no `/tmp/yori-*` behind. (A run's root is
/// deleted by its world or the runner instead, never by a destructor
/// that may block an async thread.)
#[cfg(test)]
pub(crate) struct TestScratch(Scratch);

#[cfg(test)]
impl TestScratch {
    pub fn new() -> TestScratch {
        TestScratch(Scratch::new().unwrap())
    }
}

#[cfg(test)]
impl std::ops::Deref for TestScratch {
    type Target = Scratch;
    fn deref(&self) -> &Scratch {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestScratch {
    fn drop(&mut self) {
        self.0.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homes_stay_inside_the_root() {
        let s = Scratch::new().unwrap();
        assert!(s.root().to_string_lossy().starts_with("/tmp/yori-"), "{}", s.root().display());
        let home = s.home("studio").unwrap();
        assert_eq!(home, s.root().join("studio"));
        for outside in ["/tmp", "/home/someone/.yori", "relative/home"] {
            assert!(s.check_inside(Path::new(outside)).is_err(), "{outside} was allowed");
        }
        assert!(s.check_inside(&s.root().join("..").join("elsewhere")).is_err());
        assert!(s.check_inside(s.root()).is_err());
        assert!(s.home("../escape").is_err());
        s.remove();
        assert!(!s.root().exists());
    }

    #[test]
    fn a_test_scratch_is_deleted_when_dropped() {
        let s = TestScratch::new();
        let root = s.root().to_path_buf();
        std::fs::write(root.join("left"), "x").unwrap();
        drop(s);
        assert!(!root.exists());
        let s = TestScratch::new();
        s.remove();
        assert!(!s.root().exists(), "removing it by hand still works");
    }
}
