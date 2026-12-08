//! Execs (holder protocol revision 5): a command run without
//! a terminal, its stdout and stderr read through pipes and sent to the
//! daemon that started it, at most [`MAX_EXEC_OUTPUT`] of each (the rest
//! is read and dropped, so the command never waits on a full pipe).
//!
//! An exec is capped and ended exactly as a terminal's program is: its own
//! cgroup (`exec-<id>-…`, at the holder's process cap) or `RLIMIT_NPROC`;
//! when it exits, or is ended, everything in its cgroup ends, then
//! everything carrying its token or still in its session ([`sweep`]), and
//! only then is its end reported. It belongs to the daemon connection that
//! started it: when that connection ends (its daemon went, by a crash or a
//! handover), the exec is ended too, so nothing it started outlives the
//! daemon that asked for it.

use super::{Descendants, Holder, Program, kill_grace, spawn, sweep};
use crate::TaskGuard;
use crate::log::{Log, log};
use crate::platform::limits::TerminalCgroup;
use anyhow::{Context as _, Result};
use std::io::Write as _;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{mpsc, watch};
use yori_proto::MAX_EXEC_OUTPUT;
use yori_proto::holder::{self as hp, FromHolder};

/// One exec in a holder.
pub(super) struct Exec {
    pub id: u64,
    pub pid: u32,
    /// The daemon connection that started it (numbered by the holder): it
    /// ends when that connection does.
    pub conn: u64,
    /// It has been waited for: from then on its pid may be someone else's,
    /// so it is never signalled. Signals are sent under this lock.
    reaped: Mutex<bool>,
    /// Bumped once it has been waited for.
    changed: watch::Sender<()>,
    /// Bytes for its stdin; `None` closes it.
    input: std::sync::mpsc::Sender<Option<Vec<u8>>>,
    /// Ending it ([`end`]), once asked.
    ending: Mutex<Option<TaskGuard>>,
}

impl Exec {
    /// More of its input.
    pub fn input(&self, bytes: Vec<u8>) {
        let _ = self.input.send(Some(bytes));
    }

    /// Its input is all sent: close its stdin.
    pub fn end_input(&self) {
        let _ = self.input.send(None);
    }

    /// End it (once): hangup, terminate, kill, as a terminal is ended; then
    /// everything it started, as after any exit.
    pub fn kill(self: &Arc<Self>) {
        let mut ending = self.ending.lock().unwrap();
        if ending.is_none() {
            *ending = Some(TaskGuard::spawn(end(self.clone())));
        }
    }

    /// Send `signal` to its process group (it leads a session of its own,
    /// whose group is its pid) and to it, unless it has been waited for.
    /// False if it has.
    fn signal(&self, signal: libc::c_int) -> bool {
        let reaped = self.reaped.lock().unwrap();
        if *reaped {
            return false;
        }
        if let Ok(pid) = libc::pid_t::try_from(self.pid)
            && pid > 0
        {
            // SAFETY: kill has no memory effects; the pid is the exec's (above).
            unsafe {
                libc::kill(-pid, signal);
                libc::kill(pid, signal);
            }
        }
        true
    }
}

/// End `e`: hangup, then (if it still runs after [`kill_grace`]) SIGTERM,
/// then SIGKILL, waiting for the exit itself, never longer.
async fn end(e: Arc<Exec>) {
    let mut changed = e.changed.subscribe();
    for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGKILL] {
        if !e.signal(signal) {
            return;
        }
        if signal != libc::SIGKILL {
            let _ = tokio::time::timeout(kill_grace(), changed.wait_for(|_| *e.reaped.lock().unwrap())).await;
        }
    }
}

