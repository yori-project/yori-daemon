//! Taking a home: its lock, once any daemon handing over lets go of it,
//! and its socket, bound afresh where a dead daemon's is removed.

use anyhow::{Result, bail};
use std::path::Path;
use std::time::Duration;
use yori_daemon::Daemon;

/// How long a daemon started by `yori restart` waits for the one handing
/// over to it to exit and let go of the home.
const HANDOVER_WAIT: Duration = Duration::from_secs(20);

/// What a daemon holds of its home while it runs: its lock and its
/// listening socket, both of which cross a restart in place.
pub(super) struct Held {
    pub(super) lock: yori_daemon::lock::DaemonLock,
    pub(super) listener: std::os::unix::net::UnixListener,
}

/// Take the home at `home` of its own, with its socket at `path`: its lock,
/// after a handover once the daemon handing over lets go of it, and a
/// socket bound afresh. `None`: another daemon has it and keeps it, as
/// this one, started by its service manager, says.
pub(super) async fn take_home(home: &Path, path: &Path, after_handover: bool, service: bool) -> Result<Option<Held>> {
    let locking = home.to_path_buf();
    let lock = tokio::task::spawn_blocking(move || match after_handover {
        true => yori_daemon::lock::DaemonLock::take_within(&locking, HANDOVER_WAIT, || {
            eprintln!(
                "yori: waiting up to {} s for the daemon handing over to let go of {}",
                HANDOVER_WAIT.as_secs(),
                locking.display()
            )
        }),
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
    remove_dead_socket(path).await?;
    Ok(Some(Held { lock, listener: Daemon::bind_unix(path)?.into_std()? }))
}

/// Remove the socket file at `path` a dead daemon left, the home's lock
/// held. Only one nothing answers on is a dead daemon's: one that answers
/// is another daemon's, holding a lock this one can't see (its home was
/// made again while this one waited, say), and cutting it off would leave
/// it running with nobody able to reach it, so this one refuses to start.
async fn remove_dead_socket(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if tokio::net::UnixStream::connect(path).await.is_ok() {
        bail!("another daemon answers on {}: not starting", path.display());
    }
    std::fs::remove_file(path)?;
    Ok(())
}
