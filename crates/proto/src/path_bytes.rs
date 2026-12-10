//! A path Yori holds as a path, on the wire and in files: its exact bytes,
//! which needn't be UTF-8, so it is written and read back as it was.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

/// `path` as the wire and files hold it: its bytes.
pub fn bytes_of_path(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

/// The path the wire or a file holds as `bytes`.
pub fn path_of_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes))
}
