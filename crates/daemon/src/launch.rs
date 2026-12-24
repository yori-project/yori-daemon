//! This build's holder: started when a terminal first needs it (in a scope
//! of the user manager's where there is one), said hello to, and the copies
//! of builds nobody runs any more pruned.

use crate::config::Launch;
use crate::link::{Approach, Handshake, Link, Spoken, Unspoken};
use crate::log::log;
use crate::task_guard::TaskGuard;
use crate::version::release_of;
use crate::{Daemon, holder, platform};
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::holder::Hello;
use yori_proto::major::Major;
use yori_proto::{self as proto, BuildInfo};

/// How long a holder process this daemon started may take to say it is
/// ready, unless it ends first (seen at once). Its start is the exec of
/// the whole binary, which a loaded machine pages in slowly (a debug build
/// under a full test run took over 5 s, the hello's wait it used to
/// share); one that hangs before it listens is the only one that
/// waits this long.
const HOLDER_START_WAIT: Duration = Duration::from_secs(60);

impl Daemon {
    /// The holder new terminals start in: this build's, started if needed.
    pub(crate) async fn current_holder(&self) -> Result<Arc<Link>> {
        let _one = self.holders.launching.lock().await;
        let mine = &self.config.build.build;
        if let Some(link) = self.holders.links.lock().unwrap().iter().find(|l| l.build() == mine && l.is_open()) {
            return Ok(link.clone());
        }
        let link = self.launch().await.context("starting a holder")?;
        self.holders.links.lock().unwrap().push(link.clone());
        Ok(link)
    }

    /// A holder in this process, made off the async threads (it counts the
    /// user's processes, reading every process's status).
    async fn in_process_holder(&self) -> Result<Arc<holder::Holder>> {
        let BuildInfo { version, build, .. } = self.config.build.clone();
        let (cap, tasks, log) =
            (self.config.limits.process_cap, self.config.limits.user_tasks, self.config.log.clone());
        let made = tokio::task::spawn_blocking(move || holder::Holder::in_process(&version, &build, cap, tasks, log));
        Ok(made.await?)
    }

    async fn launch(&self) -> Result<Arc<Link>> {
        match (&self.config.launch, &self.config.home) {
            (Launch::InProcess, None) => self.launch_in_process().await,
            (Launch::InProcess, Some(home)) => self.launch_in_process_at(home).await,
            (Launch::Process { .. }, None) => bail!("a daemon without a home can't start holder processes"),
            (Launch::Process { exe }, Some(home)) => {
                let pid = self.start_holder_process(exe, home).await?;
                let path = holder::socket(home, pid);
                let (r, w) = tokio::net::UnixStream::connect(&path)
                    .await
                    .with_context(|| format!("connecting to the holder {}", path.display()))?
                    .into_split();
                self.connect_new(r, w, Some(path)).await
            }
        }
    }

    /// A holder in this process for a daemon without a home, over a stream
    /// in memory.
    async fn launch_in_process(&self) -> Result<Arc<Link>> {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        // Ends when this daemon's end of the stream closes.
        let held = self.in_process_holder().await?;
        let serving = tokio::spawn(async move {
            let _ = held.serve(r, w).await;
        });
        self.holders.in_process.lock().unwrap().push(serving);
        let (r, w) = tokio::io::split(ours);
        self.connect_new(r, w, None).await
    }

