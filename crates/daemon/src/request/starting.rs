//! `Create` and `Start`: a terminal started in a new session or in one the
//! connection is in, checked, written down, then started.

use crate::conn::Conn;
use crate::conversation;
use crate::grant_checks::{check_command, check_folder};
use crate::session::Sessions;
use crate::sessions_saved::StartedAs;
use crate::start_terminal::StartProgram;
use crate::terminal::held_size;
use crate::{Daemon, session};
use anyhow::{Result, bail};
use std::path::PathBuf;
use yori_proto::{Conversation, ServerMsg};

/// The terminal a `Create` or `Start` asks for, as the request gave it.
pub(super) struct NewTerminal {
    pub(super) name: Option<String>,
    pub(super) command: Option<Vec<String>>,
    pub(super) cwd: Option<String>,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) keep: Option<bool>,
    pub(super) conversation: Option<Conversation>,
}

impl Daemon {
    /// `Create`: a new session, named after its folder, with this terminal first.
    pub(super) async fn create_session(&self, conn: &Conn, id: u64, new: NewTerminal) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() {
            bail!("only an owner can start new sessions");
        }
        let keep = new.keep.unwrap_or(self.identity.settings().keep_by_default);
        let (cols, rows) = self.check_new(&new)?;
        let NewTerminal { name, command, cwd, conversation, .. } = new;
        // The session's name, from its folder: off the async threads,
        // since it looks at the (client-given) folder and above it.
        let folder = cwd.as_deref().map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(PathBuf::from));
        let base = tokio::task::spawn_blocking(move || session::automatic_base(folder.as_deref())).await?;
        // `name` names its first terminal: sessions are named only after their folder.
        let begin = |s: &mut Sessions| Ok((s.begin_new(&base, name.as_deref())?, ()));
        let (place, (), _begun, _conversation) = self.begin_conversation(conversation.clone(), begin)?;
        let started =
            StartedAs { by: conn.starter(), name: conn.name.clone(), parent: None, outlive: false, conversation };
        let _written = self.write_down(&place, &command, &cwd, keep, &started).await?;
        let t = self.start_for(place, conn, StartProgram::new(command, cwd, (cols, rows), keep)).await?;
        Ok(ServerMsg::Created { id, terminal: t.address() })
    }

    /// `Start`: a terminal in a session the connection may drive in.
    pub(super) async fn start_terminal(
        &self,
        conn: &Conn,
        id: u64,
        session: &str,
        new: NewTerminal,
    ) -> Result<ServerMsg> {
        let (session, role) = self.session_of(conn, session)?;
        if !role.can_drive() {
            bail!("viewers can't start terminals");
        }
        let keep = new.keep.unwrap_or(self.identity.settings().keep_by_default);
        let (cols, rows) = self.check_new(&new)?;
        let NewTerminal { name, command, cwd, conversation, .. } = new;
        // Checked against the cap and its conversation, and begun in
        // one step: held until it is listed or refused.
        let begin = |s: &mut Sessions| self.begin_start(s, conn, session, name.as_deref());
        let (place, _starting, _begun, _conversation) = self.begin_conversation(conversation.clone(), begin)?;
        let started =
            StartedAs { by: conn.starter(), name: conn.name.clone(), parent: None, outlive: false, conversation };
        let _written = self.write_down(&place, &command, &cwd, keep, &started).await?;
        let t = self.start_for(place, conn, StartProgram::new(command, cwd, (cols, rows), keep)).await?;
        Ok(ServerMsg::Created { id, terminal: t.address() })
    }

    /// The checks every new terminal passes before it is begun, in this
    /// order, answered with the size it is held at.
    fn check_new(&self, new: &NewTerminal) -> Result<(u16, u16)> {
        let size = held_size(new.cols, new.rows)?;
        self.not_handing_over()?;
        check_command(&new.command)?;
        check_folder(&new.cwd)?;
        conversation::check(new.conversation.as_ref(), &new.command)?;
        Ok(size)
    }
}
