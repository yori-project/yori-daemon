use crate::Daemon;
use crate::conn::Conn;
use crate::holder::checked_command;
use crate::holder::program::kept_chat;
use crate::request::checked_source::CheckedSource;
use crate::sessions_saved::StartedAs;
use crate::start_terminal::StartProgram;
use crate::start_terminal::checked::StartFailure;
use crate::start_terminal::source::StartSource;
use crate::terminal::held_size;
use anyhow::{Context as _, Result, ensure};
use std::path::Path;
use std::path::PathBuf;
use yori_proto::ServerMsg;
use yori_proto::holder::checked::{CheckedSpawn, DirectoryIdentity, InstalledCommandCheck};

type ForkOptions = ((u16, u16), bool);

impl Daemon {
    pub(super) async fn fork_conversation(
        &self,
        conn: &Conn,
        id: u64,
        terminal: &str,
        options: ForkOptions,
    ) -> Result<ServerMsg> {
        let (size, keep) = options;
        let size = held_size(size.0, size.1)?;
        let source = ForkSource::lookup(self, conn, terminal).await?;
        let folder = source.chat.folder.clone();
        let naming = PathBuf::from(&folder);
        let base = tokio::task::spawn_blocking(move || crate::session::automatic_base(Some(&naming))).await?;
        source.checked.check(self)?;
        let begin = |sessions: &mut crate::session::Sessions| Ok((sessions.begin_new(&base, None)?, ()));
        let (place, (), _begun, _conversation) = self.begin_conversation(None, begin)?;
        let mut program = StartProgram::new(Some(source.chat.command.clone()), Some(folder), size, keep);
        program.checked_folder = Some(source.chat.directory.clone());
        program.source = Some(StartSource::Fork(source));
        let started =
            StartedAs { by: conn.starter(), name: conn.name.clone(), parent: None, outlive: false, conversation: None };
        let _written = self.write_down(&place, &program.command, &program.cwd, keep, &started).await?;
        match self.start_checked(place, conn, program).await {
            Ok(target) => Ok(ServerMsg::ForkCreated { id, session: target.session(), terminal: target.id() }),
            Err(StartFailure::Refused(error)) => Err(error),
            Err(StartFailure::Uncertain) => Ok(ServerMsg::ForkUncertain { id }),
        }
    }
}

pub(crate) struct ForkSource {
    checked: CheckedSource,
    home: PathBuf,
    chat: kept_chat::Live,
    command: InstalledCommandCheck,
}

impl ForkSource {
    async fn lookup(daemon: &Daemon, conn: &Conn, address: &str) -> Result<Self> {
        let checked = CheckedSource::lookup(daemon, conn, address)?;
        ensure!(checked.terminal().parent().is_none(), "helper terminals cannot supply a fork");
        let (hash, process) = (checked.token_hash(), checked.process());
        let home = daemon.config.home.clone().context("the source has no saved chat observations")?;
        let root = home.clone();
        let (chat, command) = tokio::task::spawn_blocking(move || {
            let chat = kept_chat::live(&root, hash, process)?;
            let command = checked_command::capture(Path::new(&chat.command[0]))?;
            Ok::<_, anyhow::Error>((chat, command))
        })
        .await??;
        checked.check(daemon)?;
        Ok(Self { checked, home, chat, command })
    }

    pub(crate) async fn recheck(&self, daemon: &Daemon) -> Result<()> {
        self.checked.check(daemon)?;
        ensure!(self.checked.terminal().parent().is_none(), "helper terminals cannot supply a fork");
        let (chat, home) = (self.chat.clone(), self.home.clone());
        let command = self.command.clone();
        let (hash, process) = (self.checked.token_hash(), self.checked.process());
        tokio::task::spawn_blocking(move || {
            chat.recheck(&home, hash, process)?;
            checked_command::recheck(Path::new(&chat.command[0]), &command)
        })
        .await??;
        self.checked.check(daemon)
    }

    pub(crate) fn checked(&self) -> &CheckedSource {
        &self.checked
    }

    pub(crate) fn holder_checks(&self) -> Result<CheckedSpawn> {
        let (device, inode) = self.chat.directory.identity();
        Ok(CheckedSpawn {
            source: self.chat.source.holder_check(),
            directory: DirectoryIdentity { device, inode },
            command: self.command.clone(),
            fork_observation: Some(
                yori_proto::holder::checked::Fingerprint::read(&self.checked.token_hash().0)
                    .expect("fixed token fingerprint"),
            ),
            handover: None,
        })
    }
}

#[cfg(test)]
mod races;
