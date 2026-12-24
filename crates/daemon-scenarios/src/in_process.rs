//! The daemon's end's kind of machine: `yori_daemon::Daemon` in the
//! harness's own process ([`DaemonRuntime`]), so people can
//! join it with an exact role (`joins(&m, Role::Editor)`), each over a
//! duplex stream with grants the harness keeps. Its socket lets in owners,
//! as `yori daemon`'s does, and its log is its home's `daemon.log`, each line
//! tagged with its name. That is how role scenarios ran before networking
//! existed, without giving the shipped binary any way to claim a role, and
//! CLI people use it as a real machine while protocol people join it as
//! viewers or editors. One started with `.with_process_cap(n)` runs its
//! programs in real `yori holder` processes instead (in the machine's own
//! slice, when there is a user manager), each terminal capped at a tiny
//! test cap set in the daemon's library config: the shipped `yori` has no
//! switch for it.

use crate::shared_build::shared_copy;
use anyhow::{Context as _, Result};
use futures_util::future::BoxFuture;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;
use yori_daemon::platform::limits::Systemd;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, Log, SessionGrants, version};
use yori_net::PublicKey;
use yori_proto::Role;
use yori_proto::test_started::SLICE_VAR;
use yori_scenario::{
    AddedHolders, AddedKind, AddedStart, CHECK_TIMEOUT, DaemonRuntime, Grants, MachineBuilder, MachineSlice,
    PROCESS_TIMEOUT, Preparing, builds_dir, holders, remove_builds, tmp_dir, yori_binary,
};

/// Machines whose daemon runs in the harness's own process, for people with
/// exact roles.
pub trait InProcessMachines {
    /// Run this machine's daemon inside the harness, so people can join it
    /// with an exact role (`joins(&m, Role::Editor)`).
    fn in_process(self) -> Self;

    /// Run this machine's daemon inside the harness with real holder
    /// processes, each terminal capped at `cap` processes (and threads):
    /// a tiny test cap (testing.md, Safety), set in the daemon's config,
    /// never through the shipped `yori`. With a systemd user manager the
    /// holders run in the machine's own capped slice and each terminal
    /// gets a cgroup of its own; without one, the per-user fallback.
    fn with_process_cap(self, cap: u32) -> Self;
}

impl InProcessMachines for MachineBuilder<'_> {
    fn in_process(self) -> Self {
        self.added(kind(None))
    }

    fn with_process_cap(self, cap: u32) -> Self {
        self.added(kind(Some(cap)))
    }
}

/// A machine whose daemon runs in the harness's process: with real holder
/// processes, each terminal capped at `cap` processes, when given.
fn kind(cap: Option<u32>) -> AddedKind {
    let says = match cap {
        None => "starts (in-process daemon)".to_string(),
        Some(cap) => format!("starts (in-process daemon, holder processes, each terminal capped at {cap} processes)"),
    };
    let start = Box::new(move |added: AddedStart| -> BoxFuture<'static, Result<Box<dyn DaemonRuntime>>> {
        Box::pin(async move { Ok(Box::new(InProcessDaemon::start(added, cap).await?) as Box<dyn DaemonRuntime>) })
    });
    AddedKind { says, start }
}

/// An in-process daemon, serving its people.
pub(crate) struct InProcessDaemon {
    daemon: Arc<Daemon>,
    home: PathBuf,
    serving: Arc<Mutex<Vec<JoinHandle<()>>>>,
    /// Accepting connections on the machine's socket.
    listening: Mutex<Option<JoinHandle<()>>>,
    /// Its holders, when they are real processes (a process cap was given).
    holders: Option<RealHolders>,
    /// Its daemon on the run's network, as `yori daemon` runs it: on
    /// loopback (its `config.toml`), on a port the OS picks, while someone
    /// may be let in. Stopped with the machine.
    network: Mutex<Option<yori_daemon::network::OnTheNetwork>>,
}

/// An in-process daemon's real holders' places.
struct RealHolders {
    /// Where its daemon's copies of `yori` for its holders go: on disk,
    /// deleted when the machine stops.
    builds_dir: PathBuf,
    /// The machine's own capped slice its holders run in, when there is a
    /// systemd user manager; otherwise why not.
    slice: std::result::Result<MachineSlice, String>,
}

impl RealHolders {
    fn remove(&self) {
        if let Ok(slice) = &self.slice {
            slice.remove();
        }
        remove_builds(&self.builds_dir);
    }
}