/// Start exec `id` for daemon connection `conn` in `holder`, its output and
/// end sent on `out`, and put it in the holder's execs. Blocking: run it
/// off the async threads. Returns it and what `Started` says.
pub(super) fn spawn(
    id: u64,
    conn: u64,
    program: spawn::ExecProgram,
    stdin: bool,
    descendants: Descendants,
    holder: &Arc<Holder>,
    out: mpsc::Sender<FromHolder>,
) -> Result<(Arc<Exec>, hp::Started)> {
    let log = holder.log.clone();
    let (_, cgroup, before) = holder.capping.for_program(Program::Exec, id, &log);
    let (out_r, out_w) = std::io::pipe().context("making a pipe")?;
    let (err_r, err_w) = std::io::pipe().context("making a pipe")?;
    let (input_r, input_w) = if stdin {
        let (r, w) = std::io::pipe().context("making a pipe")?;
        (std::process::Stdio::from(r), Some(w))
    } else {
        (std::process::Stdio::null(), None)
    };
    // Woken once the exec and everything it started have ended, so its
    // output is read to the end even if something escaped with a pipe.
    let (woken, wake) = std::io::pipe().context("making a pipe")?;
    let started = spawn::spawn_exec(program, before, (input_r, out_w.into(), err_w.into()));
    let mut child = match started {
        Ok(child) => child,
        Err(e) => {
            if let Some(cgroup) = &cgroup {
                cgroup.remove();
            }
            return Err(e);
        }
    };
    let pid = child.id();
    let (input, keys) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    let exec = Arc::new(Exec {
        id,
        pid,
        conn,
        reaped: Mutex::new(false),
        changed: watch::channel(()).0,
        input,
        ending: Mutex::new(None),
    });
    let reply = hp::Started {
        id,
        pid,
        started: sweep::Session::of_program(pid).started,
        cgroup: cgroup.as_ref().map(|c| c.dir().to_string_lossy().into_owned()),
    };
    // In the holder's execs before anything can end it (and take it out).
    holder.execs.lock().unwrap().insert(id, exec.clone());

    if let Some(writer) = input_w {
        // Its own thread: a command that doesn't read its input blocks only it.
        std::thread::Builder::new().name(format!("yori holder exec input {id}")).spawn(move || {
            let mut writer = writer;
            while let Ok(Some(bytes)) = keys.recv() {
                if writer.write_all(&bytes).is_err() {
                    return;
                }
            }
        })?;
    }
    let woken: OwnedFd = woken.into();
    let read = |stderr: bool, pipe: std::io::PipeReader, woken: &OwnedFd| -> Result<_> {
        let (out, cut, wake) = (out.clone(), Arc::new(AtomicBool::new(false)), woken.try_clone()?);
        let flag = cut.clone();
        let thread = std::thread::Builder::new()
            .name(format!("yori holder exec {} {id}", if stderr { "stderr" } else { "stdout" }))
            .spawn(move || read_output(id, stderr, pipe.into(), wake, &out, &flag))?;
        Ok((thread, cut))
    };
    let (stdout, stdout_cut) = read(false, out_r, &woken)?;
    let (stderr, stderr_cut) = read(true, err_r, &woken)?;
    drop(woken);
    let (this, holder, cgroup) = (exec.clone(), Arc::downgrade(holder), cgroup);
    std::thread::Builder::new().name(format!("yori holder exec wait {id}")).spawn(move || {
        let (code, signal) = wait(&this, &mut child);
        let spare = descendants.spare.lock().unwrap().clone();
        end_what_it_started(&this, cgroup.as_ref(), &descendants, &spare, &log);
        let mut wake = wake;
        let _ = wake.write_all(b"x");
        let _ = stdout.join();
        let _ = stderr.join();
        if let Some(cgroup) = &cgroup {
            cgroup.remove();
        }
        ended(&holder, id);
        let (stdout_cut, stderr_cut) = (stdout_cut.load(Ordering::SeqCst), stderr_cut.load(Ordering::SeqCst));
        let _ = out.blocking_send(FromHolder::ExecEnded { id, code, signal, stdout_cut, stderr_cut });
    })?;
    Ok((exec, reply))
}

