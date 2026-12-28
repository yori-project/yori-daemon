//! Commands, files and worktrees on the machine.

use super::{Routed, answer, answered_itself, not_mine};
use crate::conn::Conn;
use crate::transfer::{ReadUpTo, WriteOver, told_as_a_value, told_nothing_there};
use crate::{Daemon, worktrees};
use anyhow::Result;
use yori_proto::file_ops::FileOpAsk;
use yori_proto::{ClientMsg, ServerMsg};

impl Daemon {
    /// A command run, a file read, written or edited, a folder listed, a
    /// file put beside a terminal, or the worktrees listed or one removed.
    pub(super) async fn files_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Exec { id, argv, cwd, env, stdin, timeout } => {
                self.exec(conn, id, argv, cwd, env, stdin, timeout).await.map(answered_itself)
            }
            ClientMsg::ReadFile { id, path } => self.read_asked(conn, id, path, ReadUpTo::unasked()).await,
            ClientMsg::WriteFile { id, path, size, unchanged } => {
                let begun = self.write_file(conn, id, path, size, WriteOver::Any(unchanged)).await;
                begun.map(answered_itself).or_else(|e| answer(told_as_a_value(conn, id, e)))
            }
            ClientMsg::EditFile { id, path, edits, unchanged } => {
                answer(self.edit_file(conn, id, path, edits, unchanged).await)
            }
            ClientMsg::ListFolder { id, path } => {
                answer(self.list_folder(conn, id, path).await.or_else(|e| told_nothing_there(conn, id, e)))
            }
            ClientMsg::FileOp(ask) => self.file_op(conn, ask).await,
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

    /// A file read whole or up to a limit, one written where nothing is, or
    /// files changed in one step.
    async fn file_op(&self, conn: &Conn, ask: FileOpAsk) -> Result<Routed> {
        let id = ask.id();
        let in_words_or_a_value = |reply: Result<ServerMsg>| answer(reply.or_else(|e| told_as_a_value(conn, id, e)));
        match ask {
            FileOpAsk::ReadFile { path, max_bytes, .. } => {
                self.read_asked(conn, id, path, ReadUpTo::asked(max_bytes)).await
            }
            FileOpAsk::WriteFileNew { path, size, .. } => {
                let begun = self.write_file(conn, id, path, size, WriteOver::Nothing).await;
                begun.map(answered_itself).or_else(|e| in_words_or_a_value(Err(e)))
            }
            FileOpAsk::CreateFile { path, .. } => in_words_or_a_value(self.create_file(conn, id, path).await),
            FileOpAsk::CreateFolder { path, parents, .. } => {
                in_words_or_a_value(self.create_folder(conn, id, path, parents).await)
            }
            FileOpAsk::RenamePath { from, to, .. } => in_words_or_a_value(self.rename_path(conn, id, from, to).await),
            FileOpAsk::DeletePath { path, recursive: false, .. } => {
                in_words_or_a_value(self.delete_entry(conn, id, path).await)
            }
            FileOpAsk::DeletePath { path, recursive: true, .. } => {
                let begun = self.delete_tree(conn, id, path);
                begun.map(answered_itself).or_else(|e| in_words_or_a_value(Err(e)))
            }
        }
    }

    async fn read_asked(&self, conn: &Conn, id: u64, path: String, up_to: ReadUpTo) -> Result<Routed> {
        let begun = self.read_file(conn, id, path, up_to).await;
        begun
            .map(answered_itself)
            .or_else(|e| answer(told_nothing_there(conn, id, e).or_else(|e| told_as_a_value(conn, id, e))))
    }
}
