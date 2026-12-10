//! `yori daemon`: the daemon's own process. It takes the home (its lock
//! and its socket, or both as they crossed a restart in place), starts the
//! daemon, serves the socket, and restarts in place onto the next build
//! when the daemon asks.

use super::{dir, exe, running, socket};
use crate::settings_for_tests::StartedBy;
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use yori_daemon::platform::inherited_children::{self, ChildPid};
use yori_daemon::platform::reexec::{self, Carried};
use yori_daemon::{Config, Daemon, Launch};

/// How long a daemon started by `yori restart` waits for the one handing
/// over to it to exit and let go of the home.
const HANDOVER_WAIT: Duration = Duration::from_secs(20);

/// How `yori daemon` starts.
pub enum Start {
    /// Of its own: it refuses if another daemon runs for the home.
    Fresh,
    /// Started by `yori restart` (`--after-handover`): it waits for the
    /// daemon handing over to let go of the home.
    AfterHandover,
    /// Restarted in place (`--in-place`): this process was the daemon
    /// before the exec, and its lock and socket crossed it. With it, the
    /// binary the first image was started from (`--installed`), which the
    /// next restart in place copies from again.
    InPlace(Crossed, PathBuf),
}

/// What a daemon restarted in place found open when it started, before
/// anything of its own was.
pub struct Crossed {
    carried: Carried,
    /// The lock's and the socket's descriptors, with what each is.
    kept: Vec<(std::os::fd::RawFd, String)>,
    /// Any other descriptor the image before left open by mistake, and
    /// whether it was closed (Linux) or only made close-on-exec (macOS).
    left: Vec<(std::os::fd::RawFd, String, bool)>,
    /// The processes the images before started that are still this
    /// process's children, listed before this image starts any of its
    /// own ([`inherited_children::list`]), or why they couldn't be.
    children: std::io::Result<BTreeSet<ChildPid>>,
}

/// First thing in a daemon restarted in place, before the async runtime:
/// read what was carried (`--in-place`), and put away every descriptor
/// past the standard three but the lock and the socket (closed on Linux,
/// close-on-exec on macOS: [`reexec::put_away`]), saying which; and list
/// the children the images before left it.
pub fn crossed(carried: &str) -> Result<Crossed> {
    let carried = Carried::parse(carried).context("reading --in-place")?;
    let (mut kept, mut left) = (Vec::new(), Vec::new());
    for (fd, what) in reexec::open_descriptors() {
        if fd == carried.lock || fd == carried.socket {
            kept.push((fd, what));
        } else {
            let closed = reexec::put_away(fd);
            left.push((fd, what, closed));
        }
    }
    Ok(Crossed { carried, kept, left, children: inherited_children::list() })
}

/// Wait for the processes the images before this one started, still
/// this process's children ([`Crossed::children`]), as each exits, saying
/// how many there are.
fn reap_inherited(children: &std::io::Result<BTreeSet<ChildPid>>) {
    let children = match children {
        Ok(children) if children.is_empty() => return,
        Ok(children) => children.clone(),
        Err(e) => {
            eprintln!("yori: couldn't list the processes the images before started, so none is waited for: {e}");
            return;
        }
    };
    let pids: Vec<String> = children.iter().map(ChildPid::to_string).collect();
    eprintln!("yori: waiting for each process the images before started as it exits: pids {}", pids.join(", "));
    tokio::spawn(async move {
        if let Err(e) = inherited_children::reap_as_they_exit(children, &yori_daemon::Log::stderr()).await {
            eprintln!("yori: stopped waiting for the processes the images before started: {e}");
        }
    });
}

