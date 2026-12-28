//! The requests that change files in one step (`file-ops`): a file or a
//! folder created, an entry renamed, one deleted. Each is answered on
//! channel 0.

use super::refusals::told_as_a_value;
use crate::{Conn, Daemon, files};
use anyhow::Result;
use yori_proto::ServerMsg;
use yori_proto::file_ops::FileOpTold;

/// How many folders are deleted with everything in them at once: each
/// holds one of the threads every request's file work shares.
pub(crate) const TREES_DELETED_AT_ONCE: usize = 4;

impl Daemon {
    pub(crate) async fn create_file(&self, conn: &Conn, id: u64, path: String) -> Result<ServerMsg> {
        self.may_change_files(conn)?;
        let home = self.files_home();
        let file = tokio::task::spawn_blocking(move || files::create_file(&path, &home)).await??;
        Ok(ServerMsg::FileOp(FileOpTold::CreatedFile { id, file }))
    }

    pub(crate) async fn create_folder(&self, conn: &Conn, id: u64, path: String, parents: bool) -> Result<ServerMsg> {
        self.may_change_files(conn)?;
        let home = self.files_home();
        let create = if parents { files::create_folder_and_parents } else { files::create_folder };
        let path = tokio::task::spawn_blocking(move || create(&path, &home)).await??;
        Ok(ServerMsg::FileOp(FileOpTold::CreatedFolder { id, path }))
    }

    pub(crate) async fn rename_path(&self, conn: &Conn, id: u64, from: String, to: String) -> Result<ServerMsg> {
        self.may_change_files(conn)?;
        let home = self.files_home();
        let path = tokio::task::spawn_blocking(move || files::rename_path(&from, &to, &home)).await??;
        Ok(ServerMsg::FileOp(FileOpTold::RenamedPath { id, path }))
    }

    /// `DeletePath` of one entry: a file, a symlink or an empty folder.
    pub(crate) async fn delete_entry(&self, conn: &Conn, id: u64, path: String) -> Result<ServerMsg> {
        self.may_change_files(conn)?;
        let homes = self.homes();
        tokio::task::spawn_blocking(move || files::delete_path(&path, &homes, false)).await??;
        Ok(ServerMsg::Done { id })
    }

    /// `DeletePath` with everything in it, which may take minutes: begun
    /// here and answered as it ends, so what the connection asks next isn't
    /// held up behind it. It goes on if the connection ends meanwhile.
    pub(crate) fn delete_tree(&self, conn: &Conn, id: u64, path: String) -> Result<()> {
        self.may_change_files(conn)?;
        let (homes, conn, turns) = (self.homes(), conn.clone(), self.tree_deletes.clone());
        let daemon = self.me.clone();
        tokio::spawn(async move {
            let _turn = turns.acquire_owned().await;
            // Decided again: it may have waited its turn a while.
            if conn.hangup.borrow().is_some() {
                return;
            }
            let Some(may) = daemon.upgrade().map(|daemon| daemon.not_handing_over()) else { return };
            let deleted = match may {
                Ok(()) => tokio::task::spawn_blocking(move || files::delete_path(&path, &homes, true)).await,
                Err(e) => Ok(Err(e)),
            };
            let told = match deleted.map_err(anyhow::Error::from).flatten() {
                Ok(()) => ServerMsg::Done { id },
                Err(e) => told_as_a_value(&conn, id, e).unwrap_or_else(|e| conn.refused(Some(id), &e)),
            };
            let _ = conn.out.send((0, told)).await;
        });
        Ok(())
    }

    fn may_change_files(&self, conn: &Conn) -> Result<()> {
        self.owner_only(conn, "change files")?;
        self.not_handing_over()
    }

    fn homes(&self) -> files::Homes {
        files::Homes { user: self.files_home(), daemon: self.config.home.clone() }
    }
}

#[cfg(test)]
mod tests;
