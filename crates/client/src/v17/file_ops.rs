//! The requests that change files in one step (`file-ops`): a file or a
//! folder created, an entry renamed, one deleted. A daemon too old for
//! them is never sent one.

use super::files::{refused, stamp, wire_path};
use super::{Core, Link};
use crate::Error;
use crate::files::Written;
use std::path::PathBuf;
use yori_proto::file_ops::{FileOpAsk, FileOpTold};
use yori_proto::{ClientMsg, ServerMsg, capability};

/// Refuse what `link`'s daemon is too old for, before it is sent.
pub(super) fn require_file_ops(link: &Link) -> Result<(), Error> {
    if link.can_file_ops() {
        return Ok(());
    }
    Err(Error::Unsupported(format!(
        "the daemon is too old for file operations (needs yori {})",
        capability::FILE_OPS_SINCE
    )))
}

impl Core {
    /// `CreateFile`: create an empty regular file exclusively at `path`.
    pub async fn create_file(&self, path: &std::path::Path) -> Result<Written, Error> {
        let link = self.current()?;
        require_file_ops(&link)?;
        let path = wire_path(path)?;
        match self.ask(|id| ClientMsg::FileOp(FileOpAsk::CreateFile { id, path })).await? {
            ServerMsg::FileOp(FileOpTold::CreatedFile { file, .. }) => {
                Ok(Written { path: PathBuf::from(&file.path), size: file.size, stamp: stamp(&file) })
            }
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `CreateFolder`: create a folder at `path`.
    pub async fn create_folder(&self, path: &std::path::Path, parents: bool) -> Result<PathBuf, Error> {
        let link = self.current()?;
        require_file_ops(&link)?;
        let path = wire_path(path)?;
        match self.ask(|id| ClientMsg::FileOp(FileOpAsk::CreateFolder { id, path, parents })).await? {
            ServerMsg::FileOp(FileOpTold::CreatedFolder { path, .. }) => Ok(PathBuf::from(path)),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `RenamePath`: rename or move `from` to `to` without overwriting.
    pub async fn rename_path(&self, from: &std::path::Path, to: &std::path::Path) -> Result<PathBuf, Error> {
        let link = self.current()?;
        require_file_ops(&link)?;
        let (from, to) = (wire_path(from)?, wire_path(to)?);
        match self.ask(|id| ClientMsg::FileOp(FileOpAsk::RenamePath { id, from, to })).await? {
            ServerMsg::FileOp(FileOpTold::RenamedPath { path, .. }) => Ok(PathBuf::from(path)),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `DeletePath`: delete `path` (never following a trailing symlink).
    pub async fn delete_path(&self, path: &std::path::Path, recursive: bool) -> Result<(), Error> {
        let link = self.current()?;
        require_file_ops(&link)?;
        let path = wire_path(path)?;
        match self.ask(|id| ClientMsg::FileOp(FileOpAsk::DeletePath { id, path, recursive })).await? {
            ServerMsg::Done { .. } => Ok(()),
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}
