//! A holder: the process that owns the PTYs of every terminal started while
//! one daemon version was current, so programs keep running while daemons
//! restart. `yori holder` runs [`run_process`]; tests
//! and in-process daemons run a [`Holder`] inside their own process.
//!
//! It is deliberately small: it starts programs, keeps the last
//! [`RING_BYTES`] of each one's output numbered by byte offset, and relays
//! bytes over the holder protocol ([`yori_proto::holder`]) to one daemon
//! at a time. It has no screens, members or roles. It exits once its last
//! terminal has ended and the daemon has been told (`Forget`).
//!
//! A terminal ends with its program, and so does everything the program
//! started ([`sweep`]): once the program has exited, every process carrying
//! its terminal's token is ended before the exit is reported.
//!
//! Every terminal's processes are capped ([`crate::platform::limits`]):
//! with a delegated systemd scope, each terminal has a cgroup of its own
//! (at most 4096 processes), and ending the terminal ends that cgroup
//! before the token sweep; otherwise each program gets `RLIMIT_NPROC`.

mod agent_handover;
pub mod builds;
mod capping;
pub(crate) mod checked_command;
pub(crate) mod checked_folder;
mod claimed;
mod exec;
mod held;
mod major_file;
mod output;
pub mod program;
mod requests;
mod ring;
mod serve;
mod spawn;
pub mod sweep;

use capping::{Capping, IN_PROCESS, Program};
pub use capping::{Limiting, Tasks};
pub use major_file::{THIS_MAJOR, listen, major_file, read_major, remove_dead, remove_strays};
pub use output::adopt_hold;
pub use program::kept_chat::remember_chat;
pub use ring::{RING_BYTES, Ring};
use serve::Spare;
pub(crate) use serve::peer_pid;
pub use serve::run_process;
pub(crate) use spawn::agent_executable;
pub(crate) use spawn::cancellation::CancelOnDrop;
pub(crate) use spawn::interactive_login_environment;

use crate::TaskGuard;
use crate::log::Log;
use crate::platform::limits::{self, TerminalCgroup};
use anyhow::Result;
use portable_pty::MasterPty;
use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use yori_proto::holder::{Held as HeldInfo, ProcessCap};
use yori_vt::{MAX_COLS, MAX_ROWS};

/// How long a nudged terminal ([`ToHolder::Nudge`]) stays one row smaller:
/// long enough for its program to see the smaller size before it gets its
/// own back.
pub const NUDGE_PAUSE: Duration = Duration::from_millis(100);

/// Ending a program: hangup, then this long for it to exit, then SIGTERM
/// to its process group, this long again, then SIGKILL (sessions.md): 1 s
/// (`kill_grace` in [`yori_proto::timers`]).
pub fn kill_grace() -> Duration {
    yori_proto::timers::get().kill_grace
}

/// Where the holders of `home` keep their sockets and logs.
pub fn dir(home: &Path) -> PathBuf {
    home.join("holders")
}

/// The socket of the holder process `pid`. Named by process rather than
/// build, so a draining holder and the next one of the same build never
/// share a path; the build is in the holder's hello.
pub fn socket(home: &Path, pid: u32) -> PathBuf {
    dir(home).join(format!("{pid}.sock"))
}

/// The log (stderr) of the holders of `build`.
pub fn log_file(home: &Path, build: &str) -> PathBuf {
    dir(home).join(format!("{build}.log"))
}

/// Make `home/holders/` (0700).
pub fn make_dir(home: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    let dir = dir(home);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// The terminals of one daemon version.
pub struct Holder {
    home: Option<PathBuf>,
    version: String,
    build: String,
    /// Where it logs: stderr, or its daemon's log when it runs in the
    /// daemon's process.
    log: Log,
    /// Random, picked at start: tells this holder from others of its build.
    instance: u64,
    terminals: Mutex<BTreeMap<u64, Arc<Held>>>,
    /// The commands it runs without a terminal ([`exec`]), by id (from the
    /// same numbers as the terminals'). Taken after `terminals`, never
    /// before.
    execs: Mutex<BTreeMap<u64, Arc<exec::Exec>>>,
    /// Checked spawns currently running off the holder connection loop, keyed
    /// by terminal id so `Kill`, `Forget`, and disconnect cancel them cleanly.
    /// Taken after `terminals`, never before.
    starting: Mutex<BTreeMap<u64, StartingSpawn>>,
    /// Numbers its daemon connections, so each one's execs end with it.
    connections: AtomicU64,
    /// `true` once the last terminal was forgotten (and no exec runs): the
    /// holder is done.
    finished: watch::Sender<bool>,
    /// `true` while a daemon is connected. A holder serves one daemon at a
    /// time: another that says hello meanwhile is answered `Busy`, so no
    /// stray connection can take the holder from its daemon.
    connected: watch::Sender<bool>,
    /// The pids of the daemons connected to it, from the socket's peer
    /// credentials: never signalled by a [`sweep`], even if one carries a
    /// terminal's token (one started by hand inside a terminal does).
    daemons: Spare,
    /// How its terminals' processes are capped.
    capping: Capping,
    /// Bumped when a terminal hits its cap: connected daemons are sent
    /// the holder's limits again.
    limits_changed: watch::Sender<()>,
    /// How long ending a terminal's program waits after each of hangup and
    /// terminate: [`kill_grace`], longer in a test ([`Holder::set_kill_grace`]).
    kill_grace: Mutex<Duration>,
    /// Tests only ([`Holder::hold_nudges`]): what a nudge waits on before it
    /// gives its terminal its size back.
    nudge_hold: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// Reads each terminal's foreground program when output asks
    /// ([`program`]).
    prober: program::Prober,
}

/// An in-flight background checked spawn tracked for cancellation and cleanup.
pub(super) struct StartingSpawn {
    pub(super) conn: u64,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) task: Option<tokio::task::JoinHandle<()>>,
}

