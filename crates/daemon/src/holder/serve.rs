//! Serving daemons: one connection at a time, claimed and settled once it
//! ends, the daemons' pids spared by every sweep, and `yori holder` itself.

use super::capping::Limiting;
use super::output::{Watching, adopt_hold};
use super::{Holder, exec, make_dir, socket};
use crate::TaskGuard;
use crate::log::{Log, log};
use crate::platform::limits::{self, Cgroups};
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use yori_proto::holder::{self as hp, FromHolder, Hello, ToHolder};
use yori_proto::{recv, send};

/// How long a connection may take to say hello before it is dropped.
const HELLO_WAIT: Duration = Duration::from_secs(10);

/// How long a daemon saying hello waits for another daemon's connection
/// to end (one that is going away: it crashed, or handed over) before the
/// holder answers `Busy`.
const BUSY_WAIT: Duration = Duration::from_secs(2);

/// Pids a [`sweep`] never signals, besides its own process and parent.
pub(super) type Spare = Arc<Mutex<Vec<u32>>>;

/// The most daemon pids a holder keeps sparing (the newest).
pub(super) const MOST_SPARED: usize = 16;

/// Spare the daemon `pid` from now on. Pids that have exited are dropped
/// first (one could be reused by anything), and only the newest
/// [`MOST_SPARED`] are kept.
fn spare(spared: &Spare, pid: u32) {
    spare_if(spared, pid, running);
}

/// [`spare`], with `running` saying which pids still run.
pub(super) fn spare_if(spared: &Spare, pid: u32, running: impl Fn(u32) -> bool) {
    let mut spared = spared.lock().unwrap();
    spared.retain(|&p| p != pid && running(p));
    spared.push(pid);
    let extra = spared.len().saturating_sub(MOST_SPARED);
    spared.drain(..extra);
}

/// Is there a process `pid` (this user's or not)?
pub(super) fn running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// The process at the other end of a daemon's connection, from the
/// socket's peer credentials (Linux: `SO_PEERCRED`; macOS: `getpeereid`
/// and `LOCAL_PEEREPID`, both through tokio), never from what it says.
pub(crate) fn peer_pid(stream: &tokio::net::UnixStream) -> Option<u32> {
    stream.peer_cred().ok()?.pid().and_then(|p| u32::try_from(p).ok())
}

/// Holds while a daemon is connected; frees the holder for the next one
/// when the connection ends, however it ends.
struct Connected<'a>(&'a watch::Sender<bool>);

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        self.0.send_replace(false);
    }
}

