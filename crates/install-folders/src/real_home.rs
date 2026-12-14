//! The person's real home, which `HOME` is compared with: the user
//! database's, whatever `HOME` says.

use std::path::{Path, PathBuf};

/// The variable a debug build takes in place of the user database's home,
/// so tests run a real install end to end in a scratch folder. A release
/// build, the only one an install makes, never reads it.
pub const TEST_REAL_HOME_VAR: &str = "YORI_TEST_REAL_HOME";

/// This user's home in the user database (`getpwuid_r`), or, in a debug
/// build only, the folder [`TEST_REAL_HOME_VAR`] names when it is an
/// absolute one: any other value is ignored, so a mistyped stand-in never
/// leaves the real home unknown. None when the user database gives no
/// absolute folder.
pub fn real_home() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    return stand_in_or_user_database(std::env::var_os(TEST_REAL_HOME_VAR));
    #[cfg(not(debug_assertions))]
    user_database_home()
}

/// The absolute folder `stand_in` names, else the user database's home.
#[cfg(debug_assertions)]
fn stand_in_or_user_database(stand_in: Option<std::ffi::OsString>) -> Option<PathBuf> {
    stand_in.map(PathBuf::from).filter(|home| home.is_absolute()).or_else(user_database_home)
}

/// This user owns `folder`: a `HOME` someone else owns may be their real
/// home, whatever this user may write there.
pub(crate) fn owned_by_this_user(folder: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: getuid has no preconditions and can't fail.
        let me = unsafe { libc::getuid() };
        std::fs::metadata(folder).is_ok_and(|found| found.uid() == me)
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(folder).is_ok()
    }
}

#[cfg(unix)]
fn user_database_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    // A first buffer of the usual size, then one for very long entries.
    for size in [4096usize, 65536] {
        let mut buf = vec![0u8; size];
        // SAFETY: passwd is plain old data; all zeroes is a valid value.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: getpwuid_r fills `pwd`, pointing into `buf`, both of
        // which outlive the call and the reads below.
        let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut found) };
        if rc == libc::ERANGE {
            continue;
        }
        if rc != 0 || found.is_null() || pwd.pw_dir.is_null() {
            return None;
        }
        // SAFETY: pw_dir is a NUL-terminated string inside `buf`.
        let dir = unsafe { std::ffi::CStr::from_ptr(pwd.pw_dir) };
        let dir = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
        return dir.is_absolute().then_some(dir);
    }
    None
}

#[cfg(not(unix))]
fn user_database_home() -> Option<PathBuf> {
    let dir = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from)?;
    dir.is_absolute().then_some(dir)
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_user_has_an_absolute_home_and_owns_it() {
        let home = super::user_database_home().expect("this user has a home in the user database");
        assert!(home.is_absolute());
        assert!(super::owned_by_this_user(&home) || !home.exists());
        assert!(!super::owned_by_this_user(std::path::Path::new("/nowhere/at/all")));
    }

    #[test]
    fn only_an_absolute_stand_in_takes_the_real_homes_place() {
        let database = super::user_database_home();
        let stand_in = |value: &str| super::stand_in_or_user_database(Some(value.into()));
        assert_eq!(stand_in("/somewhere/else"), Some("/somewhere/else".into()));
        assert_eq!(stand_in("relative/home"), database, "a relative stand-in is no home");
        assert_eq!(stand_in(""), database);
        assert_eq!(super::stand_in_or_user_database(None), database);
    }
}