/// One program in a PTY: its output ring, its input, its size and how to end it.
struct Held {
    id: u64,
    name: String,
    command: String,
    pid: u32,
    out: Mutex<Out>,
    /// Bumped after every change to `out`.
    changed: watch::Sender<()>,
    /// Signalled when a watching daemon has been sent more, or stopped
    /// watching: the PTY reader may have room in the ring again.
    room: std::sync::Condvar,
    /// Bytes for the program; `None` closes the input side (the hangup).
    input: std::sync::mpsc::Sender<Option<agent_handover::Job>>,
    admission: Mutex<agent_handover::Admission>,
    handover_process: Mutex<Option<agent_handover::Destination>>,
    /// How many bytes of input have been written to the PTY, in all: each
    /// watching daemon is told as it grows (`Wrote`), so it can bound what
    /// waits here.
    written: AtomicU64,
    /// `None` once the PTY was hung up (its program ended).
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    size: Mutex<(u16, u16)>,
    /// Ending it ([`end`]): runs whatever the daemon connection does, and
    /// stops when the terminal is dropped.
    ending: Mutex<Option<TaskGuard>>,
    /// Its process cap.
    cap: ProcessCap,
    /// Its own cgroup, when the holder has cgroups.
    cgroup: Option<TerminalCgroup>,
    /// A fork in it failed at its cap (seen, and logged, once).
    hit: AtomicBool,
    /// Its foreground program, as last read ([`program`]); a change bumps
    /// `changed`, so each watching daemon is told.
    program: Mutex<Option<yori_proto::Program>>,
    /// The folder its foreground process is in, as last read with its
    /// program ([`program`]); a change bumps `changed`, so each watching
    /// daemon is told.
    folder: Mutex<Option<String>>,
    /// The folder its program started in: the one asked for
    /// if it is a folder, else the home, else `/`. `None` where that path
    /// isn't UTF-8 or is over [`yori_proto::holder::MAX_FOLDER`].
    started_in: Option<String>,
    /// The token its program was started with ([`Descendants`]), said with
    /// it to every daemon that takes it over.
    token: Option<String>,
    chat_files: Option<program::kept_chat::Files>,
    /// Output came since its program was last read.
    program_wanted: AtomicBool,
    /// How many times its program's output had to wait for a watching
    /// daemon (the ring full of what it hasn't been sent): tests only
    /// ([`Holder::held_back`]).
    held_back: AtomicU64,
    /// Its holder's prober, woken by output.
    prober: program::Prober,
    /// Its holder's log.
    log: Log,
}

/// What ends with the program: everything carrying its terminal's token.
struct Descendants {
    /// From the program's environment ([`sweep::TOKEN_VAR`]); `None` if the
    /// daemon gave it none, and then only the PTY's hangup reaches them.
    token: Option<String>,
    /// The holder's daemons, never signalled.
    spare: Spare,
}

struct Out {
    ring: Ring,
    /// The program has been waited for (its exit code, if it had one): from
    /// then on its pid may be someone else's, so it is never signalled.
    reaped: Option<Option<u32>>,
    /// Reported: the program ended and its last output was read.
    exited: Option<Option<u32>>,
    /// While a daemon watches: which watch (see [`Watching`]) and the
    /// offset it has been sent up to. The ring never overwrites bytes past
    /// that offset: the program waits instead, as it would for a slow
    /// terminal. With nobody watching, the ring keeps the newest bytes.
    sent: Option<(u64, u64)>,
    /// Numbers the watches, so an ended one never clears a newer one.
    watches: u64,
}

fn size_ok(cols: u16, rows: u16) -> bool {
    (1..=MAX_COLS).contains(&cols) && (1..=MAX_ROWS).contains(&rows)
}

/// A random number for a holder's instance id (never 0, which daemons use).
fn random_instance() -> u64 {
    let mut bytes = [0u8; 8];
    let random = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    let n = match random {
        Ok(()) => u64::from_le_bytes(bytes),
        // No /dev/urandom: the time and pid are unique enough on one machine.
        Err(_) => {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            (nanos.as_nanos() as u64) ^ (u64::from(std::process::id()) << 32)
        }
    };
    n.max(1)
}

