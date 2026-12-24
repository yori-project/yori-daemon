//! A terminal's program in its PTY: started, signalled as its process
//! group, and its cgroup's cap checked.

use super::capping::Program;
use super::output::{FIRST_WATCH, read_until_the_program_ends};
use super::ring::{RING_BYTES, Ring};
use super::{Descendants, Held, Holder, Out, spawn, sweep};
use crate::log::log;
use anyhow::{Context as _, Result};
use portable_pty::{PtySize, native_pty_system};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_proto::holder::{self as hp, ProcessCap};

impl Held {
    /// Read the PTY's live `termios` `ICANON` and `ECHO` flags. Returns `None`
    /// once the PTY master has been hung up or if the OS call fails.
    pub(super) fn input_mode(&self) -> Option<yori_proto::InputMode> {
        let master = self.master.lock().unwrap();
        let fd = master.as_ref()?.as_raw_fd()?;
        let mut termios: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is a valid open PTY master held under `self.master` lock,
        // and `termios` is a valid writable `libc::termios`.
        if unsafe { libc::tcgetattr(fd, &mut termios) } != 0 {
            return None;
        }
        let canon = (termios.c_lflag & libc::ICANON) != 0;
        let echo = (termios.c_lflag & libc::ECHO) != 0;
        Some(match (canon, echo) {
            (true, true) => yori_proto::InputMode::LineEcho,
            (true, false) => yori_proto::InputMode::NoEcho,
            (false, _) => yori_proto::InputMode::Raw,
        })
    }

    /// Send `signal` to the program's process group (it leads its own
    /// session, so the group is its pid) and to the program, if it hasn't
    /// been reaped. Under the lock the waiter reaps under, so the pid is
    /// still the program's (alive, or a zombie). False if it has ended.
    pub(super) fn signal(&self, signal: libc::c_int) -> bool {
        self.admission.lock().unwrap().revoke();
        let out = self.out.lock().unwrap();
        if out.reaped.is_some() {
            return false;
        }
        if let Ok(pid) = libc::pid_t::try_from(self.pid)
            && pid > 0
        {
            // SAFETY: kill has no memory effects; the pid is the program's (above).
            unsafe {
                libc::kill(-pid, signal);
                libc::kill(pid, signal);
            }
        }
        drop(out);
        true
    }
}

impl Held {
    /// A fork in its cgroup failed at its cap, seen now for the first time
    /// (and logged, once).
    pub(super) fn check_hit(&self) -> bool {
        let Some(cgroup) = &self.cgroup else { return false };
        if self.hit.load(Ordering::SeqCst) || !cgroup.hit() || self.hit.swap(true, Ordering::SeqCst) {
            return false;
        }
        let max = match &self.cap {
            ProcessCap::Cgroup { max } => max.to_string(),
            _ => "?".into(),
        };
        log!(
            self.log,
            "yori holder: terminal {} ({}) hit its process cap ({max}): starting more processes in it failed",
            self.id,
            self.name
        );
        true
    }

