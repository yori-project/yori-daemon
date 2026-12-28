//! Two files or folders changing places in one rename, so there is a whole
//! one at each path all along: a plain rename can't replace a folder that
//! holds anything.

use std::ffi::{CStr, CString};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

/// Exchange `a` and `b`, both of which exist, on one file system.
pub fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let (a, b) = (CString::new(a.as_os_str().as_bytes())?, CString::new(b.as_os_str().as_bytes())?);
    match imp::exchange(&a, &b) {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::CStr;

    pub fn exchange(a: &CStr, b: &CStr) -> libc::c_int {
        // SAFETY: both are NUL-terminated and outlive the call.
        unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::CStr;

    /// By its number: the C library the static builds link has no
    /// `renameat2`.
    pub fn exchange(a: &CStr, b: &CStr) -> libc::c_long {
        let (here, how) = (libc::AT_FDCWD, libc::RENAME_EXCHANGE);
        // SAFETY: both are NUL-terminated and outlive the call.
        unsafe { libc::syscall(libc::SYS_renameat2, here, a.as_ptr(), here, b.as_ptr(), how) }
    }
}

#[cfg(test)]
mod tests {
    use super::exchange;

    #[test]
    fn two_folders_change_places_and_a_missing_one_changes_nothing() {
        let root = std::env::temp_dir().join(format!("yori-exchange-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        for folder in [&a, &b] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("was"), folder.file_name().unwrap().as_encoded_bytes()).unwrap();
        }
        let was = |folder: &std::path::Path| std::fs::read_to_string(folder.join("was")).unwrap();
        exchange(&a, &b).unwrap();
        assert_eq!((was(&a), was(&b)), ("b".into(), "a".into()));
        assert_eq!(exchange(&a, &root.join("none")).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(was(&a), "b");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
