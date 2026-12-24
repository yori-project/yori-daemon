use super::Machine;
use anyhow::{Context as _, Result, ensure};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

impl Machine {
    pub(crate) fn shell(&self) -> &Path {
        &self.0.shell
    }
}

pub(super) fn validate(shell: &Path) -> Result<()> {
    ensure!(shell.is_absolute(), "a machine's fixture shell must be an absolute path");
    let metadata = shell.metadata().context("the machine's fixture shell is unavailable")?;
    ensure!(metadata.is_file() && metadata.permissions().mode() & 0o111 != 0, "the fixture shell must be executable");
    let path = CString::new(shell.as_os_str().as_bytes()).context("invalid fixture shell path")?;
    ensure!(unsafe { libc::access(path.as_ptr(), libc::X_OK) } == 0, "the fixture shell cannot be executed");
    Ok(())
}

#[cfg(test)]
mod tests;
