use super::binding::{Observation, observation};
use super::command::InstalledCommand;
use crate::Daemon;
use crate::conn::Conn;
use crate::holder::checked_folder::CheckedFolder;
use crate::holder::program::source::ProcessSnapshot;
use crate::request::checked_source::CheckedSource;
use anyhow::{Context as _, Result, ensure};
use yori_proto::agent_handover::{Command, Source, SourceAddress};

/// Immutable reviewed source facts and the current authority that must still hold.
pub(crate) struct HandoverSource {
    checked: CheckedSource,
    process: ProcessSnapshot,
    directory: CheckedFolder,
    source: Source,
    installed: Option<InstalledCommand>,
    caller: u64,
}

impl HandoverSource {
    pub(super) async fn observe(daemon: &Daemon, conn: &Conn, address: SourceAddress) -> Result<Self> {
        let checked = CheckedSource::lookup(daemon, conn, &yori_proto::id_address(address.terminal()))?;
        checked.require_session(address.session())?;
        let session = checked.process();
        let (process, folder, directory) = tokio::task::spawn_blocking(move || {
            let process = ProcessSnapshot::capture(session)?;
            let (folder, directory) = process.folder()?;
            Ok::<_, anyhow::Error>((process, folder, directory))
        })
        .await??;
        ensure!(folder == address.folder(), "the source folder differs from the reviewed folder");
        checked.check(daemon)?;
        let observation = observation(Observation {
            epoch: daemon.events.now().0,
            caller: conn.id,
            checked: &checked,
            address: &address,
            process: &process,
            directory: directory.identity(),
        });
        Ok(Self {
            checked,
            process,
            directory,
            source: Source { address, observation },
            installed: None,
            caller: conn.id,
        })
    }

    pub(super) async fn reviewed(
        daemon: &Daemon,
        conn: &Conn,
        source: Source,
        command: Command,
    ) -> Result<Self, yori_proto::agent_handover::Refusal> {
        use yori_proto::agent_handover::Refusal;
        let mut current =
            Self::observe(daemon, conn, source.address.clone()).await.map_err(|_| Refusal::SourceChanged)?;
        if current.source != source {
            return Err(Refusal::SourceChanged);
        }
        let installed = tokio::task::spawn_blocking(move || InstalledCommand::capture(command))
            .await
            .map_err(|_| Refusal::StartFailed)?
            .map_err(|_| Refusal::CommandChanged)?;
        current.installed = Some(installed);
        current.recheck(daemon).await.map_err(|_| Refusal::SourceChanged)?;
        Ok(current)
    }

    pub(crate) async fn recheck(&self, daemon: &Daemon) -> Result<()> {
        self.checked.check(daemon)?;
        let process = self.process.clone();
        let folder = self.source.address.folder().to_owned();
        let directory = self.directory.clone();
        let installed = self.installed.clone();
        tokio::task::spawn_blocking(move || {
            process.recheck()?;
            let (current_folder, current_directory) = process.folder()?;
            ensure!(folder == current_folder && directory == current_directory, "the reviewed folder changed");
            if let Some(command) = installed {
                command.recheck()?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        self.checked.check(daemon)
    }

    pub(crate) fn checked(&self) -> &CheckedSource {
        &self.checked
    }

    pub(crate) fn process(&self) -> &ProcessSnapshot {
        &self.process
    }

    pub(crate) fn directory(&self) -> &CheckedFolder {
        &self.directory
    }

    pub(super) fn descriptor(&self) -> &Source {
        &self.source
    }

    pub(super) fn command(&self) -> Option<&Command> {
        self.installed.as_ref().map(InstalledCommand::command)
    }

    pub(crate) fn holder_checks(&self) -> Result<yori_proto::holder::checked::CheckedSpawn> {
        use yori_proto::holder::checked::{CheckedSpawn, DirectoryIdentity, HandoverOrigin, SourceProcessCheck};
        let process = self.process();
        let (device, inode) = self.directory().identity();
        let image = yori_proto::agent_handover::Fingerprint::read(&process.image)
            .expect("native image fingerprints have the protocol length");
        Ok(CheckedSpawn {
            source: SourceProcessCheck {
                session: process.session,
                session_started: process.session_started,
                group: process.group,
                started: process.started,
                image,
            },
            directory: DirectoryIdentity { device, inode },
            command: self.installed.as_ref().context("the handover command was not checked")?.check(),
            handover: Some(HandoverOrigin { caller: self.caller, source: self.source.observation }),
            fork_observation: None,
        })
    }
}