/// The listening socket at `path` that crossed a restart in place on `fd`,
/// checked to be that socket, close-on-exec again.
fn inherited_listener(path: &Path, fd: std::os::fd::RawFd) -> Result<std::os::unix::net::UnixListener> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: the image before passed this descriptor for its socket, and
    // nothing else in this process owns it.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
    let addr = listener.local_addr().with_context(|| format!("descriptor {fd} isn't a socket"))?;
    if addr.as_pathname() != Some(path) {
        bail!("descriptor {fd} isn't the socket {}", path.display());
    }
    // SAFETY: F_GETFD/F_SETFD on the descriptor `listener` owns.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
    }
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// `yori daemon`. First of all it takes the home's lock (one daemon per
/// home), before it binds the socket or adopts a holder; after a handover
/// (`yori restart` starts it so) it waits for the daemon handing over to
/// let go of it; restarted in place, it has both already. `service`: its
/// service manager started it, so it restarts in place. `networks`: the
/// process's one hearing of its networks, for its listener and dialers.
pub async fn run_daemon(start: Start, service: bool, networks: Option<yori_net::relay::SystemNetworks>) -> Result<()> {
    crate::settings_for_tests::take_timers();
    let after_handover = matches!(start, Start::AfterHandover);
    let (crossed, installed) = match start {
        Start::InPlace(c, installed) => (Some(c), Some(installed)),
        _ => (None, None),
    };
    // Its holders get back the core limit the first image had, not the 0
    // this one inherited.
    if let Some(c) = &crossed {
        yori_daemon::platform::dumps::had_soft(c.carried.core);
    }
    // It will hold this home's private key: a crash never writes a core file
    // of it. Its holders get the old limit back.
    let no_dumps = yori_daemon::platform::dumps::no_core_dumps();
    let home = dir()?;
    let path = socket()?;
    let held = match &crossed {
        Some(c) => Held {
            lock: yori_daemon::lock::DaemonLock::inherited(&home, c.carried.lock)?,
            listener: inherited_listener(&path, c.carried.socket)?,
        },
        None => match take_home(&home, &path, after_handover, service).await? {
            Some(held) => held,
            None => return Ok(()),
        },
    };
    // Connections wait in the socket's backlog until the holders are
    // adopted, so nobody sees a list without their terminals.
    // The binary it was installed as and started from: holders' copies are
    // made again from it, and a restart in place copies the next build
    // from it (never from a path a client names). Restarted in place, the
    // one the first image was started from.
    let exe = match installed {
        Some(installed) => installed,
        None => exe()?,
    };
    let (daemon, started) = started_daemon(home, &path, &exe, service, networks).await?;
    let mut releases = ReleaseChecking { on: checks_releases(started), checks: None };
    releases.start(&daemon);
    // On the network once there is someone to let in.
    let network = daemon.listen_on_the_network();
    say_started(&daemon, &path, started, crossed.as_ref(), &no_dumps).await;
    let served = serve(&daemon, &held, &path, &exe, &mut releases).await;
    // Every other machine is told it has gone (a handover told them
    // already), and its UDP port goes before its lock, so the next
    // daemon can take both.
    daemon.let_go_of_the_network().await;
    drop(network);
    // The last thing this daemon lets go of: the next one is waiting for it.
    drop(held.lock);
    served
}

/// What a daemon holds of its home while it runs: its lock and its
/// listening socket, both of which cross a restart in place.
struct Held {
    lock: yori_daemon::lock::DaemonLock,
    listener: std::os::unix::net::UnixListener,
}

/// Take the home at `home` of its own, with its socket at `path`: its lock,
/// after a handover once the daemon handing over lets go of it, and a
/// socket bound afresh. `None`: another daemon has it and keeps it, as
/// this one, started by its service manager, says.
async fn take_home(home: &Path, path: &Path, after_handover: bool, service: bool) -> Result<Option<Held>> {
    let locking = home.to_path_buf();
    let lock = tokio::task::spawn_blocking(move || match after_handover {
        true => yori_daemon::lock::DaemonLock::take_within(&locking, HANDOVER_WAIT),
        false => yori_daemon::lock::DaemonLock::try_take(&locking),
    })
    .await??;
    let Some(lock) = lock else {
        match after_handover {
            true => bail!(
                "the daemon handing over didn't let go of {} within {} s",
                home.display(),
                HANDOVER_WAIT.as_secs()
            ),
            // Its service manager started it (at login, or after a
            // failure) while another daemon has the home: that one
            // keeps it. Exiting 0 says so without the manager
            // starting this one again and again.
            false if service => {
                eprintln!(
                    "yori: a daemon is already running for this home ({}), so this one, started by its \
                     service manager, isn't needed: exiting",
                    home.display()
                );
                return Ok(None);
            }
            false => bail!("a daemon is already running for this home ({})", home.display()),
        }
    };
    // With the lock held, any socket file is a dead daemon's.
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(Some(Held { lock, listener: Daemon::bind_unix(path)?.into_std()? }))
}

/// The daemon started for `home`, at the socket `path`, from `exe`, and
/// who started it. The build is worked out once, now, from the binary
/// this process runs, and its holders start from a copy checked to be
/// those bytes: replacing the binary on disk later changes neither.
async fn started_daemon(
    home: PathBuf,
    path: &Path,
    exe: &Path,
    service: bool,
    networks: Option<yori_net::relay::SystemNetworks>,
) -> Result<(Arc<Daemon>, StartedBy)> {
    // Beside its lock, before it serves: how it was started, for `yori stop`.
    crate::service_start::ServiceStart::of_this_daemon(service).write(&home, std::process::id())?;
    let (copying, from) = (home.clone(), running()?);
    let build = tokio::task::spawn_blocking(move || yori_daemon::holder::builds::prepare(&copying, &from))
        .await
        .context("working out which build this is")??;
    let mut config = Config::new(
        Some(home),
        Some(path.to_path_buf()),
        build,
        Launch::Process { exe: exe.to_path_buf() },
        yori_client::session_chat::file_kinds(),
    );
    config.limits = yori_daemon::Limits::from_env();
    // `Update` runs this binary's `yori update`.
    config.updater = Some(exe.to_path_buf());
    let started = crate::settings_for_tests::take(&mut config);
    config.service = service;
    // The process's one hearing of its networks.
    config.networks = networks;
    Ok((Daemon::start(config).await?, started))
}

/// A daemon's checks for new releases: stopped while it restarts in
/// place, and started again if that fails.
struct ReleaseChecking {
    /// Whether it checks at all ([`checks_releases`]).
    on: bool,
    checks: Option<yori_daemon::release_check::ReleaseChecks>,
}

