//! File descriptors a new program must not inherit.

/// Mark every descriptor from `first` up close-on-exec, so a program
/// started next inherits none of them (a descriptor leaked into the holder
/// by whatever started the daemon, say). Async-signal-safe: it runs in the
/// child between fork and exec. Marking rather than closing keeps the
/// standard library's own exec-error pipe working.
pub fn close_on_exec_from(first: libc::c_int) {
    imp::close_on_exec_from(first)
}

#[cfg(target_os = "linux")]
mod imp {
    /// `CLOSE_RANGE_CLOEXEC` (Linux 5.11): mark rather than close.
    const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;

    pub fn close_on_exec_from(first: libc::c_int) {
        let Ok(first) = libc::c_uint::try_from(first) else { return };
        // SAFETY: close_range takes two numbers and flags; it has no memory effects.
        let marked = unsafe { libc::syscall(libc::SYS_close_range, first, libc::c_uint::MAX, CLOSE_RANGE_CLOEXEC) };
        if marked != 0 {
            // An older kernel: one at a time.
            super::one_at_a_time(first as libc::c_int);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn close_on_exec_from(first: libc::c_int) {
        super::one_at_a_time(first);
    }
}

/// Mark each open descriptor from `first` up to the table size (at most
/// 65536) close-on-exec.
fn one_at_a_time(first: libc::c_int) {
    // SAFETY: getdtablesize has no preconditions.
    let top = unsafe { libc::getdtablesize() }.clamp(0, 1 << 16);
    for fd in first..top {
        // SAFETY: F_GETFD/F_SETFD on any number: an fd that isn't open fails with EBADF.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}
