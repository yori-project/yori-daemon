//! The one way the daemon's crate and `yori`'s start a program. A child
//! inherits its parent's signal mask, and `yori daemon` blocks SIGINT in
//! every thread (it takes it only where it acts on it), so every program
//! started through [`new`] begins with no signal blocked, as any program
//! expects: a holder, the programs in its terminals, git and the hooks it
//! runs, an update. Clippy refuses `Command::new` in those two crates (each
//! one's `clippy.toml`), so a new one can't miss it. Other crates' (the
//! client's, the release's) start programs only for other `yori` commands
//! and the app, which block no signal.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt as _;

/// A command that runs `program` with no signal blocked, whatever the
/// thread that starts it blocks. For `tokio::process::Command`, convert
/// it (`From`).
pub fn new(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(clippy::disallowed_methods, reason = "the one place a command is made")]
    let mut command = std::process::Command::new(program);
    let empty = empty_set();
    // SAFETY: sigprocmask is async-signal-safe, and `empty` was made
    // before the fork.
    unsafe {
        command.pre_exec(move || match libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut()) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        });
    }
    command
}

/// The masks a child setup that sets signal actions back to their
/// defaults moves between, made before the fork: every signal blocked
/// while the parent's own handlers are still in place ([`new`] unblocked
/// them all as the setup began), so none runs one in the child, then none
/// once they are back to their defaults.
#[derive(Clone, Copy)]
pub(crate) struct Masks {
    all: libc::sigset_t,
    none: libc::sigset_t,
}

impl Masks {
    pub(crate) fn new() -> Masks {
        let mut all = std::mem::MaybeUninit::uninit();
        // SAFETY: sigfillset initialises the set.
        unsafe {
            libc::sigfillset(all.as_mut_ptr());
            Masks { all: all.assume_init(), none: empty_set() }
        }
    }

    /// Block every signal. Async-signal-safe.
    pub(crate) fn block_all(&self) {
        // SAFETY: a set made before the fork; the old mask isn't asked for.
        unsafe { libc::sigprocmask(libc::SIG_SETMASK, &self.all, std::ptr::null_mut()) };
    }

    /// Block none. Async-signal-safe.
    pub(crate) fn unblock_all(&self) {
        // SAFETY: as in `block_all`.
        unsafe { libc::sigprocmask(libc::SIG_SETMASK, &self.none, std::ptr::null_mut()) };
    }
}

/// The set holding no signal.
fn empty_set() -> libc::sigset_t {
    let mut set = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: sigemptyset initialises the set.
    unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        set.assume_init()
    }
}
