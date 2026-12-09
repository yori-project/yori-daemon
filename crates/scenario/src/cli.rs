//! A CLI client: a person at the real `yori` command line, in a real
//! terminal.
//!
//! Every command they run (`yori new`, `yori attach`, `yori ls`, `yori
//! kill`) gets its own window: a PTY of 80x24 (until they resize it)
//! running the real binary with the machine's `YORI_HOME` and a clean
//! environment: the `yori` the person was given
//! (`PersonBuilder::cli_running`), else the machine's own (a release's, on
//! a machine running one), else this build's. What the PTY shows
//! feeds a `yori_vt::Screen`, so the harness reads their screen and
//! window title exactly as a person would see them. Their keys are the
//! CLI's real keys: Ctrl-] then a letter.
//!
//! Each window's PTY is read on its own thread (and written on another),
//! which bumps a `watch` counter on every chunk of output; a waiter
//! re-checks its condition only then. Nothing sleeps or polls on a clock.
//! Each window's process is the leader of its own process group, guarded by
//! the watchdog, and killed when the person leaves.

mod process;
mod records;
mod status;
mod window;

pub(crate) use status::{Driver, Status};
pub(crate) use window::{Purpose, View, Window};

use crate::Machine;
use crate::answers::Answering;
use crate::client::secs;
use crate::transcript::Steps;
use crate::watchdog::Tracker;
use anyhow::{Context as _, Result, bail};
use portable_pty::{MasterPty, PtySize};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::watch;

/// The CLI's prefix key, Ctrl-]: the next key is the CLI's, not the program's.
pub(crate) const PREFIX: char = '\x1d';

/// A window's process and the threads that read and write its PTY.
struct Handle {
    pid: u32,
    /// True until the reader thread has reaped the process: only then
    /// could its id be reused, so it may be signalled only while this
    /// lock says it's alive.
    alive: Arc<Mutex<bool>>,
    keys: Option<mpsc::Sender<Vec<u8>>>,
    /// Set when the window closes: an answer still waiting isn't sent.
    closed: Arc<(Mutex<bool>, Condvar)>,
    /// Kept open for the window's life: closing it hangs up the program.
    master: Box<dyn MasterPty + Send>,
    threads: Vec<JoinHandle<()>>,
}

/// How a person's command line is set up: whether their terminal answers
/// what it is asked, and the `yori` they run, when it isn't the machine's
/// own.
#[derive(Default)]
pub(crate) struct CommandLineSetup {
    pub answering: Option<Answering>,
    pub yori: Option<PathBuf>,
}

/// One person's command line on one machine.
pub(crate) struct Cli {
    person: String,
    machine: Machine,
    steps: Arc<Steps>,
    tracker: Tracker,
    view: Arc<Mutex<View>>,
    bump: Arc<watch::Sender<u64>>,
    changed: watch::Receiver<u64>,
    handles: Mutex<Vec<Handle>>,
    /// When their latest step started (for `is_refused`).
    last_step: Mutex<Duration>,
    /// Their terminal answers what it is asked, and how slowly.
    answering: Option<Answering>,
    /// The `yori` they run, when it isn't the machine's own.
    yori: Option<PathBuf>,
    /// The machine their commands are for, when it isn't the one they're at
    /// (they joined it with a key code): each such command says `--on` it.
    on: Mutex<Option<String>>,
}

impl Cli {
    pub fn new(person: &str, machine: &Machine, steps: Arc<Steps>, tracker: Tracker, setup: CommandLineSetup) -> Cli {
        let (bump, changed) = watch::channel(0u64);
        Cli {
            person: person.into(),
            machine: machine.clone(),
            steps,
            tracker,
            view: Arc::new(Mutex::new(View { windows: Vec::new(), changes: 0 })),
            bump: Arc::new(bump),
            changed,
            handles: Mutex::new(Vec::new()),
            last_step: Mutex::new(Duration::ZERO),
            answering: setup.answering,
            yori: setup.yori,
            on: Mutex::new(None),
        }
    }

    /// Their commands are for `machine` from now on (`--on`), not the one
    /// they're at.
    pub fn set_on(&self, machine: &str) {
        *self.on.lock().unwrap() = Some(machine.to_string());
    }

    /// Press keys in the running window that shows `terminal`. Returns
    /// that window's index.
    pub fn press(&self, terminal: &str, keys: &str) -> Result<usize> {
        let index = self.with(|v| v.windows.iter().rposition(|w| w.shows(terminal) && w.running()));
        let Some(index) = index else { bail!("{} has no window showing {terminal}", self.person) };
        let handles = self.handles.lock().unwrap();
        let sent = handles[index].keys.as_ref().and_then(|k| k.send(keys.as_bytes().to_vec()).ok());
        sent.map(|()| index).with_context(|| format!("{}'s window on {terminal} is closed", self.person))
    }

