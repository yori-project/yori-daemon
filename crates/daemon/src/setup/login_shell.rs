//! Asking the person's login shell what a step looks at: where programs are,
//! and the variables that move settings.

use crate::config::Launch;
use crate::holder::{self, CancelOnDrop};
use anyhow::{Result, bail, ensure};
use std::time::Duration;
use tokio::sync::watch;
use yori_setup::Environment;

/// How long a hand-over waits for shells told to end. Each is killed, so only
/// one stuck in the system, as on a dead network disk, takes longer.
const ENDING_WAIT: Duration = Duration::from_secs(2);

/// The login shells being asked. A restart in place ends this process's threads
/// and none of its children, so they must have ended before it.
#[derive(Default)]
pub(super) struct LoginShells {
    /// Whether they are to end. Each holds a receiver until it has ended and
    /// was waited for.
    ending: watch::Sender<bool>,
}

impl LoginShells {
    /// Dropped, it ends the shell: one that never answers would hold up a
    /// daemon that stops, which waits for its blocking threads.
    pub(super) async fn environment(&self, launch: &Launch) -> Result<Environment> {
        if let Launch::InProcess = launch {
            bail!("a daemon inside another process never runs the person's shell");
        }
        let mut ending = self.ending.subscribe();
        ensure!(!*ending.borrow(), "the daemon is restarting");
        let cancel = CancelOnDrop::default();
        let (cancelled, until_ended) = (cancel.flag.clone(), ending.clone());
        let asked = tokio::task::spawn_blocking(move || {
            let _until_ended = until_ended;
            holder::interactive_login_environment(&cancelled)
        });
        let told_to_end = async {
            let _ = ending.wait_for(|ending| *ending).await;
        };
        let captured = tokio::select! {
            captured = asked => captured??,
            () = told_to_end => bail!("the daemon is restarting"),
        };
        let known = yori_setup::agents::variables();
        let named = captured.into_iter().filter_map(|(name, value)| Some((name.into_string().ok()?, value)));
        Ok(named.filter(|(name, _)| known.contains(name)).collect())
    }

    /// Tell each to end, and let no other start.
    pub(super) fn end(&self) {
        self.ending.send_replace(true);
    }

    /// They may be asked again.
    pub(super) fn carry_on(&self) {
        self.ending.send_replace(false);
    }

    /// Whether each has ended, soon after [`LoginShells::end`].
    pub(super) async fn ended(&self) -> bool {
        tokio::time::timeout(ENDING_WAIT, self.ending.closed()).await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_daemon_inside_another_process_never_runs_the_persons_shell() {
        assert!(LoginShells::default().environment(&Launch::InProcess).await.is_err());
    }
}
