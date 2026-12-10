//! SIGINT, the clean stop of `yori daemon`: `yori stop` sends one, and so
//! does Ctrl-C at a daemon run in a terminal. The daemon blocks it in every
//! thread before its runtime starts one ([`block_sigint`]), so it never
//! takes the default action, which would end the daemon at once, its
//! socket left behind and the other machines untold. One thread of its own
//! takes each from the kernel with `sigwait` and keeps it until the daemon
//! asks ([`Interrupts::next`]), which it does only where it acts on it.
//!
//! A restart in place ends that thread, so it is parked before the exec
//! ([`Interrupts::across_exec`]): a SIGINT it took that the daemon hasn't
//! acted on is handed to the next image in what the exec carries, and one
//! that comes meanwhile stays pending across the exec (on macOS, untested,
//! only if it is pending on the thread that execs). Either way the next
//! image stops. Every program the daemon starts gets no signal blocked
//! (`yori_daemon::platform::command`).

use std::future::Future;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use tokio::sync::Notify;

/// Set SIGINT back to its default action, so it can be pending even if
/// whatever started this process ignored it, and block it in the calling
/// thread, and so in every thread it starts from now on. `yori daemon`
/// calls it first, before its runtime starts any thread.
pub fn block_sigint() -> io::Result<()> {
    // SAFETY: the default action, set before anything here handles SIGINT.
    if unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    let set = sigint_set();
    // SAFETY: a valid set; the old mask isn't asked for.
    let failed = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    match failed {
        0 => Ok(()),
        errno => Err(io::Error::from_raw_os_error(errno)),
    }
}

/// The SIGINTs sent to this process, blocked in every thread
/// ([`block_sigint`]), each taken by the thread this starts and kept for
/// [`Interrupts::next`].
pub(super) struct Interrupts {
    shared: Arc<Shared>,
    /// The thread that started watching, the only one a restart in place
    /// may exec on.
    watcher: Thread,
    /// The taking thread, as it named itself.
    taker: Thread,
    /// Kept, never joined, so the thread [`Interrupts::taker`] names stays
    /// valid to signal.
    _taking: std::thread::JoinHandle<()>,
}

/// A thread, as `pthread_self` names it: a number on some C libraries, a
/// pointer on others (musl), only signalled and compared.
#[derive(Clone, Copy)]
struct Thread(libc::pthread_t);

// SAFETY: it names a thread and is never dereferenced; `pthread_kill` and
// `pthread_equal` take it from any thread.
unsafe impl Send for Thread {}
// SAFETY: as for `Send`: it is only ever copied.
unsafe impl Sync for Thread {}

impl Thread {
    fn this() -> Thread {
        // SAFETY: pthread_self has no preconditions.
        Thread(unsafe { libc::pthread_self() })
    }

    fn is_this(self) -> bool {
        // SAFETY: both name threads; neither is dereferenced.
        unsafe { libc::pthread_equal(self.0, libc::pthread_self()) != 0 }
    }
}

/// What the taking thread and the daemon share.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// The taker's state changed.
    changed: Condvar,
    /// A SIGINT was taken.
    taken: Notify,
}

#[derive(Default)]
struct State {
    /// A SIGINT taken that the daemon hasn't acted on yet.
    taken: bool,
    taker: Taker,
}

/// Where the taking thread is.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Taker {
    /// Taking each SIGINT as it comes.
    #[default]
    Taking,
    /// Asked to stop taking them, for an exec: woken by a SIGINT sent to
    /// it alone.
    Parking,
    /// Taking none until the exec has failed.
    Parked,
}

impl Interrupts {
    /// Start taking SIGINTs, on the thread a restart in place will exec on;
    /// one already pending comes first.
    pub(super) fn watch() -> io::Result<Interrupts> {
        let shared = Arc::new(Shared::default());
        let (shared_with_taker, (named, name)) = (shared.clone(), std::sync::mpsc::sync_channel(1));
        let taking = std::thread::Builder::new().name("sigint".into()).spawn(move || {
            let _ = named.send(Thread::this());
            take_each(&shared_with_taker);
        })?;
        let taker = name.recv().map_err(|_| io::Error::other("the SIGINT taker ended as it started"))?;
        Ok(Interrupts { shared, watcher: Thread::this(), taker, _taking: taking })
    }

    /// Keep a SIGINT the image before took and handed over across a
    /// restart in place, as if this one had taken it.
    pub(super) fn keep_handed_over(&self) {
        self.shared.lock().taken = true;
        self.shared.taken.notify_one();
    }

    /// The next SIGINT. Cancel-safe: one taken while nothing waits is kept
    /// for the next call.
    pub(super) async fn next(&mut self) {
        loop {
            // A SIGINT taken after this look stores a permit, so the wait
            // below ends at once.
            if std::mem::take(&mut self.shared.lock().taken) {
                return;
            }
            self.shared.taken.notified().await;
        }
    }

    /// What `work` comes to, unless a SIGINT comes first: then `None`, and
    /// `work` is dropped where it was.
    pub(super) async fn first<T>(
        &mut self,
        work: impl Future<Output = anyhow::Result<T>>,
    ) -> anyhow::Result<Option<T>> {
        tokio::select! {
            done = work => done.map(Some),
            () = self.next() => {
                eprintln!("yori: stopped by SIGINT before serving");
                Ok(None)
            }
        }
    }

