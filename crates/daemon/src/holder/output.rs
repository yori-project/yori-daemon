//! A terminal's output: read from its PTY into its ring, and pumped to the
//! daemon watching it under flow control, never overwriting what a watch
//! hasn't been sent.

use super::ring::RING_BYTES;
use super::{Held, Out};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, FromHolder};

/// A daemon watching a terminal's output, for flow control. Dropped when
/// its pump ends or is stopped (the connection went): the program may
/// then run ahead of it again.
pub(super) struct Watching {
    held: Arc<Held>,
    watch: u64,
}

/// The watch every terminal starts with ([`Held::spawn`]), from offset 0:
/// held for the connection that spawned it until that daemon's own
/// `Watch` replaces it, so not one byte of the program's first output can
/// be overwritten before the daemon watches.
pub(super) const FIRST_WATCH: u64 = 1;

/// The longest a daemon that connects holds back the terminals it found
/// without watching them (see `serve_claimed`): a planned
/// restart's new daemon watches each within milliseconds, and releases at
/// once each one it can't show (`Release`). Only a daemon that hangs
/// waits this out: a safety net, not a deadline. 30 s (`adopt_hold` in
/// [`yori_proto::timers`]).
pub fn adopt_hold() -> Duration {
    yori_proto::timers::get().adopt_hold
}

impl Watching {
    /// The connection that spawned `held` holds its first watch
    /// ([`FIRST_WATCH`]) until it watches, forgets it or goes: dropping
    /// this lets the program run ahead again, so it never waits forever.
    pub(super) fn spawned(held: &Arc<Held>) -> Watching {
        Watching { held: held.clone(), watch: FIRST_WATCH }
    }

    pub(super) fn start(held: &Arc<Held>, from: u64) -> Watching {
        let mut out = held.out.lock().unwrap();
        out.watches += 1;
        let watch = out.watches;
        let from = from.clamp(out.ring.start(), out.ring.end());
        out.sent = Some((watch, from));
        drop(out);
        held.room.notify_all();
        Watching { held: held.clone(), watch }
    }

    /// Everything before `offset` was handed to the daemon's connection.
    fn sent(&self, offset: u64) {
        let mut out = self.held.out.lock().unwrap();
        if let Some((watch, _)) = out.sent
            && watch == self.watch
        {
            out.sent = Some((watch, offset));
        }
        drop(out);
        self.held.room.notify_all();
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        let mut out = self.held.out.lock().unwrap();
        if out.sent.is_some_and(|(watch, _)| watch == self.watch) {
            out.sent = None;
        }
        drop(out);
        self.held.room.notify_all();
    }
}

/// Send `t`'s output from `from` on, then live, then its exit. While it
/// runs, the program can't get more than [`RING_BYTES`] ahead of what was
/// sent ([`Watching`]): a live daemon never misses output. Only bytes older
/// than the ring when the watch starts (a daemon that was away) can be
/// gone; then the first `Output` starts later than asked, and the daemon
/// sees the gap. It is told too how much more of the program's input has
/// been written to the PTY since `written` (`Wrote`), and the terminal's
/// foreground program and its folder when the watch starts and whenever
/// they change.
pub(super) async fn pump(
    t: Arc<Held>,
    from: u64,
    out: mpsc::Sender<FromHolder>,
    first: Option<Watching>,
    written: u64,
) {
    let watching = Watching::start(&t, from);
    // Only now that this watch holds the program back: the first one
    // (`Watching::spawned`) goes without a moment of free running.
    drop(first);
    let mut changed = t.changed.subscribe();
    let mut at = from;
    let mut told = written;
    // What it was told the program is: nothing yet, so it is told once
    // whatever it is (none too), and a daemon that watches again (the
    // terminal was unreachable) never keeps what it had before.
    let mut program: Option<Option<yori_proto::Program>> = None;
    let mut folder: Option<Option<String>> = None;
    let mut mode: Option<yori_proto::InputMode> = None;
    loop {
        changed.borrow_and_update();
        if tell_what_runs(&t, &out, &mut program, &mut folder).await.is_err() {
            return;
        }
        if tell_input_mode(&t, &out, &mut mode).await.is_err() {
            return;
        }
        let (start, bytes, exited) = {
            let o = t.out.lock().unwrap();
            let (start, bytes) = o.ring.read_from(at, hp::MAX_OUTPUT);
            (start, bytes, o.exited)
        };
        // Read after the change was marked seen: a write after this marks
        // it again, so none goes untold.
        let written = t.written.load(Ordering::Acquire);
        if written > told {
            if out.send(FromHolder::Wrote { id: t.id, bytes: written - told }).await.is_err() {
                return;
            }
            told = written;
        }
        if !bytes.is_empty() {
            let bulk = bytes.len() == hp::MAX_OUTPUT;
            at = start + bytes.len() as u64;
            if out.send(FromHolder::Output { id: t.id, at: start, bytes }).await.is_err() {
                return;
            }
            watching.sent(at);
            if bulk {
                // Let interactive sibling terminals pump before taking another full chunk.
                tokio::task::yield_now().await;
            }
            continue;
        }
        if let Some(code) = exited {
            let _ = out.send(FromHolder::Exited { id: t.id, code }).await;
            return;
        }
        if changed.changed().await.is_err() {
            return;
        }
    }
}

