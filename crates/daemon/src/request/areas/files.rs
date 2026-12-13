//! Commands, files and worktrees on the machine.

use super::{Routed, answer, answered_itself, not_mine};
use crate::conn::Conn;
use crate::{Daemon, worktrees};
use anyhow::Result;
use yori_proto::ClientMsg;

impl Daemon {
    /// A command run, a file read, written or edited, a folder listed, a
    /// file put beside a terminal, or the worktrees listed or one removed.
    pub(super) async fn files_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Exec { id, argv, cwd, env, stdin, timeout } => {
                self.exec(conn, id, argv, cwd, env, stdin, timeout).await.map(answered_itself)
            }
            ClientMsg::ReadFile { id, path } => self.read_file(conn, id, path).await.map(answered_itself),
            ClientMsg::WriteFile { id, path, size, unchanged } => {
                self.write_file(conn, id, path, size, unchanged).await.map(answered_itself)
            }
            ClientMsg::EditFile { id, path, edits, unchanged } => {
                answer(self.edit_file(conn, id, path, edits, unchanged).await)
            }
            ClientMsg::ListFolder { id, path } => answer(self.list_folder(conn, id, path).await),
            ClientMsg::Put { id, terminal, name, size } => {
                self.put(conn, id, terminal, name, size).await.map(answered_itself)
            }
            ClientMsg::Worktrees { id } => self.worktrees(conn, id).await.map(answered_itself),
            ClientMsg::RemoveWorktree { id, path, force, delete_branch } => {
                answer(self.remove_worktree(conn, id, &path, worktrees::Asked { force, delete_branch }).await)
            }
            other => not_mine(other),
        }
    }
}
