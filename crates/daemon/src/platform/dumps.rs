//! Core dumps (key hygiene): the daemon holds this home's
//! private key, so a crash of it must never write its memory to a core
//! file. [`no_core_dumps`] sets this process's `RLIMIT_CORE` soft limit to
//! 0; the processes it starts (its holders, and through them every
//! terminal's program) get back the limit it had before, so nobody's own
//! programs lose their core dumps ([`restore_in_child`]). On Linux it is
//! also made not dumpable (`PR_SET_DUMPABLE` 0): a piped `core_pattern`
//! (apport, systemd-coredump) ignores `RLIMIT_CORE`, but the kernel writes
//! no core of a process that isn't dumpable, and nothing of the same user
//! may ptrace it. That resets at exec, so holders and programs are as they
//! were. Its `/proc/<pid>/environ` and `fd/` become root's: the token sweep
//! reads programs', and skips what it can't; the app's smoke checks know
//! a daemon of their home by the pid its lock names holding that lock's
//! `flock` in `/proc/locks`.
//! macOS has `RLIMIT_CORE` only.

use std::sync::OnceLock;

/// The core limit the daemon had before [`no_core_dumps`].
static BEFORE: OnceLock<libc::rlimit> = OnceLock::new();

/// No core file is ever written for this process: its soft `RLIMIT_CORE`
/// is 0 (the hard limit is left, so a child can be given back the old soft
/// one). Why it failed, if it did.
pub fn no_core_dumps() -> Result<(), String> {
    let mut now = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit writes one rlimit into `now`.
    if unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut now) } != 0 {
        return Err(format!("reading RLIMIT_CORE failed: {}", std::io::Error::last_os_error()));
    }
    let _ = BEFORE.set(now);
    let none = libc::rlimit { rlim_cur: 0, rlim_max: now.rlim_max };
    // SAFETY: setrlimit reads one rlimit.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
        return Err(format!("setting RLIMIT_CORE to 0 failed: {}", std::io::Error::last_os_error()));
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: prctl with PR_SET_DUMPABLE takes plain integers.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            return Err(format!("making the daemon not dumpable failed: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// The soft core limit the daemon had before [`no_core_dumps`] (the one it
/// has, if that never changed it; `None`: unlimited), for a restart in
/// place to hand on: the next image starts with 0 ([`super::reexec`]).
pub fn soft_before() -> Option<u64> {
    let mut now = libc::rlimit { rlim_cur: libc::RLIM_INFINITY, rlim_max: libc::RLIM_INFINITY };
    let before = match BEFORE.get() {
        Some(b) => *b,
        // SAFETY: getrlimit writes one rlimit into `now`.
        None if unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut now) } == 0 => now,
        None => return Some(0),
    };
    (before.rlim_cur != libc::RLIM_INFINITY).then_some(before.rlim_cur as u64)
}

/// A daemon restarted in place: the soft core limit the first image had
/// (`None`: unlimited) is the one its holders get back, not the 0 it
/// inherited. Call it before [`no_core_dumps`].
pub fn had_soft(soft: Option<u64>) {
    let mut now = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit writes one rlimit into `now`.
    if unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut now) } != 0 {
        return;
    }
    let cur = soft.map_or(libc::RLIM_INFINITY, |s| s as libc::rlim_t);
    let cur = if now.rlim_max == libc::RLIM_INFINITY { cur } else { cur.min(now.rlim_max) };
    let _ = BEFORE.set(libc::rlimit { rlim_cur: cur, rlim_max: now.rlim_max });
}

/// In a child between fork and exec: the core limit the daemon had before
/// [`no_core_dumps`], if it changed it. Async-signal-safe: it only reads a
/// value set before the fork and makes one system call.
pub fn restore_in_child() {
    if let Some(before) = BEFORE.get() {
        // SAFETY: setrlimit reads one rlimit; errors leave the limit at 0,
        // which is safe.
        unsafe {
            libc::setrlimit(libc::RLIMIT_CORE, before);
        }
    }
}
