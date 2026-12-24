//! Each window's process: `yori` started in a PTY of its own, with the threads
//! that read and write it and send its answers, and the process group killed
//! when the person leaves.

use super::window::{Purpose, View, Window};
use super::{Cli, Handle};
use crate::answers::{Answer, Questions};
use crate::client::{COLS, ROWS};
use crate::wait::PROCESS_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read as _, Write as _};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::Instant;
use tokio::sync::watch;

/// The commands that take `--on <machine>`.
const TAKE_ON: &[&str] = &["new", "ls", "attach", "kill", "rm", "keep", "exec", "file", "put", "holders"];

impl Cli {
    /// Run `yori <args>` in a new window, in the machine's home. Returns
    /// its index in the view.
    pub async fn open(&self, args: &[String], purpose: Purpose) -> Result<usize> {
        self.open_in(args, purpose, self.machine.home()).await
    }

    /// Run `yori <args>` in a new window in the folder `cwd` (where `yori
    /// new` starts a session named after it). Returns its index in the view.
    pub async fn open_in(&self, args: &[String], purpose: Purpose, cwd: &std::path::Path) -> Result<usize> {
        if !self.machine.is_up() {
            // The CLI would start a daemon of its own, which this harness
            // didn't start and couldn't stop.
            bail!("{}'s daemon isn't running, so {} can't use yori there", self.machine.name(), self.person);
        }
        let bin = match &self.yori {
            Some(yori) => yori.clone(),
            None => self.machine.command_line_yori().await?,
        };
        let home = self.machine.home();
        let pair = native_pty_system()
            .openpty(PtySize { cols: COLS, rows: ROWS, pixel_width: 0, pixel_height: 0 })
            .context("opening a terminal for the yori command")?;
        let mut cmd = CommandBuilder::new(&bin);
        // `--on` right after the command's name, before any `--`.
        let mut args = args.to_vec();
        if let Some(on) = self.on.lock().unwrap().clone()
            && args.first().is_some_and(|a| TAKE_ON.contains(&a.as_str()))
        {
            args.splice(1..1, ["--on".to_string(), on]);
        }
        let args = &args;
        cmd.args(args);
        cmd.env_clear();
        // The short timers, as the harness (`yori_proto::timers`), and the mark
        // of a test's daemon, which alone takes them.
        if let Some((key, value)) = yori_proto::timers::pass_on() {
            cmd.env(key, value);
        }
        cmd.env(yori_proto::test_started::TEST_STARTED_VAR, "1");
        if let Some((key, value)) = self.machine.releases_env() {
            cmd.env(key, value);
        }
        for (key, value) in [("YORI_HOME", home.as_os_str()), ("HOME", home.as_os_str())] {
            cmd.env(key, value);
        }
        cmd.env("PATH", "/usr/bin:/bin");
        let (on_loopback, nothing) = crate::machine::a_client_on_loopback(home);
        cmd.env(on_loopback, nothing);
        cmd.env("SHELL", self.machine.shell());
        cmd.env("TERM", "xterm-256color");
        cmd.env("USER", &self.person);
        // `yori connect` runs the run's ssh, which reads only the run's
        // config, never ~/.ssh. There's no agent: the
        // environment is clean.
        if let Some(root) = home.parent() {
            cmd.env("YORI_SSH", crate::server::SshSetup::wrapper(root));
        }
        cmd.cwd(cwd);
        let command = format!("yori {}", args.join(" "));
        let mut child = pair.slave.spawn_command(cmd).with_context(|| format!("running {command}"))?;
        drop(pair.slave);
        let Some(pid) = child.process_id() else {
            let _ = tokio::task::spawn_blocking(move || child.wait()).await;
            bail!("{command} exited at once");
        };
        // It leads its own session, so its process group is its pid.
        if let Err(e) = self.tracker.guard(pid) {
            kill_group(pid);
            let _ = tokio::task::spawn_blocking(move || child.wait()).await;
            return Err(e);
        }

        let pty = (|| Ok::<_, anyhow::Error>((pair.master.try_clone_reader()?, pair.master.take_writer()?)))();
        let screen = yori_vt::Screen::new(COLS, ROWS);
        let (mut reader, mut writer, screen) = match (pty, screen) {
            (Ok((r, w)), Ok(s)) => (r, w, s),
            (Err(e), _) | (_, Err(e)) => {
                kill_group(pid);
                self.tracker.release(pid);
                let _ = tokio::task::spawn_blocking(move || child.wait()).await;
                return Err(e.context(format!("reading the window of {command}")));
            }
        };
        let alive = Arc::new(Mutex::new(true));
        // Windows and handles share indices: both are pushed under this lock.
        let mut handles = self.handles.lock().unwrap();
        let index = {
            let mut view = self.view.lock().unwrap();
            view.windows.push(Window {
                purpose,
                command: command.clone(),
                opened: self.steps.now(),
                screen,
                log: Vec::new(),
                titles: Vec::new(),
                exited: None,
                answers_pending: 0,
                asked_last: false,
            });
            view.windows.len() - 1
        };
        let closed = Arc::new((Mutex::new(false), Condvar::new()));
        let mut handle = Handle {
            pid,
            alive: alive.clone(),
            keys: None,
            closed: closed.clone(),
            master: pair.master,
            threads: Vec::new(),
        };
        let (keys, outbox) = mpsc::channel::<Vec<u8>>();

        // An answering terminal: the reader finds what is asked, this
        // thread sends each answer when it is due, through the writer.
        let (answers, answering) = match self.answering {
            Some(timing) => {
                let (due, queue) = mpsc::channel::<(Instant, Vec<u8>)>();
                let (view, bump, keys) = (self.view.clone(), self.bump.clone(), keys.clone());
                let thread = std::thread::Builder::new()
                    .name(format!("cli {} answers", self.person))
                    .spawn(move || send_answers(queue, &closed, &keys, &view, &bump, index));
                (Some((timing, due, Questions::default(), false)), Some(thread))
            }
            None => (None, None),
        };

        let reading = {
            let (view, bump, steps, tracker, alive) =
                (self.view.clone(), self.bump.clone(), self.steps.clone(), self.tracker.clone(), alive.clone());
            let mut answers = answers;
            std::thread::Builder::new().name(format!("cli {} read", self.person)).spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        // EOF, or EIO on Linux once the process is gone.
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let mut view = view.lock().unwrap();
                            view.fed(index, &buf[..n], steps.now());
                            if let Some((timing, due, questions, answered)) = answers.as_mut() {
                                for Answer { bytes, last } in questions.feed(&buf[..n]) {
                                    let after = if *answered { timing.rest } else { timing.first };
                                    *answered = true;
                                    let w = &mut view.windows[index];
                                    w.answers_pending += 1;
                                    w.asked_last |= last;
                                    let _ = due.send((Instant::now() + after, bytes));
                                }
                            }
                            drop(view);
                            bump.send_modify(|n| *n += 1);
                        }
                    }
                }
                drop(answers);
                // Wait for it to exit without reaping it, then forget it and
                // reap it while holding `alive`: its id is never signalled
                // once it could belong to someone else.
                wait_exited(pid);
                let status = {
                    let mut alive = alive.lock().unwrap();
                    tracker.release(pid);
                    let status = child.wait();
                    *alive = false;
                    status
                };
                let how = match status {
                    Ok(s) => match s.signal() {
                        Some(sig) => format!("killed by {sig}"),
                        None => format!("exit code {}", s.exit_code()),
                    },
                    Err(e) => format!("unknown ({e})"),
                };
                view.lock().unwrap().exited(index, how);
                bump.send_modify(|n| *n += 1);
            })
        };
        let writing = std::thread::Builder::new().name(format!("cli {} write", self.person)).spawn(move || {
            for bytes in outbox {
                if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                    return;
                }
            }
        });
        let answering = answering.transpose();
        let started = match (reading, writing, answering) {
            (Ok(r), Ok(w), Ok(a)) => {
                handle.threads = [r, w].into_iter().chain(a).collect();
                handle.keys = Some(keys);
                Ok(index)
            }
            (r, w, a) => {
                // Without its reader nothing reaps it; it goes with the harness.
                kill_group(pid);
                handle.threads = r.into_iter().chain(w).chain(a.ok().flatten()).collect();
                self.view.lock().unwrap().windows[index].exited = Some("never read".into());
                Err(anyhow::anyhow!("couldn't start the threads for {command}"))
            }
        };
        handles.push(handle);
        started
    }

    /// Close every window: SIGKILL each process group still running.
    /// Never panics on a lock a panicking thread left poisoned: it runs from
    /// destructors.
    pub fn close(&self) {
        let mut handles = self.handles.lock().unwrap_or_else(PoisonError::into_inner);
        for h in handles.iter_mut() {
            h.keys = None;
            let (closed, wake) = &*h.closed;
            *closed.lock().unwrap_or_else(PoisonError::into_inner) = true;
            wake.notify_all();
            let alive = h.alive.lock().unwrap_or_else(PoisonError::into_inner);
            if *alive {
                kill_group(h.pid);
            }
        }
    }

    /// Close every window and wait until each process has been reaped.
    pub async fn close_and_wait(&self) {
        self.close();
        let _ = self.wait_for(PROCESS_TIMEOUT, |v| v.windows.iter().all(|w| !w.running()).then_some(())).await;
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        self.close();
        let handles: Vec<Handle> = self.handles.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
        for h in handles {
            // Killed above, so the reader sees EOF and reaps it at once.
            for thread in h.threads {
                let _ = thread.join();
            }
        }
    }
}

