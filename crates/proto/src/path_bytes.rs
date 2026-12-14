//! A path Yori holds as a path, on the wire and in files: on Unix its exact
//! bytes (which needn't be UTF-8), so it is written and read back as it was;
//! elsewhere its UTF-8 representation.

use std::path::{Path, PathBuf};

/// `path` as the wire and files hold it: its bytes.
pub fn bytes_of_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.as_os_str().to_string_lossy().into_owned().into_bytes()
    }
}

/// The path the wire or a file holds as `bytes`.
pub fn path_of_bytes(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt as _;
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}