impl ReleaseChecking {
    fn start(&mut self, daemon: &Arc<Daemon>) {
        self.checks = self.on.then(|| daemon.check_for_releases()).flatten();
    }

    fn stop(&mut self) {
        drop(self.checks.take());
    }
}

/// Say the daemon listens (only now can whoever reads this connect: the
/// scenario harness does), and what it found as it started: what crossed
/// a restart in place, its limits, and a core file it couldn't rule out.
async fn say_started(
    daemon: &Daemon,
    path: &Path,
    started: StartedBy,
    crossed: Option<&Crossed>,
    no_dumps: &std::result::Result<(), String>,
) {
    eprintln!("yori: daemon listening on {}; this is {}", path.display(), daemon.build());
    crate::settings_for_tests::say(started);
    if let Some(c) = crossed {
        say_crossed(c);
    }
    for line in daemon.limits_said().await {
        eprintln!("yori: {line}");
    }
    if let Err(why) = no_dumps {
        eprintln!("yori: a crash of this daemon could write a core file holding this machine's key: {why}");
    }
}

/// What crossed a restart in place, and what the image before left open;
/// and the processes it left are waited for.
fn say_crossed(c: &Crossed) {
    let kept: Vec<String> = c.kept.iter().map(|(fd, what)| format!("descriptor {fd} ({what})")).collect();
    eprintln!(
        "yori: restarted in place as pid {}: across the exec it kept only {}",
        std::process::id(),
        kept.join(" and ")
    );
    for (fd, what, closed) in &c.left {
        match closed {
            true => eprintln!("yori: closed descriptor {fd} ({what}), which the image before left open"),
            false => eprintln!(
                "yori: descriptor {fd} ({what}), which the image before left open, is close-on-exec now \
                 (macOS keeps some descriptors of its own)"
            ),
        }
    }
    reap_inherited(&c.children);
}

/// Serve the socket at `path` until the daemon is handed over, stopped or
/// stops, restarting in place onto the next build whenever it asks (and
/// carrying on as it is if that fails). How serving ended.
async fn serve(
    daemon: &Arc<Daemon>,
    held: &Held,
    path: &Path,
    exe: &Path,
    releases: &mut ReleaseChecking,
) -> Result<()> {
    loop {
        // The socket is served through a copy of its descriptor, so a
        // restart in place still has it once serving stops.
        let serving = tokio::net::UnixListener::from_std(held.listener.try_clone()?)?;
        let served = tokio::select! {
            r = daemon.clone().serve_unix(serving) => r,
            // The socket is the next daemon's now: leave it alone.
            _ = daemon.handed_over() => Ok(()),
            _ = tokio::signal::ctrl_c() => {
                let _ = std::fs::remove_file(path);
                Ok(())
            }
        };
        let Some((copy, successor)) = served.is_ok().then(|| daemon.in_place()).flatten() else {
            return served;
        };
        // The same process, the next build: its service manager keeps
        // tracking it. A check for a
        // release is stopped here; if its process hasn't been waited
        // for by the exec, the next image waits for it, as for every
        // child this image leaves.
        releases.stop();
        let failed = restart_in_place(held, exe, &copy, &successor.build).await;
        eprintln!("yori: couldn't restart in place onto {successor} ({failed}); carrying on as {}", daemon.build());
        daemon.carry_on_after_failed_exec(&failed).await;
        releases.start(daemon);
    }
}

/// Exec the copy of the next build at `copy`, checked to be `build`, as
/// this process, carrying `held` across: only returns, saying why, if
/// that failed.
async fn restart_in_place(held: &Held, exe: &Path, copy: &Path, build: &str) -> String {
    let carried = Carried {
        lock: held.lock.as_raw_fd(),
        socket: held.listener.as_raw_fd(),
        core: yori_daemon::platform::dumps::soft_before(),
    };
    let mut args: Vec<std::ffi::OsString> =
        ["daemon", "--service", "--in-place", &carried.arg(), "--installed"].iter().map(Into::into).collect();
    args.push(exe.into());
    // The copy is hashed again now, and (on Linux) that open file is
    // what runs.
    let (checking, checked_build) = (copy.to_path_buf(), build.to_string());
    let checked = tokio::task::spawn_blocking(move || reexec::open_checked(&checking, &checked_build)).await;
    match checked.map_err(anyhow::Error::from).and_then(|r| r) {
        Ok(file) => reexec::exec(&file, copy, build, &args, &[carried.lock, carried.socket]).to_string(),
        Err(e) => format!("{e:#}"),
    }
}

/// Whether a daemon looks for new releases by itself. Only a release build a
/// person started asks the real releases' host: a debug build, and a daemon a
/// test started, check only a stand-in they are given (`YORI_RELEASES`), as
/// such a daemon never multicasts on a real LAN.
fn checks_releases(started: StartedBy) -> bool {
    crate::release::is_stand_in() || !(cfg!(debug_assertions) || started == StartedBy::Test)
}
