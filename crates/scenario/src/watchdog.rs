//! Stops the processes a run started, and deletes its scratch root, if
//! the harness itself dies. Every world starts one with its scratch root,
//! whatever kind of machines it then makes.
//!
//! The watchdog is a tiny `/bin/sh` child in its own process group,
//! ignoring the terminal's interrupt and hangup. Its stdin is the read end
//! of a pipe whose write end only the harness holds (Rust opens pipes
//! close-on-exec, so no other child inherits it). The harness writes one
//! line per change: `+<pgid>` for each process group it starts, `-<pgid>`
//! once it has stopped that group itself (before reaping it, so the id
//! can't have been reused), and `done` when the run ended normally. If the
//! harness dies, the kernel closes the write end; the watchdog reads EOF
//! without a `done`, kills every group still listed and deletes the
//! scratch root. Works the same on Linux and macOS; no parent-death signal
//! needed.
//!
//! Holders deliberately outlive daemons, in their own sessions, so killing
//! a daemon's group doesn't reach them. Each one's socket inside the
//! scratch root is its record: `<home>/holders/<pid>.sock`. Before deleting
//! the root the watchdog kills the group of every such pid whose command
//! line is a `yori holder` for a home in this root (so a reused pid is
//! never touched). Killing a holder closes its PTYs, which hangs up the
//! programs in them. With a systemd user manager, it also stops the run's
//! slices (`yori_scenarios-<run>…`, crate::slice), ending everything in
//! them, and drops their settings (without reloading the manager).
//!
//! A run's SSH server (`crate::server`) is a Docker container
//! on a network of its own: `+container <name>` and `+network <name>` list
//! them, `-container <name>` and `-network <name>` once the harness has
//! removed them itself, and the watchdog removes whatever is still listed
//! (`docker rm --force`, `docker network rm`), so neither outlives a
//! harness that died; and after `done` too, any the harness failed to
//! remove itself.

use anyhow::{Context as _, Result};
use std::io::{PipeWriter, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

/// `kill -KILL -<pgid>` (no `--`) is the form the `/bin/sh` of both Linux and macOS accept.
/// The root is only deleted if it looks like a scratch root.
const SCRIPT: &str = r#"
trap '' INT HUP
root=""
groups=""
finished=""
containers=""
networks=""
while IFS= read -r line; do
  case "$line" in
    done) finished=1; break ;;
    root\ *) root="${line#root }" ;;
    +container\ *) containers="$containers ${line#+container }" ;;
    +network\ *) networks="$networks ${line#+network }" ;;
    -container\ *)
      gone="${line#-container }"
      kept=""
      for c in $containers; do [ "$c" = "$gone" ] || kept="$kept $c"; done
      containers="$kept"
      ;;
    -network\ *)
      gone="${line#-network }"
      kept=""
      for n in $networks; do [ "$n" = "$gone" ] || kept="$kept $n"; done
      networks="$kept"
      ;;
    +*) groups="$groups ${line#+}" ;;
    -*)
      gone="${line#-}"
      kept=""
      for g in $groups; do [ "$g" = "$gone" ] || kept="$kept $g"; done
      groups="$kept"
      ;;
  esac
done
# Docker objects still listed go even after `done`: the harness's own
# removal of them failed (timed out, say).
for c in $containers; do "$DOCKER" rm --force "$c" >/dev/null 2>&1; done
for n in $networks; do "$DOCKER" network rm "$n" >/dev/null 2>&1; done
[ -z "$finished" ] || exit 0
for g in $groups; do kill -KILL "-$g" 2>/dev/null; done
case "$root" in
  /tmp/yori-?*)
    for s in "$root"/*/holders/*.sock; do
      p="${s##*/}"; p="${p%.sock}"
      case "$p" in ''|*[!0-9]*) continue ;; esac
      case "$(ps -o args= -p "$p" 2>/dev/null)" in
        *" holder --home $root/"*) kill -KILL "-$p" 2>/dev/null; kill -KILL "$p" 2>/dev/null ;;
      esac
    done
    if [ -n "$XDG_RUNTIME_DIR" ]; then
      run="${root#/tmp/yori-}"
      for d in "$XDG_RUNTIME_DIR/systemd/user.control/yori_scenarios-${run}_"*.slice.d; do
        [ -d "$d" ] || continue
        n="${d##*/}"
        systemctl --user kill --signal=KILL "${n%.d}" >/dev/null 2>&1
        systemctl --user stop "${n%.d}" >/dev/null 2>&1
        systemctl --user --no-reload revert "${n%.d}" >/dev/null 2>&1
      done
    fi
    # A run's Xvfb, killed above: its socket in /tmp once nothing listens
    # there (`ss` says), and a lock if one names it (crate::display).
    n=$(tr -dc 0-9 <"$root/xvfb.display" 2>/dev/null)
    p=$(tr -dc 0-9 <"$root/xvfb.pid" 2>/dev/null)
    if [ -n "$n" ] && [ -n "$p" ]; then
      for _ in 1 2 3 4 5 6 7 8 9 10; do kill -0 "$p" 2>/dev/null || break; sleep 0.1; done
      # Only when `ss` itself answered: a failed `ss` says nothing.
      if listening=$(ss -xlH 2>/dev/null); then
        case "$listening" in
          *"/tmp/.X11-unix/X$n "*) ;;
          *) rm -f "/tmp/.X11-unix/X$n" ;;
        esac
      fi
      [ "$(tr -dc 0-9 <"/tmp/.X$n-lock" 2>/dev/null)" = "$p" ] && rm -f "/tmp/.X$n-lock"
    fi
    rm -rf -- "$root"
    ;;
