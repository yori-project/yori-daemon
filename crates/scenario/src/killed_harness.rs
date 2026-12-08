//! A harness killed mid-run, for each end's test that nothing a run started
//! outlives it (each end tests its own
//! kinds of machine, person and extension). The test runs a harness of its
//! own in a child process (this same test binary, running an ignored test
//! of its own in a mode), which starts what it is to show, says what it
//! started on one line ([`ready`]) and waits to be killed; the test
//! SIGKILLs it ([`killed_mid_run`]) and waits for each process it named to
//! exit, the scratch root to go, and with them the run's slices and display
//! socket.

use crate::{Machine, Person, Program, Terminal, World};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Set for a child harness, to the mode it runs in.
const MODE_VAR: &str = "YORI_SCENARIO_WATCHDOG_CHILD";

/// How long a child harness has to say it is ready.
const READY_WITHIN: Duration = Duration::from_secs(180);

/// How long each process it started has to exit once it is killed: at
/// once, but a loaded machine may take a while.
const EXITS_WITHIN: Duration = Duration::from_secs(60);

/// The mode this process runs a child harness in; `None` unless a test
/// started it as one.
pub fn mode() -> Option<String> {
    std::env::var(MODE_VAR).ok()
}

/// A machine with a busy shell in a terminal, which a protocol person and
/// a CLI person (whose `yori attach` is a process) watch.
pub struct Busy {
    /// The terminal the shell runs in.
    pub terminal: Terminal,
    /// The shell's pid, which it typed.
    pub shell: String,
    /// The CLI person's `yori attach`.
    pub cli: u32,
    /// The protocol person, attached.
    pub alice: Person,
    /// The CLI person, attached.
    pub bob: Person,
}

/// Start [`Busy`] on `studio`.
pub async fn busy(w: &mut World, studio: &Machine) -> Busy {
    let alice = w.person("alice").owner_on(studio).await.unwrap();
    let terminal = alice.start(studio, "busy", Program::Shell).await.unwrap();
    alice.attach(&terminal).await.unwrap();
    alice.types(&terminal, "echo PID$((0))=$$\r").await.unwrap();
    alice.sees(&terminal, "PID0=").await.unwrap();
    let screen = alice.screen(&terminal).unwrap();
    let shell: String = screen.split("PID0=").nth(1).unwrap().chars().take_while(char::is_ascii_digit).collect();
    let bob = w.person("bob").cli().owner_on(studio).await.unwrap();
    bob.attach(&terminal).await.unwrap();
    bob.sees(&terminal, "PID0=").await.unwrap();
    let cli = bob.window_pids();
    assert_eq!(cli.len(), 1, "{cli:?}");
    Busy { terminal, shell, cli: cli[0], alice, bob }
}

/// What `w` started that every mode names: its daemon on `studio` and the
/// holder, the busy shell, the watchdog, the CLI person's window, and the
/// scratch root.
pub fn every_mode(w: &World, studio: &Machine, busy: &Busy) -> Vec<(&'static str, String)> {
    let shown = |pid: Option<u32>| pid.map_or("none".to_string(), |p| p.to_string());
    vec![
        ("daemon", shown(studio.pid())),
        ("holder", shown(studio.holder_pids().first().copied())),
        ("program", busy.shell.clone()),
        ("watchdog", shown(w.watchdog_pid())),
        ("cli", busy.cli.to_string()),
        ("root", w.root().display().to_string()),
    ]
}

