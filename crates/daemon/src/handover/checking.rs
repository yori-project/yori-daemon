//! Checking a successor against what runs and lies on disk now: the
//! holders this daemon reaches and those it keeps trying, the terminals
//! still starting, every file this build reads of a kind it knows, and the
//! restart file the hand-over writes.

use super::check::{self, FileFound, HolderMajor, RunningHolder};
use super::files_found::files_found;
use super::successor::file_kinds;
use crate::terminal::Terminal;
use crate::{Daemon, holder, state};
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_proto::Successor;
use yori_proto::keeping::{FileKind, OnDisk};

impl Daemon {
    /// The restart file a hand-over to `successor` writes, every running
    /// terminal's screen taken now with the output position it reflects
    /// (the holders keep everything after it for the next daemon to
    /// replay), once `successor` is checked against it and everything
    /// else. Its events are said as the hand-over seals them. Its caller
    /// holds the adopting lock.
    pub(super) async fn checked(&self, successor: &Successor, home: &Path) -> Result<state::Restart> {
        let all = self.sessions.lock().unwrap().running();
        let saved_by = state::SavedBy::from(&self.config.build);
        let forwards = self.forwards.saved();
        // Snapshots (whole scrollbacks), and the file they make: off the
        // async threads.
        let (restart, on_disk) = tokio::task::spawn_blocking(move || -> Result<_> {
            let screens = all.iter().map(|t| t.saved()).collect();
            let restart = state::Restart { saved_by, screens, events: None, forwards };
            let on_disk = state::restart_on_disk(&restart)?;
            Ok((restart, on_disk))
        })
        .await??;
        self.check_successor(successor, home, on_disk).await?;
        Ok(restart)
    }

    /// Refused, naming everything that blocks it, unless `successor`
    /// speaks the major of every holder running terminals and reads every
    /// file this build reads that the hand-over leaves in `home`, and
    /// `restart`, the restart file as it writes it. Its caller holds the
    /// adopting lock, so no holder is adopted meanwhile.
    async fn check_successor(&self, successor: &Successor, home: &Path, restart: OnDisk) -> Result<()> {
        let holders = self.running_holders().await;
        let (home, kinds) = (home.to_path_buf(), file_kinds(&self.config.clients_files));
        // Every file of the home is read: off the async threads.
        let files = tokio::task::spawn_blocking(move || files_handed_over(&home, kinds, restart)).await??;
        match check::refused(successor, &holders, &files) {
            Some(why) => bail!(why),
            None => Ok(()),
        }
    }

    /// Every holder this daemon reaches, and every one it keeps trying, by
    /// the major it speaks; and the terminals still starting, which a
    /// holder of this build's runs once they have.
    async fn running_holders(&self) -> Vec<RunningHolder> {
        let links = self.holders.links.lock().unwrap().clone();
        let mut holders: Vec<RunningHolder> = links
            .iter()
            .map(|link| RunningHolder {
                major: HolderMajor::Told(link.speaks.major()),
                terminals: addresses(&link.terminals()),
            })
            .collect();
        let unanswered: Vec<(PathBuf, Vec<Arc<Terminal>>)> = self
            .holders
            .unanswered
            .lock()
            .unwrap()
            .iter()
            .map(|(path, u)| (path.clone(), u.terminals.clone()))
            .collect();
        for (socket, terminals) in unanswered {
            let major = match self.holder_major(&socket).await {
                Ok(major) => HolderMajor::Told(major),
                Err(e) => HolderMajor::Untold { socket, why: format!("{e:#}") },
            };
            holders.push(RunningHolder { major, terminals: addresses(&terminals) });
        }
        let starting = self.sessions.lock().unwrap().starting();
        holders
            .push(RunningHolder { major: HolderMajor::Told(holder::THIS_MAJOR.number().into()), terminals: starting });
        holders
    }
}

/// The files a hand-over leaves in `home` for its successor that this
/// build reads: those of `kinds` on disk, but `restart.state` as the
/// hand-over writes it (`restart`), whatever was there.
fn files_handed_over(home: &Path, mut kinds: Vec<FileKind>, restart: OnDisk) -> Result<Vec<FileFound>> {
    let restart_kind = state::restart_kind().kind;
    kinds.retain(|kind| kind.kind != restart_kind);
    let mut files = files_found(home, &kinds)?;
    files.push(FileFound { path: state::restart_file(home), kind: restart_kind, on_disk: restart });
    Ok(files)
}

fn addresses(terminals: &[Arc<Terminal>]) -> Vec<String> {
    terminals.iter().map(|t| t.address()).collect()
}