esac
"#;

/// The kinds of Docker object the watchdog removes.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Docker {
    Container,
    Network,
}

impl Docker {
    fn word(self) -> &'static str {
        match self {
            Docker::Container => "container",
            Docker::Network => "network",
        }
    }
}

pub(crate) struct Watchdog {
    /// `None` once `finish` has taken it to wait for it.
    /// Behind a lock so machines can share the watchdog (they guard
    /// daemons a restart starts).
    child: Mutex<Option<Child>>,
    tracker: Tracker,
}

/// Tells the watchdog about process groups. Cheap to clone, for code that
/// starts and reaps processes away from the world (CLI people's windows).
#[derive(Clone)]
pub struct Tracker {
    /// `None` once the run said `done`.
    pipe: Arc<Mutex<Option<PipeWriter>>>,
}

impl Tracker {
    /// Watch a process group the harness just started.
    pub fn guard(&self, pgid: u32) -> Result<()> {
        self.say(&format!("+{pgid}"))
    }

    /// Forget a group the harness has stopped itself (and not yet reaped).
    pub fn release(&self, pgid: u32) {
        let _ = self.say(&format!("-{pgid}"));
    }

    /// Watch a Docker container or network the harness made: the watchdog
    /// removes it if the harness dies. Names are the harness's own.
    pub(crate) fn guard_docker(&self, kind: Docker, name: &str) -> Result<()> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
            anyhow::bail!("a Docker name the watchdog keeps is letters, digits, `-`, `_` and `.`: {name:?}");
        }
        self.say(&format!("+{} {name}", kind.word()))
    }

    /// Forget a container or network the harness has removed itself.
    pub(crate) fn release_docker(&self, kind: Docker, name: &str) {
        let _ = self.say(&format!("-{} {name}", kind.word()));
    }

    /// A few bytes to a pipe the watchdog is always reading: this never
    /// blocks for longer than a write syscall, so it's fine from async code,
    /// threads and `Drop`.
    fn say(&self, line: &str) -> Result<()> {
        let mut pipe = self.pipe.lock().unwrap_or_else(PoisonError::into_inner);
        let pipe = pipe.as_mut().context("the watchdog was already told the run is done")?;
        pipe.write_all(format!("{line}\n").as_bytes()).context("telling the watchdog")
    }

    /// Say `done` (once) and close the pipe. [`Watchdog`]'s destructor
    /// calls it, so it takes the pipe even if a panicking thread left its
    /// lock poisoned.
    fn done(&self) {
        if let Some(mut pipe) = self.pipe.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = pipe.write_all(b"done\n");
        }
    }
}

impl Watchdog {
    /// Start watching `root`. Plain `std::process`, so a world can be
    /// made outside an async runtime.
    pub fn start(root: &Path) -> Result<Watchdog> {
        let (reader, writer) = std::io::pipe().context("making the watchdog's pipe")?;
        let mut sh = Command::new("/bin/sh");
        sh.arg("-c").arg(SCRIPT).env_clear().env("PATH", "/usr/bin:/bin");
        // To stop the run's slices, if there is a user manager.
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            sh.env("XDG_RUNTIME_DIR", runtime);
        }
        // The `docker` the harness runs, and what it reads to find its
        // daemon: Docker Desktop's is outside the script's `PATH`, and finds
        // its socket through the context in `$HOME/.docker`.
        sh.env("DOCKER", docker_program().unwrap_or_else(|| "docker".into()));
        for (name, value) in std::env::vars_os() {
            if name == "HOME" || name.to_string_lossy().starts_with("DOCKER_") {
                sh.env(name, value);
            }
        }
        let child = sh
            .stdin(Stdio::from(reader))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .context("starting the watchdog")?;
        let dog =
            Watchdog { child: Mutex::new(Some(child)), tracker: Tracker { pipe: Arc::new(Mutex::new(Some(writer))) } };
        dog.tracker.say(&format!("root {}", root.display()))?;
        Ok(dog)
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.lock().unwrap().as_ref().map(Child::id)
    }

    /// Watch a process group the harness just started.
    pub fn guard(&self, pgid: u32) -> Result<()> {
        self.tracker.guard(pgid)
    }

    /// Forget a group the harness has stopped itself (and not yet reaped).
    pub fn release(&self, pgid: u32) {
        self.tracker.release(pgid);
    }

    /// A handle for code that starts processes of its own.
    pub fn tracker(&self) -> Tracker {
        self.tracker.clone()
    }

    /// The run ended normally: the watchdog exits without killing or
    /// deleting anything. Waits for it (off the async threads), so no
    /// process is left behind.
    pub async fn finish(&self) {
        self.tracker.done();
        let child = self.child.lock().unwrap().take();
        if let Some(mut child) = child {
            let _ = tokio::task::spawn_blocking(move || child.wait()).await;
        }
    }
}

/// The `docker` program the harness's own `PATH` finds, as the harness
/// runs it (`server::container`): its full path, so the watchdog's script,
/// with a `PATH` of its own, runs the same one.
fn docker_program() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join("docker")).find(|candidate| {
        std::fs::metadata(candidate).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

impl Drop for Watchdog {
    /// Dropped without [`Watchdog::finish`] (a panic unwinding through the
    /// world): say `done` so it exits; the world stops its own processes.
    fn drop(&mut self) {
        self.tracker.done();
        // Reap it if it has already gone; otherwise it exits on `done`
        // and this process's exit reaps it.
        if let Some(child) = self.child.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let _ = child.try_wait();
        }
    }
}
