//! `yori daemon`: the daemon's own process. It takes the home (its lock
//! and its socket, or both as they crossed a restart in place), starts the
//! daemon, serves the socket, and restarts in place onto the next build
//! when the daemon asks.

use super::interrupt::Interrupts;
use super::serving::{InPlace, ReleaseChecking, Stopping, serve};
use super::taking_home::{Held, take_home};
use super::{dir, exe, running, socket};
use crate::settings_for_tests::{ForTests, StartedBy};
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_daemon::platform::inherited_children::{self, ChildPid};
use yori_daemon::platform::reexec::{self, Carried};
use yori_daemon::{Config, Daemon, Launch};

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
///
/// A SIGINT (blocked since `main`, [`super::interrupt`]) stops it at any
/// point: before it holds its home, at once, as there is nothing to let
/// go; while it starts, its start is dropped and its socket removed; and
/// once it serves, cleanly ([`serve`]). One carried across a restart in
/// place stops the next image the same way.
pub async fn run_daemon(start: Start, service: bool, networks: Option<yori_net::relay::SystemNetworks>) -> Result<()> {
    crate::settings_for_tests::take_timers();
    let mut interrupts = Interrupts::watch().context("watching for SIGINT")?;
    let after_handover = matches!(start, Start::AfterHandover);
    let (crossed, installed) = restarted_in_place(start, &interrupts);
    // It will hold this home's private key: a crash never writes a core file
    // of it. Its holders get the old limit back.
    let no_dumps = yori_daemon::platform::dumps::no_core_dumps();
    let home = dir()?;
    let path = socket()?;
    let taking = take_home(&home, &path, after_handover, service);
    let Some(held) = held_home(crossed.as_ref(), &mut interrupts, taking).await? else {
        return Ok(());
    };
    let mut stopping = Stopping::new(interrupts, &path);
    // Connections wait in the socket's backlog until the holders are
    // adopted, so nobody sees a list without their terminals.
    let exe = installed_as(installed)?;
    let starting = started_daemon(home, &path, &exe, service, networks);
    let Some((daemon, for_tests)) = stopping.first(starting).await? else {
        return Ok(());
    };
    let said = Said { path: &path, for_tests, crossed: crossed.as_ref(), no_dumps: &no_dumps };
    serve_held(&daemon, held, &mut stopping, &exe, &said).await
}

/// Announce the daemon and serve the home `held` until it stops, then let
/// go of what it holds: every other machine is told it has gone (a
/// handover told them already), and its UDP port goes before its lock, so
/// the next daemon can take both. A SIGINT while it announces stops it.
async fn serve_held(
    daemon: &Arc<Daemon>,
    held: Held,
    stopping: &mut Stopping,
    exe: &Path,
    said: &Said<'_>,
) -> Result<()> {
    let mut releases = ReleaseChecking::new(checks_releases(said.for_tests.started));
    releases.start(daemon);
    // On the network once there is someone to let in.
    let network = daemon.listen_on_the_network();
    let in_place = InPlace { held: &held, exe, holds: said.for_tests.holds };
    let served = match stopping.first(announce(daemon, said)).await {
        Ok(Some(())) => serve(daemon, stopping, &in_place, &mut releases).await,
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    daemon.let_go_of_the_network().await;
    drop(network);
    // The last thing this daemon lets go of: the next one is waiting for it.
    drop(held.lock);
    served
}

/// What crossed a restart in place, and the binary the first image was
/// started from, if `start` says this image was restarted in place. Its
/// holders get back the core limit the first image had, not the 0 this one
/// inherited, and a SIGINT the image before took is kept in `interrupts`.
fn restarted_in_place(start: Start, interrupts: &Interrupts) -> (Option<Crossed>, Option<PathBuf>) {
    let Start::InPlace(crossed, installed) = start else {
        return (None, None);
    };
    yori_daemon::platform::dumps::had_soft(crossed.carried.core);
    if crossed.carried.sigint_taken {
        interrupts.keep_handed_over();
    }
    (Some(crossed), Some(installed))
}

/// The home's lock and its socket: carried across a restart in place
/// (`crossed`), and so held from the start, else what `taking` them comes
/// to unless a SIGINT comes first. `None`: a SIGINT came first, or another
/// daemon has the home and keeps it ([`take_home`]).
async fn held_home(
    crossed: Option<&Crossed>,
    interrupts: &mut Interrupts,
    taking: impl Future<Output = Result<Option<Held>>>,
) -> Result<Option<Held>> {
    let Some(c) = crossed else {
        return Ok(interrupts.first(taking).await?.flatten());
    };
    Ok(Some(Held {
        lock: yori_daemon::lock::DaemonLock::inherited(&dir()?, c.carried.lock)?,
        listener: inherited_listener(&socket()?, c.carried.socket)?,
    }))
}

/// The binary this daemon was installed as and started from: holders'
/// copies are made again from it, and a restart in place copies the next
/// build from it (never from a path a client names). Restarted in place,
/// the one the first image was started from (`installed`).
fn installed_as(installed: Option<PathBuf>) -> Result<PathBuf> {
    match installed {
        Some(installed) => Ok(installed),
        None => exe(),
    }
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
) -> Result<(Arc<Daemon>, ForTests)> {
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
    let for_tests = crate::settings_for_tests::take(&mut config);
    config.service = service;
    // The process's one hearing of its networks.
    config.networks = networks;
    Ok((Daemon::start(config).await?, for_tests))
}

/// What the daemon says as it starts serving.
struct Said<'a> {
    path: &'a Path,
    for_tests: ForTests,
    crossed: Option<&'a Crossed>,
    /// Why a crash could write a core file, if it could.
    no_dumps: &'a std::result::Result<(), String>,
}

/// Hold there first if a test asked, then say the daemon listens (only
/// now can whoever reads this connect: the scenario harness does), and
/// what it found as it started: what crossed a restart in place, its
/// limits, and a core file it couldn't rule out.
async fn announce(daemon: &Daemon, said: &Said<'_>) -> Result<()> {
    said.for_tests.holds.at("before it says it listens").await?;
    eprintln!("yori: daemon listening on {}; this is {}", said.path.display(), daemon.build());
    crate::settings_for_tests::say(said.for_tests.started);
    if let Some(c) = said.crossed {
        say_crossed(c);
    }
    for line in daemon.limits_said().await {
        eprintln!("yori: {line}");
    }
    if let Err(why) = said.no_dumps {
        eprintln!("yori: a crash of this daemon could write a core file holding this machine's key: {why}");
    }
    Ok(())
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

/// Whether a daemon looks for new releases by itself. Only a release build a
/// person started asks the real releases' host: a debug build, and a daemon a
/// test started, check only a stand-in they are given (`YORI_RELEASES`), as
/// such a daemon never multicasts on a real LAN.
fn checks_releases(started: StartedBy) -> bool {
    crate::release::is_stand_in() || !(cfg!(debug_assertions) || started == StartedBy::Test)
}