/// Wait for `e` to exit without reaping it (its pid stays its own, a
/// zombie), then reap it under the lock signals are sent under: its exit
/// code, or the signal that ended it.
fn wait(e: &Exec, child: &mut std::process::Child) -> (Option<u32>, Option<u32>) {
    use std::os::unix::process::ExitStatusExt as _;
    if e.pid > 0 {
        let id: libc::id_t = e.pid;
        // SAFETY: a valid, writable siginfo_t; blocks until the child exits.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: as above; WNOWAIT leaves the child to be reaped below.
        while unsafe { libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOWAIT) } != 0
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
        {}
    }
    let status = {
        let mut reaped = e.reaped.lock().unwrap();
        let status = child.wait().ok();
        *reaped = true;
        status
    };
    e.changed.send_replace(());
    match status {
        Some(s) => (s.code().map(|c| c as u32), s.signal().map(|n| n as u32)),
        None => (None, None),
    }
}

/// Everything `e` started ends with it, as a terminal's does: its cgroup
/// first (which nothing in it can outrun), then whatever carries its token
/// or is still in its session.
fn end_what_it_started(e: &Exec, cgroup: Option<&TerminalCgroup>, d: &Descendants, spare: &[u32], log: &Log) {
    let id = e.id;
    if let Some(cgroup) = cgroup {
        let (ended, empty) = cgroup.end(spare, sweep::GRACE);
        if ended > 0 {
            log!(log, "yori holder: exec {id} ended; so did the {ended} process(es) in its cgroup");
        }
        if !empty {
            log!(log, "yori holder: exec {id}'s cgroup still had processes after it was killed");
        }
    }
    let session = Some(sweep::Session::of_ended_program(e.pid));
    let ended = sweep::end(d.token.as_deref(), session, spare);
    if ended > 0 {
        log!(log, "yori holder: exec {id} ended; so did {ended} process(es) it started");
    }
}

/// Exec `id` has ended: out of the holder's execs (and, if its daemon has
/// gone and nothing else runs, the holder is done).
fn ended(holder: &Weak<Holder>, id: u64) {
    if let Some(holder) = holder.upgrade() {
        holder.execs.lock().unwrap().remove(&id);
        holder.settle();
    }
}

/// Read one of exec `id`'s outputs until its end (EOF), or until `woken`
/// says the exec and everything it started have ended (then what is
/// still buffered): send at most [`MAX_EXEC_OUTPUT`] of it, in pieces of
/// at most [`hp::MAX_OUTPUT`], and drop the rest, saying so in `cut`.
fn read_output(id: u64, stderr: bool, pipe: OwnedFd, woken: OwnedFd, out: &mpsc::Sender<FromHolder>, cut: &AtomicBool) {
    let (fd, wake) = (pipe.as_raw_fd(), woken.as_raw_fd());
    let mut buf = vec![0u8; hp::MAX_OUTPUT];
    let mut sent = 0usize;
    // One read: false at EOF (or an error other than an interruption).
    let mut read_once = || -> bool {
        // SAFETY: `buf` is valid for its length; `fd` is ours, open until `pipe` drops.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            return std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
        }
        let n = n as usize;
        if n == 0 {
            return false;
        }
        let take = n.min(MAX_EXEC_OUTPUT - sent);
        if take < n {
            cut.store(true, Ordering::SeqCst);
        }
        if take > 0 {
            sent += take;
            // A connection that is gone takes nothing; the output is still read.
            let _ = out.blocking_send(FromHolder::ExecOutput { id, stderr, bytes: buf[..take].to_vec() });
        }
        true
    };
    loop {
        let mut fds = [
            libc::pollfd { fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: wake, events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: two valid pollfds; blocks until one is ready.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if fds[0].revents != 0 {
            if !read_once() {
                return;
            }
            continue; // output first, then the end
        }
        if fds[1].revents != 0 {
            break;
        }
    }
    // It has ended, but something that escaped holds the pipe: what is
    // buffered is still its output.
    loop {
        let mut ready = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd; timeout 0 returns at once.
        let n = unsafe { libc::poll(&mut ready, 1, 0) };
        if n <= 0 || ready.revents & libc::POLLIN == 0 || !read_once() {
            return;
        }
    }
}