    /// Window `index` shows `terminal` from now on (a `yori new` whose
    /// terminal's address was known only once it attached).
    pub fn shows_as(&self, index: usize, terminal: &str) {
        let mut view = self.view.lock().unwrap();
        if let Some(w) = view.windows.get_mut(index) {
            w.purpose = Purpose::Shows(terminal.to_string());
        }
    }

    /// Press keys in window `index` (one that shows no terminal: `yori
    /// invite`, `yori join` before it attaches).
    pub fn press_window(&self, index: usize, keys: &str) -> Result<()> {
        let handles = self.handles.lock().unwrap();
        let sent = handles.get(index).and_then(|h| h.keys.as_ref()).and_then(|k| k.send(keys.as_bytes().to_vec()).ok());
        sent.with_context(|| format!("{}'s window {index} is closed", self.person))
    }

    /// Type `keys` into the latest window called `label` that asks the
    /// person things, while it runs. Returns its index.
    pub fn answer(&self, label: &str, keys: &str) -> Result<usize> {
        let index = self.with(|v| v.windows.iter().rposition(|w| w.asks(label) && w.running()));
        let Some(index) = index else { bail!("{} has no `{label}` window open", self.person) };
        let handles = self.handles.lock().unwrap();
        let sent = handles[index].keys.as_ref().and_then(|k| k.send(keys.as_bytes().to_vec()).ok());
        sent.map(|()| index).with_context(|| format!("{}'s `{label}` window is closed", self.person))
    }

    /// Resize the running window that shows `terminal`, as a person drags
    /// its edge: their terminal (this window's screen) is resized first,
    /// then its PTY, which tells `yori` (SIGWINCH).
    pub fn resize(&self, terminal: &str, cols: u16, rows: u16) -> Result<()> {
        let handles = self.handles.lock().unwrap();
        let index = {
            let mut view = self.view.lock().unwrap();
            let index = view.windows.iter().rposition(|w| w.shows(terminal) && w.running());
            let Some(index) = index else { bail!("{} has no window showing {terminal}", self.person) };
            view.windows[index].screen.resize(cols, rows)?;
            index
        };
        handles[index]
            .master
            .resize(PtySize { cols, rows, pixel_width: 0, pixel_height: 0 })
            .with_context(|| format!("resizing {}'s window on {terminal}", self.person))
    }

    /// Run a command that prints and exits, and return what it printed,
    /// as it wrote its lines (a line the window wrapped reads as one).
    pub async fn run(&self, args: &[String], within: Duration) -> Result<String> {
        let first = self.open(args, Purpose::Command).await?;
        let done = self
            .wait_for(within, |v| {
                let w = &v.windows[first];
                w.exited.as_ref().map(|how| (how.clone(), w.written()))
            })
            .await;
        match done {
            Some((_, written)) => written,
            None => {
                let printed = self.with(|v| v.windows[first].printed());
                bail!("yori {} didn't finish within {}; it showed:\n{}", args.join(" "), secs(within), indent(&printed))
            }
        }
    }

    pub fn with<T>(&self, f: impl FnOnce(&View) -> T) -> T {
        f(&self.view.lock().unwrap())
    }

    /// Wait until `cond` holds, re-checking each time a window shows
    /// something or a command exits. `None` on timeout.
    pub async fn wait_for<T>(&self, within: Duration, mut cond: impl FnMut(&View) -> Option<T>) -> Option<T> {
        let mut changed = self.changed.clone();
        let deadline = tokio::time::Instant::now() + within;
        loop {
            changed.borrow_and_update();
            if let Some(found) = self.with(&mut cond) {
                return Some(found);
            }
            match tokio::time::timeout_at(deadline, changed.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return self.with(&mut cond),
            }
        }
    }

    pub fn begin_step(&self) {
        *self.last_step.lock().unwrap() = self.steps.now();
    }

    /// The `YORI_HOME` of the machine they're at.
    pub fn home(&self) -> &std::path::Path {
        self.machine.home()
    }

    pub fn last_step(&self) -> Duration {
        *self.last_step.lock().unwrap()
    }

    /// The process ids of the windows whose `yori` is still running.
    pub fn running_pids(&self) -> Vec<u32> {
        let handles = self.handles.lock().unwrap();
        handles.iter().filter(|h| *h.alive.lock().unwrap()).map(|h| h.pid).collect()
    }
}

fn indent(text: &str) -> String {
    if text.is_empty() {
        return "    (nothing)".into();
    }
    text.lines().map(|l| format!("    | {l}")).collect::<Vec<_>>().join("\n")
}