    /// Run `exec`, which returns only if the exec failed, with the taker
    /// parked, so no SIGINT is taken by a thread the exec ends. `exec` is
    /// told whether a SIGINT was taken that the daemon hasn't acted on, to
    /// hand to the next image; one that comes meanwhile stays pending. If
    /// the exec fails, both are taken here as usual. It must run on the thread that watched ([`Interrupts::watch`]):
    /// some systems (macOS) keep a pending signal across an exec only on the
    /// thread that execs.
    pub(super) fn across_exec<T>(&self, exec: impl FnOnce(bool) -> T) -> T {
        assert!(self.watcher.is_this(), "a restart in place must exec on the thread that watches for SIGINT");
        self.park_taker();
        let taken = self.shared.lock().taken;
        let failed = exec(taken);
        self.shared.lock().taker = Taker::Taking;
        self.shared.changed.notify_all();
        failed
    }

    /// Wake the taker with a SIGINT of its own, and wait until it parks.
    /// The wake is sent with the state locked, so when the taker sees it
    /// is asked to park, its wake is pending or taken already.
    fn park_taker(&self) {
        let mut state = self.shared.lock();
        state.taker = Taker::Parking;
        // SAFETY: the taker's thread is never joined, so it is still valid.
        let woken = unsafe { libc::pthread_kill(self.taker.0, libc::SIGINT) };
        assert_eq!(woken, 0, "waking the SIGINT taker: {}", io::Error::from_raw_os_error(woken));
        while state.taker != Taker::Parked {
            state = self.shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The taking thread: each SIGINT, kept for [`Interrupts::next`], until
/// it is asked to park.
fn take_each(shared: &Shared) {
    loop {
        take_one();
        let mut state = shared.lock();
        if state.taker == Taker::Parking {
            state = park(shared, state);
            drop(state);
            continue;
        }
        state.taken = true;
        drop(state);
        shared.taken.notify_one();
    }
}

/// Wait until a SIGINT is taken, through whatever else ends a wait.
fn take_one() {
    let set = sigint_set();
    loop {
        let mut signal = 0;
        // SAFETY: a valid set, blocked in this thread as in every other.
        let returned = unsafe { libc::sigwait(&set, &mut signal) };
        let failed = match returned {
            0 => None,
            // musl says why in errno; the others return it.
            -1 => Some(io::Error::last_os_error()),
            errno => Some(io::Error::from_raw_os_error(errno)),
        };
        match took_sigint(failed, signal) {
            Ok(true) => return,
            Ok(false) => continue,
            Err(e) => panic!("waiting for SIGINT: {e}"),
        }
    }
}

/// Whether a `sigwait` for SIGINT alone that `failed` (or not) and set
/// `signal` took one. macOS ends it with no error and no signal when a
/// signal this thread handles interrupts it, as an interrupted wait is
/// elsewhere: neither is a SIGINT.
fn took_sigint(failed: Option<io::Error>, signal: libc::c_int) -> io::Result<bool> {
    match failed {
        None => Ok(signal == libc::SIGINT),
        Some(e) if e.kind() == io::ErrorKind::Interrupted => Ok(false),
        Some(e) => Err(e),
    }
}

/// Park the taker until the exec it was asked to park for has failed.
/// It took its own wake, or a SIGINT sent to the process with its wake
/// still pending: either way a SIGINT still pending means one was sent,
/// which the exec hands to the next image.
fn park<'a>(shared: &'a Shared, mut state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
    if sigint_pending() {
        state.taken = true;
    }
    state.taker = Taker::Parked;
    shared.changed.notify_all();
    while state.taker != Taker::Taking {
        state = shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
    }
    state
}

/// Whether a SIGINT is pending for this thread or the process.
fn sigint_pending() -> bool {
    let mut pending = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: sigpending fills the set it is given.
    unsafe {
        libc::sigpending(pending.as_mut_ptr());
        libc::sigismember(pending.as_ptr(), libc::SIGINT) == 1
    }
}

/// The set holding SIGINT alone.
fn sigint_set() -> libc::sigset_t {
    let mut set = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: sigemptyset initialises the set, then SIGINT is added to it.
    unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        libc::sigaddset(set.as_mut_ptr(), libc::SIGINT);
        set.assume_init()
    }
}

#[cfg(test)]
mod tests {
    use super::took_sigint;
    use std::io;

    /// Only a SIGINT is a stop: a wait another signal interrupted, with no
    /// error and no signal (macOS) or with `EINTR`, is not; any other
    /// failure is one.
    #[test]
    fn only_a_sigint_taken_is_a_stop() {
        assert!(took_sigint(None, libc::SIGINT).unwrap());
        assert!(!took_sigint(None, 0).unwrap());
        assert!(!took_sigint(None, libc::SIGCHLD).unwrap());
        assert!(!took_sigint(Some(io::Error::from_raw_os_error(libc::EINTR)), 0).unwrap());
        assert!(took_sigint(Some(io::Error::from_raw_os_error(libc::EINVAL)), 0).is_err());
    }
}
