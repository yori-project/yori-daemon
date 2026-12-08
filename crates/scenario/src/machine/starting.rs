//! Starting a machine and its daemon: its home with the stand-ins and a copy
//! of the build, and its daemon, as a process of its own or of a kind its
//! end adds ([`super::runtime`]).

use super::builds::{Preparing, builds_dir, place_build, remove_builds};
use super::reachable;
use super::runtime::{AddedKind, AddedStart};
use super::settings::{Settings, from_the_run, path_for};
use super::stopping::{kill_group, stop_daemon};
use super::{
    Binary, DAEMON_START_TIMEOUT, FromTheRun, GIT_ISOLATION, Inner, Kind, Machine, Process, Running, valid_name,
    without,
};
use crate::client::{self};
use crate::net::Endpoint;
use crate::paths;
use crate::slice::MachineSlice;
use crate::stand_ins::install_stand_ins;
use crate::watchdog::Watchdog;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWriteExt as _, BufReader};
use tokio::sync::oneshot;

impl Machine {
    /// Start a machine with a fresh home (already checked to be inside the
    /// scratch root). Process mode needs the watchdog to guard the daemon.
    pub(crate) async fn start(
        name: &str,
        home: PathBuf,
        (added, settings): (Option<AddedKind>, Settings),
        run: FromTheRun,
    ) -> Result<Machine> {
        let FromTheRun { steps, watchdog, checks, builds } = run;
        if !valid_name(name) {
            bail!("a machine name is up to 16 lower case letters, digits and dashes, not {name:?}");
        }
        settings.write(&home, name).await?;
        install_stand_ins(&home, &paths::yori_binary().await?)?;
        if !settings.without.is_empty() {
            without::leave_out(&home, &settings.without)?;
        }
        let kind = match added {
            Some(added) => {
                let start = AddedStart { name: name.to_string(), home: home.clone(), lan: settings.lan };
                Kind::Added((added.start)(start).await?)
            }
            None => {
                let watchdog = watchdog.context("process machines need the watchdog")?;
                let bin = daemon_binary(&settings).await?;
                // The copies its daemons keep for their holders (about 100 MB
                // each in a debug build) go on disk beside the machine's
                // builds, not in `/tmp`; the first is a link to one copy
                // made once for the run where its end places one, so the
                // daemon listens without copying itself (`PlacesBuilds`).
                let builds_dir = builds_dir(&home, name);
                let copies = builds_dir.join("home-builds");
                std::fs::create_dir_all(&copies)?;
                std::os::unix::fs::symlink(&copies, home.join("builds"))?;
                // Another build's daemon copies itself.
                if let Some(placing) = builds.as_ref().filter(|_| settings.binary.is_none())
                    && let Err(e) = place_build(placing, &bin, &home).await
                {
                    remove_builds(&builds_dir);
                    return Err(e);
                }
                let slice = MachineSlice::make(&home, name);
                let run = from_the_run(settings.lan, settings.releases.as_deref());
                let running = match start_daemon(name, &home, &bin, &watchdog, slice.as_ref(), run).await {
                    Ok(running) => running,
                    Err(e) => {
                        remove_builds(&builds_dir);
                        if let Some(slice) = &slice {
                            slice.remove();
                        }
                        return Err(e);
                    }
                };
                Kind::Process(Box::new(Process {
                    watchdog,
                    running: Mutex::new(Some(running)),
                    binary: Mutex::new(Binary::at(bin).await),
                    builds: AtomicU32::new(0),
                    builds_dir,
                    slice,
                }))
            }
        };
        Ok(Machine(Arc::new(Inner {
            name: name.into(),
            home,
            steps,
            kind,
            endpoint: Endpoint::default(),
            lan: settings.lan,
            releases: settings.releases,
            checks,
        })))
    }
}

/// The `yori` a machine's daemon runs: the one it was built with
/// (`MachineBuilder::running`), else this build's.
async fn daemon_binary(settings: &Settings) -> Result<PathBuf> {
    if let Some(yori) = &settings.binary {
        return Ok(yori.clone());
    }
    let _preparing = Preparing::begin();
    paths::yori_binary().await
}

