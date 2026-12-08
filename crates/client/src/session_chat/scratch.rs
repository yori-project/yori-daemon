//! Tests only: a scratch home in `/tmp/yori-XXXXXX`, deleted when
//! dropped, with a device key of its own.

use std::path::PathBuf;

pub(crate) struct ScratchHome(pub(crate) PathBuf);

impl ScratchHome {
    pub(crate) fn new() -> ScratchHome {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        yori_net::key::load_or_make(&home).unwrap();
        ScratchHome(home)
    }
}

impl Drop for ScratchHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
