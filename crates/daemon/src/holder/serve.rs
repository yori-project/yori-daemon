//! Serving daemons: one connection at a time, claimed and settled once it
//! ends, the daemons' pids spared by every sweep, and `yori holder` itself.

use super::capping::Limiting;
use super::{Holder, listen, major_file, make_dir, socket};
use crate::TaskGuard;
use crate::log::{Log, log};
use crate::platform::limits::{self, Cgroups};
use crate::version::release_of;
use anyhow::{Result, bail};
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;
use yori_proto::holder::m1::{decode_hello_to_holder, encode_from_holder, encode_hello_from_holder};
use yori_proto::holder::settling::{self, Answered};
use yori_proto::holder::{self as hp, FromHolder, Hello};
use yori_proto::{recv_frame, send_frame};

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
        let greeted = match tokio::time::timeout(HELLO_WAIT, greeted(r, w)).await {
            Ok(greeted) => greeted?,
            Err(_) => bail!("the daemon didn't say hello within {} s", HELLO_WAIT.as_secs()),
        };
        let Some((rd, mut wr, hello)) = greeted else { return Ok(()) };
        let mine = Hello { instance: self.instance, ..Hello::new(release_of(&self.version), &self.build) };
        send_frame(&mut wr, encode_hello_from_holder(&mine).into()).await?;
        // Dropped after `_connected` (made after it), however this ends.
        let _settle = Settle(self.clone());
        let Some(_connected) = self.claim().await else {
            let _ = send_frame(&mut wr, encode_from_holder(FromHolder::Busy).into()).await;
            bail!("another daemon is connected; refused one more (pid {})", hello.pid);
        };
        if let Some(pid) = peer {
            spare(&self.daemons, pid);
        }
        self.serve_claimed(rd, wr).await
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

/// Settle the major with a daemon on a new connection and read its hello:
/// `None` if it closed first. A daemon that says a legacy hello (one of
/// 0.1.1) is told nothing: a holder of this build speaks major 1 alone.
async fn greeted<R, W>(r: R, w: W) -> Result<Option<(hp::Reader<R>, hp::Writer<W>, Hello)>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (mut rd, wr) = match settling::answer(r, w).await? {
        Answered::Major { rd, wr } => (rd, wr),
        Answered::Refused(why) => bail!("a daemon's preamble was refused: {why}"),
        Answered::Legacy => bail!("a daemon said a legacy hello: this holder speaks protocol major 1 alone"),
        Answered::Closed => return Ok(None),
    };
    let Some(frame) = recv_frame(&mut rd).await? else { return Ok(None) };
    Ok(Some((rd, wr, decode_hello_to_holder(&frame)?)))
}

/// When a daemon connection ends: [`Holder::settle`].
struct Settle(Arc<Holder>);

impl Drop for Settle {
    fn drop(&mut self) {
        self.0.settle();
    }
}

/// `yori holder`: a holder for `build`, on `home/holders/<pid>.sock`, its
/// major in `<pid>.major` beside it ([`listen`]). Prints `ready` on stdout
/// once it accepts connections, and runs until its last terminal is
/// forgotten. Its socket and major file are private (0600, in a 0700
/// directory) and removed when it exits.
pub async fn run_process(home: &Path, version: &str, build: &str, limiting: Limiting) -> Result<()> {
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
    let listener = listen(&path)?;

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
    let home = Some(home.to_owned());
    let holder = tokio::task::spawn_blocking(move || {
        let origin = super::capping::Origin { version: &version, build: &build, home };
        Holder::capped(origin, cap, cgroups, limits::user_tasks, log)
    })
    .await?;
    let served = holder.serve_unix(listener).await;
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(major_file(&path));
    served
}