/// Send each answer when it is due, in order, unless the window closes
/// first; then the window no longer waits for it.
fn send_answers(
    queue: mpsc::Receiver<(Instant, Vec<u8>)>,
    closed: &(Mutex<bool>, Condvar),
    keys: &mpsc::Sender<Vec<u8>>,
    view: &Mutex<View>,
    bump: &watch::Sender<u64>,
    index: usize,
) {
    let (closed, wake) = closed;
    for (due, bytes) in queue {
        let guard = closed.lock().unwrap();
        let wait = due.saturating_duration_since(Instant::now());
        let (guard, _) = wake.wait_timeout_while(guard, wait, |closed| !*closed).unwrap();
        if *guard {
            return;
        }
        drop(guard);
        // The window may have exited meanwhile: then the answer goes nowhere.
        let _ = keys.send(bytes);
        view.lock().unwrap().windows[index].answers_pending -= 1;
        bump.send_modify(|n| *n += 1);
    }
}

/// SIGKILL a process group a window started (its id is the window's pid).
fn kill_group(pgid: u32) {
    if let Ok(pgid) = libc::pid_t::try_from(pgid) {
        // SAFETY: kill has no memory effects; the group is one we created
        // and haven't reaped (see `Handle::alive`).
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

/// Block until `pid` (our child) has exited, without reaping it.
fn wait_exited(pid: u32) {
    let id: libc::id_t = pid;
    loop {
        // SAFETY: `info` is a valid, writable siginfo_t for the call.
        let r = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        if r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
}
