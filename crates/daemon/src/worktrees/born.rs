//! When a folder was made: its birth time, where the file system keeps one.
//!
//! On Linux it is asked of the kernel (`statx`) directly: the standard
//! library asks only through glibc, so a released build, static with musl,
//! would never know it.

use std::path::Path;
use std::time::SystemTime;

/// The birth time of `folder`, if its file system keeps one.
#[cfg(target_os = "linux")]
pub fn birth_time(folder: &Path) -> Option<SystemTime> {
    use rustix::fs::{AtFlags, CWD, StatxFlags, statx};
    use std::time::{Duration, UNIX_EPOCH};
    let found = statx(CWD, folder, AtFlags::empty(), StatxFlags::BTIME).ok()?;
    if found.stx_mask & StatxFlags::BTIME.bits() == 0 {
        return None;
    }
    let seconds = u64::try_from(found.stx_btime.tv_sec).ok()?;
    Some(UNIX_EPOCH + Duration::new(seconds, found.stx_btime.tv_nsec))
}

/// The birth time of `folder`, if its file system keeps one.
#[cfg(not(target_os = "linux"))]
pub fn birth_time(folder: &Path) -> Option<SystemTime> {
    std::fs::metadata(folder).ok()?.created().ok()
}

#[cfg(test)]
mod tests {
    use super::birth_time;
    use crate::worktrees::scratch::Scratch;
    use std::time::{Duration, SystemTime};

    #[test]
    fn a_folder_is_born_when_it_was_made_as_the_standard_library_says_where_it_can() {
        let scratch = Scratch::new();
        let folder = scratch.folder("made");
        let born = birth_time(&folder);
        // Where the standard library can say (macOS, Linux with glibc), the
        // two agree; a static musl build is why this one exists.
        if let Ok(said) = std::fs::metadata(&folder).unwrap().created() {
            assert_eq!(born, Some(said));
        }
        if let Some(born) = born {
            let since = SystemTime::now().duration_since(born).unwrap_or_default();
            assert!(since < Duration::from_secs(60), "born {since:?} ago");
        }
    }
}