/// Say `fields` as the ready line, then wait to be killed: the parent
/// never writes to stdin.
pub fn ready(fields: &[(&'static str, String)]) {
    let line: Vec<String> = fields.iter().map(|(name, value)| format!("{name}={value}")).collect();
    // Straight to fd 1: the test harness captures `println!` even with --nocapture.
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "ready {}", line.join(" ")).unwrap();
    stdout.flush().unwrap();
    drop(stdout);
    let mut never = String::new();
    let _ = std::io::stdin().read_line(&mut never);
}

/// What a child harness said it started.
pub struct Ready(String);

impl Ready {
    /// The field `name`, failing the test if it wasn't said.
    pub fn field(&self, name: &str) -> String {
        let found = self.0.split(' ').find_map(|kv| kv.strip_prefix(&format!("{name}=")));
        found.unwrap_or_else(|| panic!("no {name} in {:?}", self.0)).to_string()
    }

    /// The pid `name`.
    pub fn pid(&self, name: &str) -> i32 {
        self.field(name).parse().unwrap_or_else(|_| panic!("{name} isn't a pid in {:?}", self.0))
    }
}

/// Run the ignored test `harness` of this test binary as a child harness
/// in `mode`; once it is ready, check each process `watched` names runs,
/// SIGKILL it, and check each exits, and that its scratch root, its display
/// socket and its slices are gone.
pub fn killed_mid_run(harness: &str, mode: &str, watched: impl Fn(&Ready) -> Vec<(&'static str, i32)>) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", harness, "--ignored", "--nocapture", "--test-threads=1"])
        .env(MODE_VAR, mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Read on a thread, so a child that hangs fails the test instead of
    // hanging it.
    let out = BufReader::new(child.stdout.take().unwrap());
    let (lines, said) = std::sync::mpsc::channel();
    let reading = std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            // libtest may print "test … ... " first, on the same line.
            if let Some((_, rest)) = line.split_once("ready ") {
                let _ = lines.send(rest.trim().to_string());
            }
        }
    });
    let ready = match said.recv_timeout(READY_WITHIN) {
        Ok(ready) => Ready(ready),
        Err(e) => {
            let _ = child.kill();
            panic!("the child harness wasn't ready ({e}): {:?}", child.wait());
        }
    };
    let watched = watched(&ready);
    for &(what, pid) in &watched {
        assert!(platform::is_running(pid), "{what} ({pid}) isn't running before the harness is killed ({})", ready.0);
    }
    child.kill().unwrap(); // SIGKILL: no destructors, no cleanup of its own
    child.wait().unwrap();
    reading.join().unwrap();
    for (what, pid) in watched {
        assert!(platform::exits_within(pid, EXITS_WITHIN), "{what} ({pid}) is still running");
    }
    nothing_of_the_run_left(&ready);
}

/// Its scratch root, its display's socket and its slices are gone.
fn nothing_of_the_run_left(ready: &Ready) {
    let root = ready.field("root");
    assert!(root.starts_with("/tmp/yori-"), "{root}");
    assert!(!Path::new(&root).exists(), "the scratch root {root} is still there");
    // A killed Xvfb's socket goes with it.
    if let Some(n) = ready.0.split(' ').find_map(|kv| kv.strip_prefix("xdisplay=")).and_then(|n| n.parse::<u32>().ok())
    {
        let socket = format!("/tmp/.X11-unix/X{n}");
        let answers = std::os::unix::net::UnixStream::connect(&socket).is_ok();
        assert!(answers || !Path::new(&socket).exists(), "{socket} is still there");
    }
    slices_gone(&root);
}

/// The machines' slices (with a systemd user manager) are stopped and their
/// settings dropped before the root goes.
fn slices_gone(root: &str) {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else { return };
    let run = root.trim_start_matches("/tmp/yori-");
    let pattern = format!("yori_scenarios-{run}_*");
    let listed = Command::new("systemctl")
        .args(["--user", "list-units", "--all", "--no-legend", &pattern])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    assert!(listed.is_empty(), "the killed run's slices are still there: {listed}");
    let settings = Path::new(&runtime).join("systemd/user.control");
    let left: Vec<String> = std::fs::read_dir(settings)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&format!("yori_scenarios-{run}_")))
        .collect();
    assert!(left.is_empty(), "the killed run's slice settings are still there: {left:?}");
}

/// Waiting for a process that isn't our child to exit, without polling.
mod platform {
    use std::time::Duration;

    pub fn is_running(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// Linux: a pidfd becomes readable when the process exits.
    #[cfg(target_os = "linux")]
    pub fn exits_within(pid: i32, within: Duration) -> bool {
        // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        if fd < 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        }
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let ms = i32::try_from(within.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: one valid pollfd; the fd is ours and closed right after.
        let ready = unsafe { libc::poll(&mut poll, 1, ms) };
        unsafe { libc::close(fd) };
        ready == 1
    }

    /// macOS: kqueue reports NOTE_EXIT; a process already gone is ESRCH.
    #[cfg(target_os = "macos")]
    pub fn exits_within(pid: i32, within: Duration) -> bool {
        // SAFETY: plain kqueue calls on a queue we own and close.
        unsafe {
            let kq = libc::kqueue();
            assert!(kq >= 0, "kqueue: {}", std::io::Error::last_os_error());
            let change = libc::kevent {
                ident: pid as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD | libc::EV_ONESHOT,
                fflags: libc::NOTE_EXIT,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let mut event: libc::kevent = std::mem::zeroed();
            let timeout = libc::timespec { tv_sec: within.as_secs() as libc::time_t, tv_nsec: 0 };
            let n = libc::kevent(kq, &change, 1, &mut event, 1, &timeout);
            let gone = std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            libc::close(kq);
            n == 1 || (n < 0 && gone)
        }
    }
}