impl InProcessDaemon {
    /// Start one in `added`'s home, with real holders capped at `cap`.
    async fn start(added: AddedStart, cap: Option<u32>) -> Result<InProcessDaemon> {
        let AddedStart { name, home, lan, shell } = added;
        anyhow::ensure!(shell.is_none() || cap.is_some(), "a fixture shell needs separate holder processes");
        let log = tagged_log(&name, &home.join("daemon.log"))?;
        let (mut config, holders) = holder_config(&name, &home, cap).await?;
        config.holder_shell = shell;
        config.log = log.clone();
        // Its device key, trust store and `config.toml` (loopback only) are
        // in its scratch home, as a process machine's are, though nothing
        // else of it outlives it.
        config.identity = Some(home.clone());
        // A port the OS picks, as process machines'.
        config.any_port = true;
        // The run's LAN, never a real one.
        if let Some(at) = lan {
            config.lan = yori_net::nearby::Lan::test(at)?;
        }
        // Relative paths and puts in the machine's scratch home, never yours.
        config.places = yori_daemon::Places { home: home.clone(), put: tmp_dir(&home)? };
        let daemon = match Daemon::start(config).await {
            Ok(daemon) => daemon,
            Err(e) => {
                if let Some(holders) = &holders {
                    holders.remove();
                }
                return Err(e);
            }
        };
        let serving = Arc::new(Mutex::new(Vec::new()));
        let socket = home.join("daemon.sock");
        let listener = Daemon::bind_unix(&socket)?;
        // What `yori daemon` says once it listens.
        log.write(format_args!(
            "yori: in-process daemon listening on {}; this is {}",
            socket.display(),
            daemon.build()
        ));
        let listening = tokio::spawn(accept_owners(daemon.clone(), listener, serving.clone(), log));
        let network = Mutex::new(Some(daemon.listen_on_the_network()));
        Ok(InProcessDaemon { daemon, home, serving, listening: Mutex::new(Some(listening)), holders, network })
    }

    /// The daemon itself, for the daemon's end's own readers of it.
    pub(crate) fn daemon(&self) -> &Daemon {
        &self.daemon
    }
}

impl DaemonRuntime for InProcessDaemon {
    fn kind_name(&self) -> &'static str {
        "in-process"
    }

    fn admit(&self, role: Role, key: PublicKey, shared: Option<Grants>) -> Result<(DuplexStream, Option<Grants>)> {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        let grants = match role {
            Role::Owner => None,
            _ => Some(shared.map_or_else(|| Ok(SessionGrants::default()), session_grants)?),
        };
        let grant = grants.clone().map_or(Grant::Machine, Grant::Sessions);
        let admission = Admission::keyed(grant, key);
        let daemon = self.daemon.clone();
        let task = tokio::spawn(async move {
            // A connection that ends with an error is the daemon's business
            // (it says why to the client); nothing to do here.
            let _ = daemon.serve_admitted(r, w, admission).await;
        });
        self.serving.lock().unwrap().push(task);
        Ok((ours, grants.map(|grants| Arc::new(grants) as Grants)))
    }

    fn grant(&self, grants: &Grants, role: Role, session: &str) {
        let Some(grants) = grants.downcast_ref::<SessionGrants>() else { return };
        // A session that doesn't exist (yet) is granted nothing: the daemon
        // then refuses as it would anyone.
        if let Some(id) = self.daemon.session_id(session) {
            grants.give(id, role);
            // A person with a role in it: the session is shared.
            self.daemon.grants_changed();
        }
    }

    fn is_up(&self) -> bool {
        self.listening.lock().unwrap().as_ref().is_some_and(|task| !task.is_finished())
    }

    fn holders(&self) -> AddedHolders {
        match &self.holders {
            None => AddedHolders::InProcess,
            Some(real) => AddedHolders::Processes { cgroups: real.slice.is_ok() },
        }
    }

    fn stop(&self, before: Vec<u32>) -> BoxFuture<'_, ()> {
        Box::pin(self.stopped(before))
    }

    // Never panics on a lock a panicking thread left poisoned: it runs
    // from destructors.
    fn kill_now(&self) {
        // Its UDP port closes first: nothing more arrives from other machines.
        drop(self.network.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(task) = self.listening.lock().unwrap_or_else(PoisonError::into_inner).take() {
            task.abort();
        }
        for task in self.serving.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            task.abort();
        }
        if let Some(real) = &self.holders {
            holders::kill_now(&self.home);
            real.remove();
        }
        // Waits only for a state file being written (milliseconds).
        self.daemon.stop_writing();
    }
}

impl InProcessDaemon {
    async fn stopped(&self, before: Vec<u32>) {
        // Its UDP port closes first: nothing more arrives from other machines.
        drop(self.network.lock().unwrap().take());
        let listening = self.listening.lock().unwrap().take();
        if let Some(task) = listening {
            task.abort();
            // Its socket is closed once the task is gone.
            let _ = task.await;
        }
        // People have hung up by now, so each connection's serve ends by
        // itself; anything still there after the check timeout is stopped.
        let tasks: Vec<_> = self.serving.lock().unwrap().drain(..).collect();
        for mut task in tasks {
            if tokio::time::timeout(CHECK_TIMEOUT, &mut task).await.is_err() {
                task.abort();
            }
        }
        if let Some(real) = &self.holders {
            // Each exits once its last terminal is forgotten (they all
            // ended); any still running is stopped.
            let mut pids = before;
            pids.extend(holders::find(&self.home).await);
            pids.sort();
            pids.dedup();
            holders::stop(&self.home, pids, PROCESS_TIMEOUT, PROCESS_TIMEOUT).await;
            if let Ok(slice) = &real.slice {
                slice.remove();
            }
            let builds = real.builds_dir.clone();
            let _ = tokio::task::spawn_blocking(move || remove_builds(&builds)).await;
        }
        // It writes nothing in its home from now on, so none of its state
        // files lands while the scratch root is removed.
        let daemon = self.daemon.clone();
        let _ = tokio::task::spawn_blocking(move || daemon.stop_writing()).await;
    }
}

