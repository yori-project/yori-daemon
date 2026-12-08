//! A test relay's scratch folder: its certificate, key and limits files,
//! and a counts folder for each start. Under `/tmp`, not the system's
//! temporary folder (long on macOS), so a counts socket's path fits a Unix
//! socket's address. Removed with its last holder.

use anyhow::{Context as _, Result};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// The scratch folder, shared by a relay's starts.
#[derive(Clone)]
pub(crate) struct Scratch(Arc<Folder>);

/// The folder itself, and how many counts folders were named in it.
struct Folder {
    path: PathBuf,
    starts: AtomicU32,
}

impl Scratch {
    /// A new folder, private to this user, of a name nothing else has.
    pub fn new() -> Result<Scratch> {
        let template = CString::new("/tmp/yori-test-relay-XXXXXX").expect("no nul");
        let mut template = template.into_bytes_with_nul();
        // SAFETY: a writable, nul-ended template, which mkdtemp fills in.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        if made.is_null() {
            return Err(std::io::Error::last_os_error()).context("making a scratch folder in /tmp");
        }
        template.pop();
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(&template));
        Ok(Scratch(Arc::new(Folder { path, starts: AtomicU32::new(0) })))
    }

    pub fn certificate(&self) -> PathBuf {
        self.0.path.join("relay.pem")
    }

    pub fn key(&self) -> PathBuf {
        self.0.path.join("relay.key")
    }

    pub fn limits(&self) -> PathBuf {
        self.0.path.join("limits.toml")
    }

    /// A counts folder no start has had, which the relay makes.
    pub fn counts_folder(&self) -> PathBuf {
        let start = self.0.starts.fetch_add(1, Ordering::Relaxed);
        self.0.path.join(format!("counts-{start}"))
    }

    #[cfg(test)]
    pub fn path(&self) -> &std::path::Path {
        &self.0.path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::Scratch;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn each_is_a_private_folder_of_its_own_under_tmp_gone_with_its_last_holder() {
        let (one, two) = (Scratch::new().unwrap(), Scratch::new().unwrap());
        assert_ne!(one.path(), two.path());
        assert!(one.path().starts_with("/tmp"));
        assert_eq!(std::fs::metadata(one.path()).unwrap().permissions().mode() & 0o777, 0o700);
        assert_ne!(one.counts_folder(), one.counts_folder());
        let (path, again) = (one.path().to_path_buf(), one.clone());
        drop(one);
        assert!(path.exists(), "removed while a start still held it");
        drop(again);
        assert!(!path.exists());
    }
}