    /// A holder in this process listening in `home`, as a holder process
    /// would.
    async fn launch_in_process_at(&self, home: &Path) -> Result<Arc<Link>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        holder::make_dir(home)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = holder::dir(home).join(format!("in-process-{}-{n}.sock", std::process::id()));
        let listener = holder::listen(&path)?;
        // Outlives this daemon on purpose, as a holder process
        // would; it ends once its last terminal is forgotten.
        let held = self.in_process_holder().await?;
        let socket = path.clone();
        let serving = tokio::spawn(async move {
            let _ = held.serve_unix(listener).await;
            let _ = std::fs::remove_file(&socket);
            let _ = std::fs::remove_file(holder::major_file(&socket));
        });
        self.holders.in_process.lock().unwrap().push(serving);
        let (r, w) = tokio::net::UnixStream::connect(&path).await?.into_split();
        self.connect_new(r, w, Some(path)).await
    }

    /// Run `exe holder` in its own session (so it outlives this daemon and
    /// no terminal's hangup reaches it) and wait for it to say it's ready:
    /// in a delegated systemd scope of its own in the slice, if there is a
    /// user manager, so it can give each terminal a cgroup; directly
    /// otherwise, or if that fails (then its programs get `RLIMIT_NPROC`).
    async fn start_holder_process(&self, exe: &Path, home: &Path) -> Result<u32> {
        // Tried for every holder: one failure doesn't give up on scopes.
        let why = match &self.config.limits.systemd {
            Ok(systemd) => match self.start_holder_once(exe, home, Ok(systemd)).await {
                Ok(pid) => return Ok(pid),
                Err(e) => {
                    let why = format!("starting it in a scope of its own failed ({e:#})");
                    log!(self.config.log, "yori: {why}; starting this holder directly, without cgroups");
                    why
                }
            },
            Err(why) => why.clone(),
        };
        self.start_holder_once(exe, home, Err(&why)).await
    }

    /// Start one holder, in a scope of `systemd`'s or (with why not) directly.
    async fn start_holder_once(
        &self,
        exe: &Path,
        home: &Path,
        systemd: std::result::Result<&platform::limits::Systemd, &str>,
    ) -> Result<u32> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let build = &self.config.build.build;
        holder::make_dir(home)?;
        // Always the build's own copy, checked (and made again if need be)
        // off the async threads: it reads the whole binary.
        let (h, e, b, log) = (home.to_path_buf(), exe.to_path_buf(), build.clone(), self.config.log.clone());
        let copy = tokio::task::spawn_blocking(move || holder::builds::ensure(&h, &e, &b, &log)).await??;
        let log_path = holder::log_file(home, build);
        let log = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&log_path)?;
        let mut cmd = self.holder_command(&copy, home, systemd);
        cmd.stderr(log);
        let mut child = cmd.spawn().with_context(|| format!("running {} holder", copy.display()))?;
        let pid = child.id().context("the holder exited at once")?;
        let ready = said_ready(&mut child).await?;
        if !ready {
            // Never left to come up later with nothing to hold.
            let _ = child.start_kill();
        }
        // Reap it whenever it exits; this daemon is its parent.
        self.holders.reapers.lock().unwrap().push(TaskGuard::spawn(async move {
            let _ = child.wait().await;
        }));
        if !ready {
            bail!("the holder didn't start; see {}", log_path.display());
        }
        Ok(pid)
    }

    /// The command that runs holder `copy` for `home`, in a scope of
    /// `systemd`'s or (with why not) directly, in a session of its own,
    /// reading nothing and saying it is ready on its stdout.
    fn holder_command(
        &self,
        copy: &Path,
        home: &Path,
        systemd: std::result::Result<&platform::limits::Systemd, &str>,
    ) -> tokio::process::Command {
        let build = &self.config.build.build;
        let mut cmd = match systemd {
            Ok(systemd) => tokio::process::Command::from(systemd.scoped("yori-holder", true, copy)),
            Err(_) => tokio::process::Command::from(platform::command::new(copy)),
        };
        // `holder --home <home>` first: that is how tests and the harness
        // know a home's holders.
        cmd.arg("holder").arg("--home").arg(home).arg("--build").arg(build);
        match systemd {
            Ok(_) => cmd.arg("--cgroup"),
            Err(why) => cmd.arg("--no-cgroup-because").arg(why),
        };
        let cap = platform::limits::checked_cap(self.config.limits.process_cap);
        if cap != platform::limits::PROCESS_CAP {
            cmd.arg("--process-cap").arg(cap.to_string());
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            // A daemon started inside a terminal carries its token; its
            // holders must not, or they would end with that terminal.
            .env_remove(holder::sweep::TOKEN_VAR)
            // A switch this daemon ignored is never passed on.
            .env_remove(proto::timers::SWITCH_VAR);
        // On the short timers (a test's), its holders are too: an
        // in-process daemon's came from no environment.
        if let Some((k, v)) = proto::timers::pass_on() {
            cmd.env(k, v);
        }
        #[cfg(feature = "test-hooks")]
        if let Some(shell) = &self.config.holder_shell {
            cmd.env("SHELL", shell);
        }
        // The daemon holds the key and writes no core file; its holders (and
        // the programs they run) get the limit it had before.
        // SAFETY: setsid and setrlimit are async-signal-safe and touch no memory of ours.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                platform::dumps::restore_in_child();
                // Nothing past the standard three: not the home's lock or
                // socket, even while a restart in place has them open to
                // cross its exec.
                platform::fds::close_on_exec_from(3);
                Ok(())
            });
        }
        cmd
    }

    /// Say hello to a holder this daemon just started and start reading it.
    /// It started from this build's checked copy, so it is this build, and
    /// speaks major 1.
    async fn connect_new<R, W>(&self, r: R, w: W, socket: Option<PathBuf>) -> Result<Arc<Link>>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let major = Major::One.number().into();
        match Link::connect(r, w, &self.approach(), major, socket).await {
            Handshake::Unspoken(Unspoken { why, .. }) => bail!("the new holder can't be spoken to: {why}"),
            Handshake::Spoken(Spoken { link, held, rd }) => {
                link.delay_watches(self.config.watch_delay);
                if !held.is_empty() {
                    bail!("a new holder already had terminals");
                }
                link.start(rd, self.me.clone());
                Ok(link)
            }
        }
    }

    /// How this daemon approaches its holders: its hello, which says its
    /// release alone ([`release_of`]), its whole version for legacy's
    /// hello, how long it waits for theirs, and its log.
    pub(crate) fn approach(&self) -> Approach {
        let BuildInfo { version, build, .. } = &self.config.build;
        Approach {
            hello: Hello::new(release_of(version), build),
            version: version.clone(),
            wait: self.config.holder_hello_wait,
            log: self.config.log.clone(),
        }
    }

    /// Remove the copies of builds with no daemon or holder left
    /// ([`holder::builds::prune`]): this daemon's build and every build
    /// whose holder still runs (answering or not) are kept. Only for holder
    /// processes, and not while a holder's build is unknown. Off the async
    /// threads: it removes whole binaries.
    pub(crate) fn prune_builds(&self) {
        let (Launch::Process { .. }, Some(_)) = (&self.config.launch, &self.config.home) else { return };
        // What to keep is worked out where the pruning runs, under the
        // pruning lock, so a restart in place that names its build meanwhile
        // (under the same lock) never has its copy pruned.
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(d) = me.upgrade() {
                d.prune_builds_now();
            }
        });
    }

    /// [`Daemon::prune_builds`], here and now (off the async threads).
    fn prune_builds_now(&self) {
        let (Launch::Process { .. }, Some(home)) = (&self.config.launch, &self.config.home) else { return };
        let _one = self.handover.pruning.lock().unwrap();
        let mut keep = BTreeSet::from([self.config.build.build.clone()]);
        keep.extend(self.holders.links.lock().unwrap().iter().map(|l| l.build().to_string()));
        // The build a restart in place is about to exec.
        keep.extend(self.handover.in_place.lock().unwrap().iter().map(|p| p.successor.build.clone()));
        keep.extend(self.handover.released.lock().unwrap().iter().map(|l| l.build().to_string()));
        for u in self.holders.unanswered.lock().unwrap().values() {
            if u.info.build == "?" {
                return;
            }
            keep.insert(u.info.build.clone());
        }
        holder::builds::prune(home, &keep, &self.config.log);
    }
}

/// Whether holder `child` said it is ready, on its stdout.
async fn said_ready(child: &mut tokio::process::Child) -> Result<bool> {
    use tokio::io::AsyncBufReadExt as _;
    let stdout = child.stdout.take().context("no stdout from the holder")?;
    let mut line = String::new();
    let mut lines = tokio::io::BufReader::new(stdout);
    // Ready, or ended: a holder still starting (a machine under load
    // paging in its binary) is waited for, its end seen at once; only
    // one that hangs before it listens meets the deadline.
    let ready = tokio::select! {
        r = tokio::time::timeout(HOLDER_START_WAIT, lines.read_line(&mut line)) => matches!(r, Ok(Ok(_))) && line.trim() == "ready",
        _ = child.wait() => false,
    };
    Ok(ready)
}