/// The session grants `shared` holds: another connection's of the same
/// person, which this daemon kind made.
fn session_grants(shared: Grants) -> Result<SessionGrants> {
    shared.downcast_ref::<SessionGrants>().cloned().context("grants another kind of machine made")
}

/// Accept connections on an in-process machine's socket as owners, as
/// `yori daemon` does: anyone who can open the private socket is this
/// machine's user.
async fn accept_owners(
    daemon: Arc<Daemon>,
    listener: tokio::net::UnixListener,
    serving: Arc<Mutex<Vec<JoinHandle<()>>>>,
    log: Log,
) {
    while let Ok((stream, _)) = listener.accept().await {
        let (daemon, log) = (daemon.clone(), log.clone());
        // The daemon tells the client why a connection ended; the log says
        // so too, as `yori daemon`'s does. As `yori daemon`'s socket: a call
        // from inside a terminal acts as its starter.
        let task = tokio::spawn(async move {
            if let Err(e) = daemon.serve_local(stream).await {
                log.write(format_args!("yori: connection ended: {e:#}"));
            }
        });
        let mut serving = serving.lock().unwrap();
        serving.retain(|t| !t.is_finished());
        serving.push(task);
    }
}

/// An in-process daemon's log: `<home>/daemon.log`, as a process machine's,
/// with each line tagged with the machine's name (`[studio] …`), since every
/// in-process daemon of a run logs from the same process. The file is private,
/// like the home.
pub(crate) fn tagged_log(machine: &str, path: &Path) -> Result<Log> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    let (file, tag) = (Mutex::new(file), format!("[{machine}]"));
    Ok(Log::to(move |message| {
        let mut text = String::with_capacity(message.len() + tag.len() + 2);
        // A final newline ends the last line; it doesn't start an empty one.
        let message = message.strip_suffix('\n').unwrap_or(message);
        for line in message.split('\n') {
            text.push_str(&tag);
            if !line.is_empty() {
                text.push(' ');
                text.push_str(line);
            }
            text.push('\n');
        }
        // One write per message, so messages from two threads never mix.
        if let Ok(mut file) = file.lock() {
            let _ = file.write_all(text.as_bytes());
        }
    }))
}

async fn holder_config(name: &str, home: &Path, cap: Option<u32>) -> Result<(Config, Option<RealHolders>)> {
    if let Some(cap) = cap {
        let (config, holders) = capped_config(name, home, cap).await?;
        return Ok((config, Some(holders)));
    }
    let config = Config::new(
        None,
        None,
        version::info("in-process"),
        Launch::InProcess,
        yori_client::session_chat::file_kinds(),
    );
    Ok((config, None))
}

/// The config of an in-process daemon whose holders are real processes,
/// each terminal capped at `cap`, and their places.
async fn capped_config(name: &str, home: &Path, cap: u32) -> Result<(Config, RealHolders)> {
    let bin = {
        let _preparing = Preparing::begin();
        yori_binary().await?
    };
    let builds_dir = builds_dir(home, name);
    let copies = builds_dir.join("home-builds");
    std::fs::create_dir_all(&copies)?;
    std::os::unix::fs::symlink(&copies, home.join("builds"))?;
    let holders = RealHolders { builds_dir, slice: MachineSlice::find(home, name) };
    let build = match shared_copy(&bin, home).await {
        Ok(build) => build,
        Err(e) => {
            holders.remove();
            return Err(e.context("copying yori for the holders"));
        }
    };
    let mut config = Config::new(
        Some(home.to_path_buf()),
        None,
        build,
        Launch::Process { exe: bin },
        yori_client::session_chat::file_kinds(),
    );
    // In this process, whose runtime folder is the real one: puts in the home.
    config.places.put = tmp_dir(home)?;
    config.limits.process_cap = cap;
    config.limits.systemd = holders.slice.as_ref().map_err(Clone::clone).and_then(systemd_of);
    Ok((config, holders))
}

/// The user manager, starting the daemon's holders in `slice`.
fn systemd_of(slice: &MachineSlice) -> std::result::Result<Systemd, String> {
    Systemd::find(|k| if k == SLICE_VAR { Some(slice.name().into()) } else { std::env::var_os(k) })
}

#[cfg(test)]
mod tests;