    pub(super) fn spawn(
        launch: spawn::Launch,
        descendants: Descendants,
        holder: &Holder,
        cancelled: &AtomicBool,
        claimant: u64,
    ) -> Result<Arc<Held>> {
        let spawn::Launch { id, name, command, program, size: (cols, rows) } = launch;
        let (capping, log) = (&holder.capping, holder.log.clone());
        let chat_files = holder.chat_files(descendants.token.as_deref(), &program)?;
        let (pair, slave) = open_terminal(cols, rows)?;
        let (cap, cgroup, before) = capping.for_program(Program::Terminal, id, &log);
        // Our own close-on-exec copies of the master for reading and
        // writing (not portable-pty's reader and writer: its writer types EOF
        // into the terminal when dropped), so hanging up is closing all three.
        let master_fd = pair.master.as_raw_fd().context("the terminal has no file descriptor")?;
        let (read_fd, write_fd) = (dup_cloexec(master_fd)?, dup_cloexec(master_fd)?);
        // Woken when the program has been waited for.
        let (woken, wake) = std::io::pipe().context("making a pipe")?;
        let started = spawn::spawn(&slave, program, before, holder.home.as_deref(), cancelled)
            .with_context(|| format!("starting {command}"));
        let spawn::SpawnedChild { mut child, cwd: started_in, handover } = match started {
            Ok(started) => started,
            Err(e) => {
                if let Some(cgroup) = &cgroup {
                    cgroup.remove();
                }
                return Err(e);
            }
        };
        drop(pair.slave);
        let pid = child.id();
        let (input, keys) = std::sync::mpsc::channel();
        let held = Arc::new(Held {
            id,
            name,
            command: hp::kept_command(command),
            pid,
            // Watched from 0 by the connection that spawned it (`FIRST_WATCH`).
            out: Mutex::new(Out {
                ring: Ring::new(RING_BYTES),
                reaped: None,
                exited: None,
                sent: Some((FIRST_WATCH, 0)),
                watches: FIRST_WATCH,
            }),
            changed: watch::channel(()).0,
            room: std::sync::Condvar::new(),
            input,
            admission: Mutex::default(),
            handover_process: Mutex::default(),
            written: AtomicU64::new(0),
            master: Mutex::new(Some(pair.master)),
            size: Mutex::new((cols, rows)),
            ending: Mutex::new(None),
            cap,
            cgroup,
            hit: AtomicBool::new(false),
            program: Mutex::new(None),
            folder: Mutex::new(None),
            started_in: started_in.into_os_string().into_string().ok().filter(|f| f.len() <= hp::MAX_FOLDER),
            token: descendants.token.clone(),
            chat_files,
            program_wanted: AtomicBool::new(false),
            held_back: AtomicU64::new(0),
            prober: holder.prober.clone(),
            log,
        });
        bind_handover_or_abort(&held, handover, claimant, &mut child)?;

        // Input on its own thread: a program that doesn't read its input
        // blocks only this thread. `None` (the hangup) closes its copy.
        // Each write is counted, and its daemon told (`Wrote`), so the
        // daemon bounds what waits here.
        held.start_writer(write_fd, keys)?;
        // The program is waited for on its own thread: a terminal is one
        // program, and it ends when the program does, even if something it
        // started still holds the PTY (so the PTY never says EOF). Then
        // everything carrying its token is ended too ([`sweep`]).
        let this = held.clone();
        std::thread::Builder::new().name(format!("yori holder wait {id}")).spawn(move || {
            // Wait for the exit without reaping (the pid stays the program's,
            // a zombie), then reap under the lock that signal senders take:
            // so nothing is ever signalled by a pid that is someone else's.
            if pid > 0 {
                let id: libc::id_t = pid;
                // SAFETY: a valid, writable siginfo_t; blocks until the child exits.
                let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
                // SAFETY: as above; WNOWAIT leaves the child to be reaped below.
                while unsafe { libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOWAIT) } != 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {}
            }
            {
                let mut out = this.out.lock().unwrap();
                // A signal is no exit code: reported as 1, as always.
                out.reaped = Some(child.wait().ok().map(|s| s.code().map_or(1, |c| c as u32)));
            }
            // Everything it started ends with it, before the exit is
            // reported; meanwhile their output is still read. First its
            // cgroup, which nothing in it can outrun (`cgroup.kill`), then,
            // for anything that left it (or with no cgroup), the token.
            let spare = descendants.spare.lock().unwrap().clone();
            if let Some(cgroup) = &this.cgroup {
                this.check_hit();
                let (ended, empty) = cgroup.end(&spare, sweep::GRACE);
                if ended > 0 {
                    log!(
                        this.log,
                        "yori holder: terminal {id}'s program ended; so did the {ended} process(es) in its cgroup"
                    );
                }
                if !empty {
                    log!(this.log, "yori holder: terminal {id}'s cgroup still had processes after it was killed");
                }
            }
            // Everything carrying its token or still in its session (it
            // led one of its own: the session id is its pid).
            let session = Some(sweep::Session::of_ended_program(pid));
            let ended = sweep::end(descendants.token.as_deref(), session, &spare);
            if ended > 0 {
                log!(this.log, "yori holder: terminal {id}'s program ended; so did {ended} process(es) it started");
            }
            this.program_ended(wake);
        })?;
        let this = held.clone();
        std::thread::Builder::new()
            .name(format!("yori holder pty {id}"))
            .spawn(move || read_until_the_program_ends(&this, read_fd, woken))?;
        // What it runs is read in a moment, even if it never prints.
        held.prober.started(&held);
        Ok(held)
    }

    fn program_ended(&self, mut wake: std::io::PipeWriter) {
        if let Some(files) = &self.chat_files
            && files.clear().is_err()
        {
            log!(self.log, "yori holder: could not clear chat recovery for terminal {}", self.id);
        }
        let _ = wake.write_all(b"x");
    }
}

fn bind_handover_or_abort(
    held: &Held,
    handover: Option<(yori_proto::holder::checked::HandoverOrigin, super::agent_handover::Intended)>,
    claimant: u64,
    child: &mut std::process::Child,
) -> Result<()> {
    let Some((origin, intended)) = handover else { return Ok(()) };
    if let Err(error) = held.bind_handover(claimant, origin, &intended) {
        let _ = child.kill();
        let _ = child.wait();
        if let Some(cgroup) = &held.cgroup {
            cgroup.remove();
        }
        return Err(error.context("binding the handover destination"));
    }
    Ok(())
}

fn open_terminal(cols: u16, rows: u16) -> Result<(portable_pty::PtyPair, std::path::PathBuf)> {
    let size = PtySize { cols, rows, pixel_width: 0, pixel_height: 0 };
    let pair = native_pty_system().openpty(size).context("opening a terminal")?;
    let slave = pair.master.tty_name().context("the terminal has no device path")?;
    Ok((pair, slave))
}

/// A close-on-exec copy of `fd`.
fn dup_cloexec(fd: std::os::fd::RawFd) -> Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: F_DUPFD_CLOEXEC on a descriptor we hold returns a new one or -1.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error()).context("copying the terminal's descriptor");
    }
    // SAFETY: `copy` is a new descriptor that nothing else owns.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(copy) })
}
