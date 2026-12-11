//! What `yori --version` says after the version: this binary's build
//! (`build 1a2b3c4d5e6f`), and, when a newer release is out, `Yori 0.4.18
//! is out (this machine runs 0.4.17): yori update`.
//!
//! clap prints the version, as ever: every release reads only that first
//! line. The build is worked out here, only when the version is asked for
//! (it hashes the whole binary); the release line is only what this
//! machine's daemon told. The daemon checks for releases and tells its
//! owners the newest signed one (`Release`, right after `Welcome`), so
//! nothing here asks the releases' host. A daemon is never started for
//! it, nor a home made: with none running, or one that doesn't answer
//! within [`ASK_WAIT`], the version is all that is said.

use crate::{Conn, home};
use anyhow::{Result, bail};
use std::io::Write;
use std::time::Duration;
use yori_proto::{BuildInfo, ClientMsg, DaemonStatus, ServerMsg};

/// How long `yori --version` waits for a running daemon to answer.
const ASK_WAIT: Duration = Duration::from_secs(1);

/// End as clap would for `said`, which it made of the arguments in place
/// of a command (help, the version, or what is wrong with them); after
/// the version, this binary's build, then the line for a newer release,
/// if one is out.
pub fn exit_saying(said: clap::Error) -> ! {
    if said.kind() != clap::error::ErrorKind::DisplayVersion {
        said.exit();
    }
    let _ = said.print();
    let lines = std::iter::once(build_line(home::build())).chain(told_by_the_running_daemon());
    for line in lines {
        // Whoever reads may have taken the version's line and gone (`yori
        // --version | head -n 1`): a line nobody reads isn't a failure.
        let _ = writeln!(std::io::stdout(), "{line}");
    }
    std::process::exit(0)
}

/// The line after the version: this binary's build id, as `yori holders`
/// says a running daemon's, or why it couldn't be worked out.
fn build_line(build: Result<BuildInfo>) -> String {
    match build {
        Ok(build) => format!("build {}", build.build),
        Err(e) => format!("build unknown: {e:#}"),
    }
}

/// The line, if this machine's daemon runs, answers in time and has told
/// a newer release than it runs.
fn told_by_the_running_daemon() -> Option<String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
    let (status, latest) = runtime.block_on(async { tokio::time::timeout(ASK_WAIT, asked()).await.ok()?.ok() })?;
    newer_release(&latest?, &status.build.release)
}

/// The running daemon's `Status`, and the latest release it told this
/// connection before answering (it tells an owner right after `Welcome`,
/// so before any answer); `None` from a daemon that tells none.
async fn asked() -> Result<(DaemonStatus, Option<String>)> {
    let socket = home::path()?.join(home::SOCKET);
    let mut conn: Conn = crate::hello(tokio::net::UnixStream::connect(socket).await?).await?;
    let id = conn.next_id();
    conn.send(0, ClientMsg::Status { id }).await?;
    status_and_release(&mut conn, id).await
}

/// Read `conn` until the answer to the `Status` asked as `id`, keeping
/// the last release told before it.
async fn status_and_release(conn: &mut Conn, id: u64) -> Result<(DaemonStatus, Option<String>)> {
    let mut latest = None;
    loop {
        match conn.recv().await?.1 {
            ServerMsg::Release { latest: told } => latest = told,
            ServerMsg::Status { id: answered, status, .. } if answered == id => return Ok((status, latest)),
            ServerMsg::Error { id: Some(answered), message } if answered == id => bail!(message),
            _ => {}
        }
    }
}

/// What is said when `latest` is a newer release than the one the
/// daemon runs (`runs`).
fn newer_release(latest: &str, runs: &str) -> Option<String> {
    yori_proto::release::is_newer(latest, runs)
        .then(|| format!("Yori {latest} is out (this machine runs {runs}): yori update"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_line_says_the_build_id_or_why_it_is_unknown() {
        let build = BuildInfo {
            version: "0.1.3+a1b2c3d".into(),
            build: "1a2b3c4d5e6f".into(),
            generation: 1,
            holder_revision: 9,
            state_format: 15,
        };
        assert_eq!(build_line(Ok(build)), "build 1a2b3c4d5e6f");
        let unreadable = Err(anyhow::anyhow!("permission denied").context("reading /usr/bin/yori"));
        assert_eq!(build_line(unreadable), "build unknown: reading /usr/bin/yori: permission denied");
    }

    #[test]
    fn only_a_newer_release_is_said_to_be_out() {
        assert_eq!(
            newer_release("0.4.18", "0.4.17").as_deref(),
            Some("Yori 0.4.18 is out (this machine runs 0.4.17): yori update")
        );
        assert_eq!(newer_release("0.4.10", "0.4.9").map(|l| l.contains("0.4.10 is out")), Some(true));
        assert_eq!(newer_release("0.4.17", "0.4.17"), None, "the one it runs");
        assert_eq!(newer_release("0.4.16", "0.4.17"), None, "an older one");
    }
}