/// Tell the daemon `t`'s foreground program and its folder, each if it
/// isn't what it was told last (`program`, `folder`: nothing told yet,
/// so it is told once whatever it is). An error: the connection is gone.
async fn tell_what_runs(
    t: &Held,
    out: &mpsc::Sender<FromHolder>,
    program: &mut Option<Option<yori_proto::Program>>,
    folder: &mut Option<Option<String>>,
) -> Result<(), mpsc::error::SendError<FromHolder>> {
    let now = t.program.lock().unwrap().clone();
    if program.as_ref() != Some(&now) {
        *program = Some(now.clone());
        out.send(FromHolder::Program { id: t.id, program: now }).await?;
    }
    let now = t.folder.lock().unwrap().clone();
    if folder.as_ref() != Some(&now) {
        *folder = Some(now.clone());
        out.send(FromHolder::Folder { id: t.id, folder: now }).await?;
    }
    Ok(())
}

/// Tell the daemon `t`'s PTY input mode whenever it changes (probed right
/// before each output chunk or write ack so `NoEcho` arrives before or with a
/// password prompt).
async fn tell_input_mode(
    t: &Held,
    out: &mpsc::Sender<FromHolder>,
    last: &mut Option<yori_proto::InputMode>,
) -> Result<(), mpsc::error::SendError<FromHolder>> {
    let Some(now) = t.input_mode() else { return Ok(()) };
    if *last != Some(now) {
        *last = Some(now);
        out.send(FromHolder::InputMode { id: t.id, mode: now }).await?;
    }
    Ok(())
}

/// Read `t`'s PTY into its ring until its program has been waited for and
/// everything carrying its token has ended (`woken`), then read what is
/// still buffered, report the exit, and hang up the PTY: close every copy
/// of the master, so whatever is left holding the PTY (a process that
/// cleared its environment) gets a hangup (SIGHUP, if it is its
/// controlling terminal) and EOF.
pub(super) fn read_until_the_program_ends(t: &Arc<Held>, pty: std::os::fd::OwnedFd, woken: std::io::PipeReader) {
    use std::os::fd::AsRawFd as _;
    let (fd, wake) = (pty.as_raw_fd(), woken.as_raw_fd());
    let mut buf = [0u8; 16 * 1024];
    // One read; false at EOF (or EIO, once nothing holds the PTY).
    let mut read_once = |t: &Arc<Held>| -> bool {
        // SAFETY: `buf` is valid for its length; `fd` is ours, open until `pty` drops.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        match n {
            n if n > 0 => {
                push_output(t, &buf[..n as usize]);
                t.prober.wake(t);
                true
            }
            0 => false,
            _ => retryable_read_error(),
        }
    };
    let mut eof = false;
    loop {
        let mut fds = [
            libc::pollfd { fd: if eof { -1 } else { fd }, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: wake, events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: two valid pollfds (a negative fd is ignored); blocks until one is ready.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if fds[0].revents != 0 {
            eof = !read_once(t);
            continue; // output first, then the exit
        }
        if fds[1].revents != 0 {
            break;
        }
    }
    // The program has ended: what it wrote and nobody read yet is still
    // its output. Read until nothing more is ready (or EOF).
    while !eof {
        let mut ready = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd; timeout 0 returns at once.
        let n = unsafe { libc::poll(&mut ready, 1, 0) };
        if n <= 0 || ready.revents & libc::POLLIN == 0 {
            break;
        }
        eof = !read_once(t);
    }
    // Everything in its cgroup has ended (the waiter saw to that): remove
    // it before the exit is reported.
    if let Some(cgroup) = &t.cgroup {
        cgroup.remove();
    }
    {
        let mut out = t.out.lock().unwrap();
        out.exited = Some(out.reaped.unwrap_or(None));
    }
    t.changed.send_replace(());
    // The hangup: the master, the input copy and this one.
    drop(t.master.lock().unwrap().take());
    let _ = t.input.send(None);
    drop(pty);
}

fn retryable_read_error() -> bool {
    matches!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock)
}

/// Append output to `t`'s ring. Flow control: never overwrite what a
/// watching daemon hasn't been sent; wait for it instead.
fn push_output(t: &Held, bytes: &[u8]) {
    let mut out = t.out.lock().unwrap();
    let n = bytes.len() as u64;
    let room = |o: &Out| o.sent.is_none_or(|(_, sent)| o.ring.end() + n <= sent + RING_BYTES as u64);
    if !room(&out) {
        t.held_back.fetch_add(1, Ordering::Relaxed);
    }
    while !room(&out) {
        out = t.room.wait(out).unwrap();
    }
    out.ring.push(bytes);
    drop(out);
    t.changed.send_replace(());
}