/// Start `bin daemon` for `home`, in its own process group, guarded by
/// the watchdog, and wait until it says it's listening. Its environment is
/// only what it needs: `YORI_HOME` and `HOME` both point at the scratch
/// home, so nothing can fall back to the real `~/.yori`, and what the run
/// gives it (`from_run`: its LAN and release host). With a machine slice, it
/// runs in a scope there and starts its holders there too.
pub(super) async fn start_daemon(
    name: &str,
    home: &Path,
    bin: &Path,
    watchdog: &Watchdog,
    slice: Option<&MachineSlice>,
    from_run: Vec<(&'static str, String)>,
) -> Result<Running> {
    let mut cmd = match slice {
        Some(slice) => slice.daemon(bin),
        None => tokio::process::Command::new(bin),
    };
    cmd.arg("daemon")
        .env_clear()
        // The short timers, as the harness (`yori_proto::timers`), and the mark
        // of a test's daemon, which alone takes them.
        .envs(yori_proto::timers::pass_on())
        .env(yori_proto::test_started::TEST_STARTED_VAR, "1")
        .env("YORI_HOME", home)
        .env("HOME", home)
        .env("TMPDIR", tmp_dir(home)?)
        .env(yori_proto::test_started::PUT_BASE_VAR, tmp_dir(home)?)
        // Its network endpoint on a port the OS picks.
        .envs(reachable::on_the_runs_network(home))
        .env("PATH", path_for(home))
        .envs(GIT_ISOLATION)
        .env("SHELL", "/bin/sh")
        .env("USER", name)
        .envs(from_run);
    if let Some(slice) = slice {
        cmd.envs(slice.env());
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting {} daemon", bin.display()))?;
    let pid = child.id().context("the daemon exited at once")?;
    if let Err(e) = watchdog.guard(pid) {
        kill_group(pid);
        return Err(e);
    }

    let log_path = home.join("daemon.log");
    let (ready_tx, ready) = oneshot::channel();
    let stdout = child.stdout.take().context("no stdout")?;
    let stderr = child.stderr.take().context("no stderr")?;
    let logging = vec![
        tokio::spawn(copy_log(stdout, log_path.clone(), None)),
        tokio::spawn(copy_log(stderr, log_path.clone(), Some(ready_tx))),
    ];
    let mut running = Running { pid, child: Some(child), cmdline: None, logging };

    enum Start {
        Listening,
        Exited,
        TooSlow,
    }
    let listening = async {
        let Some(child) = running.child.as_mut() else { return Start::Exited };
        tokio::select! {
            r = ready => if r.is_ok() { Start::Listening } else { Start::TooSlow },
            _ = child.wait() => Start::Exited,
        }
    };
    let why = match tokio::time::timeout(DAEMON_START_TIMEOUT, listening).await.unwrap_or(Start::TooSlow) {
        Start::Listening => return Ok(running),
        Start::Exited => {
            // Already reaped: its id may belong to someone else now, so it
            // is never signalled again; the watchdog forgets it at once.
            watchdog.release(pid);
            for task in std::mem::take(&mut running.logging) {
                let _ = task.await;
            }
            "exited before it was listening".to_string()
        }
        Start::TooSlow => {
            stop_daemon(running, watchdog).await;
            format!("didn't start listening within {}", client::secs(DAEMON_START_TIMEOUT))
        }
    };
    let log = tokio::fs::read_to_string(&log_path).await.unwrap_or_default();
    bail!("{name}'s daemon {why}; its log:\n{log}")
}

/// The machine's own temporary folder (its daemon's `TMPDIR`, where puts
/// go), made if need be: inside its scratch home.
pub fn tmp_dir(home: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = home.join("tmp");
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    // Private whatever the umask: a put base others may write to is refused.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("making {} private", dir.display()))?;
    Ok(dir)
}

/// Copy a daemon's output to its log, and say when it reports listening
/// (it prints that only once its socket accepts connections). Each line
/// also goes to `daemon.timed.log` beside it, after the UTC time it was
/// read: the daemon's own log has no times, and a failure's story is read
/// against them.
async fn copy_log(from: impl AsyncRead + Unpin, path: PathBuf, mut ready: Option<oneshot::Sender<()>>) {
    let open = |path: PathBuf| async move { tokio::fs::OpenOptions::new().create(true).append(true).open(path).await };
    let (Ok(mut log), Ok(mut timed)) = (open(path.clone()).await, open(path.with_file_name(TIMED_LOG)).await) else {
        return;
    };
    let mut lines = BufReader::new(from).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.contains("daemon listening on")
            && let Some(tx) = ready.take()
        {
            let _ = tx.send(());
        }
        let at = crate::report::stamp::Stamp::of(std::time::SystemTime::now()).rfc3339();
        if log.write_all(format!("{line}\n").as_bytes()).await.is_err()
            || timed.write_all(format!("{at} {line}\n").as_bytes()).await.is_err()
        {
            return;
        }
    }
    let _ = log.flush().await;
    let _ = timed.flush().await;
}

/// Beside `daemon.log`: its lines, each after the time it was read.
pub(crate) const TIMED_LOG: &str = "daemon.timed.log";