impl Holder {
    /// Claim the holder for one daemon connection, waiting (up to
    /// [`BUSY_WAIT`]) for another daemon's connection to end.
    async fn claim(&self) -> Option<Connected<'_>> {
        let mut seen = self.connected.subscribe();
        let claimed = tokio::time::timeout(BUSY_WAIT, async {
            loop {
                if self.connected.send_if_modified(|busy| !std::mem::replace(busy, true)) {
                    return true;
                }
                if seen.wait_for(|busy| !*busy).await.is_err() {
                    return false;
                }
            }
        })
        .await;
        matches!(claimed, Ok(true)).then_some(Connected(&self.connected))
    }

    /// Wait until the holder is done: its last terminal ended and was forgotten.
    pub async fn finished(&self) {
        let mut rx = self.finished.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }

    /// Serve one daemon connection until it closes or breaks. While it
    /// lasts, any other connection that says hello is answered `Busy`
    /// (after waiting a moment for this one to end, in case its daemon is
    /// going away). Everything from the daemon is untrusted: frames are
    /// bounded and bad requests are refused without ending the holder.
    /// Over an in-memory stream: the daemon is this process.
    pub async fn serve<R, W>(self: Arc<Self>, r: R, w: W) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        self.serve_peer(None, r, w).await
    }

    /// [`Holder::serve`] a daemon whose process the transport says is
    /// `peer` (the socket's peer credentials, never its hello: D3): while
    /// it is connected, a [`sweep`] never signals it.
    async fn serve_peer<R, W>(self: Arc<Self>, peer: Option<u32>, r: R, w: W) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let mut rd = hp::reader(r);
        let mut wr = hp::writer(w);
        let hello = match tokio::time::timeout(HELLO_WAIT, recv::<_, Hello>(&mut rd)).await {
            Ok(Ok(Some(h))) => h,
            Ok(Ok(None)) => return Ok(()),
            Ok(Err(e)) => return Err(e),
            Err(_) => bail!("the daemon didn't say hello within {} s", HELLO_WAIT.as_secs()),
        };
        let mine = Hello { instance: self.instance, ..Hello::new(&self.version, &self.build) };
        send(&mut wr, &mine).await?;
        if hello.generation != hp::GENERATION {
            // It can't speak to us; say who we are (done above) and hang up.
            bail!(
                "a generation {} daemon connected; this holder speaks generation {}",
                hello.generation,
                hp::GENERATION
            );
        }
        // Both sides speak the lower revision. What a holder receives only
        // a daemon of revision 2 or later sends (`Nudge`); what it sends of
        // revision 3 (`Limits`) goes only to a daemon that reads it.
        let revision = hello.revision.min(hp::REVISION);
        // Dropped after `_connected` (made after it), however this ends.
        let _settle = Settle(self.clone());
        let Some(_connected) = self.claim().await else {
            let _ = send(&mut wr, &FromHolder::Busy).await;
            bail!("another daemon is connected; refused one more (pid {})", hello.pid);
        };
        if let Some(pid) = peer {
            spare(&self.daemons, pid);
        }
        // The execs this connection starts end with it, however it ends.
        let conn = self.connections.fetch_add(1, Ordering::Relaxed);
        let _execs = EndExecs { holder: self.clone(), conn };
        // From now until this daemon watches them (after a planned restart,
        // the new daemon), its terminals are held back from the oldest
        // output still kept, so none of it is overwritten in between: a
        // program waits instead. Each daemon's `Watch` replaces the hold,
        // and its `Release` (revision 4: a terminal it can't show) ends it;
        // one it neither watches nor releases runs on after `adopt_hold`
        // (a daemon that hangs), and all of them do if it hangs up.
        let mut first: BTreeMap<u64, Watching> =
            self.terminals.lock().unwrap().iter().map(|(id, t)| (*id, Watching::start(t, 0))).collect();
        let adopted: Vec<u64> = first.keys().copied().collect();
        let hold = adopt_hold();
        let mut hold_ends = (!adopted.is_empty()).then(|| tokio::time::Instant::now() + hold);

        let (out, mut outbox) = mpsc::channel::<FromHolder>(64);
        let _writer = TaskGuard::spawn(async move {
            while let Some(msg) = outbox.recv().await {
                if send(&mut wr, &msg).await.is_err() {
                    return;
                }
            }
        });
        out.send(FromHolder::Terminals(self.list())).await?;
        if revision >= 9 {
            out.send(FromHolder::StartedFolders(self.started_folders())).await?;
        }
        let limits = revision >= 3;
        if limits {
            out.send(FromHolder::Limits(self.limits())).await?;
        }
        let mut pumps: BTreeMap<u64, TaskGuard> = BTreeMap::new();
        // `first` also takes the first watch of each terminal this
        // connection spawns, until it watches it (`Watching::spawned`);
        // dropped with the connection, which frees the programs.
        let mut finished = self.finished.subscribe();
        let mut hits = self.limits_changed.subscribe();
        loop {
            let msg = tokio::select! {
                msg = recv::<_, ToHolder>(&mut rd) => Some(msg),
                _ = finished.wait_for(|done| *done) => return Ok(()),
                Ok(()) = hits.changed(), if limits => None,
                _ = tokio::time::sleep_until(hold_ends.unwrap_or_else(tokio::time::Instant::now)),
                    if hold_ends.is_some() =>
                {
                    // Terminals found on connecting that it hasn't watched
                    // by now run on without it.
                    for id in &adopted {
                        first.remove(id);
                    }
                    hold_ends = None;
                    continue;
                }
            };
            let Some(msg) = msg else {
                // A terminal hit its cap.
                out.send(FromHolder::Limits(self.limits())).await?;
                continue;
            };
            match msg? {
                Some(msg) => self.handle(msg, conn, &out, &mut pumps, &mut first, revision).await?,
                None => return Ok(()),
            }
        }
    }

    /// Accept daemon connections on `listener` until the holder is done.
    pub async fn serve_unix(self: Arc<Self>, listener: tokio::net::UnixListener) -> Result<()> {
        let mut connections = Vec::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted?;
                    let peer = peer_pid(&stream);
                    let (r, w) = stream.into_split();
                    let (holder, log) = (self.clone(), self.log.clone());
                    connections.retain(|c: &TaskGuard| !c.is_finished());
                    connections.push(TaskGuard::spawn(async move {
                        if let Err(e) = holder.serve_peer(peer, r, w).await {
                            log!(log, "yori holder: daemon connection ended: {e:#}");
                        }
                    }));
                }
                _ = self.finished() => return Ok(()),
            }
        }
    }
}