impl Holder {
    fn chat_files(&self, token: Option<&str>, launch: &spawn::Program) -> Result<Option<program::kept_chat::Files>> {
        let Some((home, token)) = self.home.as_deref().zip(token) else { return Ok(None) };
        let command = launch.argv.as_deref().unwrap_or_default();
        program::kept_chat::Files::for_launch(home, sweep::TokenHash::of(token), command, &launch.env).map(Some)
    }

    /// A holder with no terminals for daemon version `version`, build
    /// `build`, inside this process, logging to stderr: its programs get
    /// `RLIMIT_NPROC` at [`limits::PROCESS_CAP`] (no cgroups: it isn't in
    /// a scope of its own).
    pub fn new(version: &str, build: &str) -> Arc<Holder> {
        Holder::in_process(version, build, limits::PROCESS_CAP, limits::user_tasks, Log::stderr())
    }

    /// A holder in this process whose programs get `RLIMIT_NPROC` at
    /// `cap` (or lower), with the user's processes and threads counted by
    /// `tasks`: for tests of the fallback.
    pub fn with_cap(version: &str, build: &str, cap: u32, tasks: Tasks) -> Arc<Holder> {
        Holder::in_process(version, build, cap, tasks, Log::stderr())
    }

    /// [`Holder::new`], logging to `log`.
    pub fn with_log(version: &str, build: &str, log: Log) -> Arc<Holder> {
        Holder::in_process(version, build, limits::PROCESS_CAP, limits::user_tasks, log)
    }

    /// A holder inside this process, its programs capped by `RLIMIT_NPROC`
    /// at `cap` (or lower) unless `tasks` says the user is already near it,
    /// logging to `log`: the one a daemon runs in its own process.
    pub fn in_process(version: &str, build: &str, cap: u32, tasks: Tasks, log: Log) -> Arc<Holder> {
        Holder::capped(capping::Origin { version, build, home: None }, cap, Err(IN_PROCESS.into()), tasks, log)
    }

    /// Tests only: ending a terminal's program waits `grace` (instead of
    /// [`kill_grace`]) after hangup and again after terminate, for the
    /// programs ended from now on: a test that its program ends at once,
    /// with no grace waited, gives one long enough that load can't pass for it.
    #[doc(hidden)]
    pub fn set_kill_grace(&self, grace: Duration) {
        *self.kill_grace.lock().unwrap() = grace;
    }

    /// Tests only: from now on, each nudge, once its terminal is one row
    /// smaller and [`NUDGE_PAUSE`] has passed, waits for a permit of the
    /// semaphore returned before it gives the terminal its size back. So a
    /// test sees the program at the smaller size however slowly it runs:
    /// a shell's trap that runs only after both resizes sees one change.
    #[doc(hidden)]
    pub fn hold_nudges(&self) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        *self.nudge_hold.lock().unwrap() = Some(gate.clone());
        gate
    }

    /// Tests only: how many times terminal `id`'s program has been held
    /// back, its output waiting for a watching daemon to be sent what the
    /// ring holds (0 for a terminal it doesn't have).
    #[doc(hidden)]
    pub fn held_back(&self, id: u64) -> u64 {
        self.terminals.lock().unwrap().get(&id).map_or(0, |t| t.held_back.load(Ordering::Relaxed))
    }

    /// This holder's instance id, as its hello says.
    pub fn instance(&self) -> u64 {
        self.instance
    }

    fn list(&self) -> Vec<HeldInfo> {
        self.terminals
            .lock()
            .unwrap()
            .values()
            .map(|t| {
                let out = t.out.lock().unwrap();
                let (cols, rows) = *t.size.lock().unwrap();
                HeldInfo {
                    id: t.id,
                    name: t.name.clone(),
                    command: t.command.clone(),
                    pid: t.pid,
                    cols,
                    rows,
                    start: out.ring.start(),
                    end: out.ring.end(),
                    exited: out.exited,
                    started_in: t.started_in.clone(),
                    token: t.token.clone(),
                }
            })
            .collect()
    }

    fn get(&self, id: u64) -> Option<Arc<Held>> {
        self.terminals.lock().unwrap().get(&id).cloned()
    }

    /// With no daemon connected and nothing left to run (its last exec
    /// ended with its daemon's connection, or the daemon went while it had
    /// nothing), the holder is done: nothing would ever tell it to exit.
    /// While a daemon is connected, the daemon decides (`Forget`, `Retire`).
    fn settle(&self) {
        if !*self.connected.borrow() && self.is_empty() {
            self.finished.send_replace(true);
        }
    }

    /// Whether it has nothing left to do: no terminal, no background spawn, and no exec running.
    pub(super) fn is_empty(&self) -> bool {
        let terminals = self.terminals.lock().unwrap();
        let starting = self.starting.lock().unwrap();
        terminals.is_empty() && starting.is_empty() && self.execs.lock().unwrap().is_empty()
    }

    fn exec(&self, id: u64) -> Option<Arc<exec::Exec>> {
        self.execs.lock().unwrap().get(&id).cloned()
    }
}

#[cfg(test)]
mod tests;
