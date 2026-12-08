//! macOS: a process held by a kqueue registration for its exit, made before
//! the last check that it is the daemon, with its start time. There is no
//! pidfd: just before the signal the queue is read without blocking and the
//! start time compared again, and the moment left between that and `kill`
//! is the one the holders' sweep accepts too.

use super::Signalled;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::net::UnixStream;
use yori_daemon::holder::sweep;

/// A process, by a kqueue watching for its exit.
pub struct Handle {
    kqueue: AsyncFd<OwnedFd>,
    pid: u32,
    /// When it started, as the OS counts it: another process given its pid
    /// started later.
    started: u64,
    /// Its exit was read from the queue.
    exited: AtomicBool,
}

/// No pidfd here: the process is held by its pid.
pub fn of_listener(_stream: &UnixStream) -> std::io::Result<Option<Handle>> {
    Ok(None)
}

/// A kqueue watching for process `pid`'s exit; `None` if it has exited.
pub fn of_pid(pid: u32) -> std::io::Result<Option<Handle>> {
    // SAFETY: kqueue takes nothing and returns a new descriptor or -1.
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a new descriptor kqueue just gave us, owned by nothing else.
    let kq = unsafe { OwnedFd::from_raw_fd(kq) };
    let change = libc::kevent {
        ident: usize::try_from(pid).map_err(std::io::Error::other)?,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: one change for a queue we own; no events asked back.
    let added = unsafe { libc::kevent(kq.as_raw_fd(), &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
    if added < 0 {
        let e = std::io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ESRCH) { Ok(None) } else { Err(e) };
    }
    let Some(started) = sweep::started(pid) else { return Ok(None) };
    // SAFETY: the `AsyncFd` owns the descriptor it watches (an `OwnedFd`),
    // so it stays open, and the same queue, while it lives.
    let kqueue = unsafe { AsyncFd::register_with_interest(kq, Interest::READABLE) };
    let kqueue = kqueue.map_err(std::io::Error::from)?;
    Ok(Some(Handle { kqueue, pid, started, exited: AtomicBool::new(false) }))
}

impl Handle {
    /// Send it SIGINT, unless the queue says it exited or its pid is another
    /// process's now. A start time that can't be read, of a process the
    /// queue hasn't seen exit, is a failure: nothing is sent.
    pub fn signal(&self) -> Signalled {
        if self.has_exited() {
            return Signalled::Gone;
        }
        let started = sweep::started(self.pid);
        // Read before anything else can set it: why the start time wasn't.
        let unread = std::io::Error::last_os_error();
        match started {
            Some(started) if started == self.started => self.interrupt(),
            Some(_) => Signalled::Gone,
            None if self.has_exited() || unread.raw_os_error() == Some(libc::ESRCH) => Signalled::Gone,
            None => Signalled::Failed(unread),
        }
    }

    /// `kill` it with SIGINT, its start time just checked.
    fn interrupt(&self) -> Signalled {
        let Ok(pid) = libc::pid_t::try_from(self.pid) else {
            return Signalled::Failed(std::io::Error::from_raw_os_error(libc::ESRCH));
        };
        // SAFETY: kill has no memory effects; the pid was just checked.
        Signalled::of(i64::from(unsafe { libc::kill(pid, libc::SIGINT) }))
    }

    /// Once its exit is in the queue.
    pub async fn exited(&self) -> std::io::Result<()> {
        loop {
            if self.has_exited() {
                return Ok(());
            }
            self.kqueue.readable().await?.clear_ready();
        }
    }

    /// Whether its exit was read from the queue, now or before, without
    /// blocking.
    fn has_exited(&self) -> bool {
        if self.exited.load(Ordering::Relaxed) {
            return true;
        }
        // SAFETY: a zeroed plain-data struct for kevent to fill.
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        let now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: no changes; room for one event; a zero timeout.
        let got = unsafe { libc::kevent(self.kqueue.as_raw_fd(), std::ptr::null(), 0, &mut event, 1, &now) };
        if got > 0 && event.fflags & libc::NOTE_EXIT != 0 {
            self.exited.store(true, Ordering::Relaxed);
        }
        self.exited.load(Ordering::Relaxed)
    }
}