/// When a daemon connection ends: [`Holder::settle`].
struct Settle(Arc<Holder>);

impl Drop for Settle {
    fn drop(&mut self) {
        self.0.settle();
    }
}

/// Ends the execs of daemon connection `conn` when it is dropped: when that
/// connection ends, however it ends.
struct EndExecs {
    holder: Arc<Holder>,
    conn: u64,
}

impl Drop for EndExecs {
    fn drop(&mut self) {
        let execs: Vec<Arc<exec::Exec>> =
            self.holder.execs.lock().unwrap().values().filter(|e| e.conn == self.conn).cloned().collect();
        for e in execs {
            if tokio::runtime::Handle::try_current().is_ok() {
                e.kill();
            }
        }
    }
}

/// `yori holder`: a holder for `build`, on `home/holders/<pid>.sock`.
/// Prints `ready` on stdout once it accepts connections, and runs until
/// its last terminal is forgotten. Its socket is private (0600, in a 0700
/// directory) and removed when it exits.
pub async fn run_process(home: &Path, version: &str, build: &str, limiting: Limiting) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if build.is_empty() || !build.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("a build id is letters, digits and dashes, not {build:?}");
    }
    // A hangup must not end the holder: it outlives terminals and daemons.
    // Programs it starts get the default back (`spawn` resets it between
    // fork and exec).
    // SAFETY: setting a signal disposition to ignore has no memory effects.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    make_dir(home)?;
    let path = socket(home, std::process::id());
    // Left by an earlier process with this pid that died: nobody listens.
    let _ = std::fs::remove_file(&path);
    let listener =
        tokio::net::UnixListener::bind(&path).with_context(|| format!("opening the socket {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

    // Only now: the daemon that started us connects as soon as it reads this.
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "ready").and_then(|()| stdout.flush());

    let cgroups = limiting.cgroup.and_then(|()| Cgroups::enter());
    let cap = limits::checked_cap(limiting.cap);
    let pid = std::process::id();
    // A holder process logs to its stderr, which is its log file.
    let log = Log::stderr();
    match &cgroups {
        Ok(c) => log!(
            log,
            "yori holder (pid {pid}): each terminal runs in a cgroup of its own in {}, at most {cap} processes",
            c.scope().display()
        ),
        Err(why) => log!(
            log,
            "yori holder (pid {pid}): no cgroups ({why}); each program gets RLIMIT_NPROC (at most {cap}), \
             which counts all of this user's processes"
        ),
    }
    // Off the async threads: without cgroups it counts the user's processes.
    let (version, build) = (version.to_string(), build.to_string());
    let holder =
        tokio::task::spawn_blocking(move || Holder::capped(&version, &build, cap, cgroups, limits::user_tasks, log))
            .await?;
    let served = holder.serve_unix(listener).await;
    let _ = std::fs::remove_file(&path);
    served
}
