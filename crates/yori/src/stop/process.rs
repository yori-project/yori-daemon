//! Holding on to the daemon found, so that only that process is ever
//! signalled: a pidfd on Linux, a kqueue registration with its start time
//! on macOS, each taken before the last check that it is the daemon. On
//! Linux 6.5 and later the connection that found it gives its pidfd
//! (`SO_PEERPIDFD`), which names the listener itself; otherwise the handle
//! is opened by its pid.

use super::looking::Found;
use anyhow::{Context as _, Result};

pub(super) use platform::Handle;

/// How sending the signal went.
pub(super) enum Signalled {
    Sent,
    /// The process had already exited: waiting finds it so.
    Gone,
    /// Not permitted: another user's.
    Refused,
    Failed(std::io::Error),
}

impl Signalled {
    /// From a call that returns 0 or -1 with `errno` set.
    fn of(result: i64) -> Signalled {
        if result == 0 {
            return Signalled::Sent;
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::ESRCH) => Signalled::Gone,
            Some(libc::EPERM) => Signalled::Refused,
            _ => Signalled::Failed(e),
        }
    }
}

/// Hold on to the daemon `found`: by the connection that found it, where
/// the kernel gives its handle, else by its pid. `None`: it has exited, so
/// look again. Either way it is held before the last check that it is the
/// daemon ([`super::looking::still_serving`]).
pub(super) fn hold(found: &Found) -> Result<Option<Handle>> {
    let watching = || format!("watching the daemon (pid {})", found.pid);
    if let Some(handle) = platform::of_listener(&found.stream).with_context(watching)? {
        return Ok(Some(handle));
    }
    platform::of_pid(found.pid).with_context(watching)
}

#[cfg(target_os = "linux")]
#[path = "process/platform_linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "process/platform_macos.rs"]
mod platform;
