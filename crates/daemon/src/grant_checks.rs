//! What a connection may reach and do: only the sessions and terminals its
//! grant shows, a member's right to end or change a terminal, nothing new
//! while handing over, and the command and folder a start names checked.

use crate::Daemon;
use crate::conn::Conn;
use crate::grant::Starter;
use crate::terminal::Terminal;
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use yori_proto::Role;

impl Daemon {
    /// The session called `name` that `conn` may see, and its role there.
    /// One it may not see is refused as if it didn't exist.
    pub(crate) fn session_of(&self, conn: &Conn, name: &str) -> Result<(u64, Role)> {
        let sessions = self.sessions.lock().unwrap();
        let id = sessions.find(name, |id| conn.grant.sees(id))?.id;
        Ok((id, conn.grant.role_in(id).context("no grant for that session")?))
    }

    /// The terminal at `address` among the sessions `conn` may see.
    pub(crate) fn terminal_at(&self, conn: &Conn, address: &str) -> Result<Arc<Terminal>> {
        self.sessions.lock().unwrap().resolve(address, |id| conn.grant.sees(id))
    }

    /// New terminals, changes to the sessions file, execs, file requests
    /// and puts are refused while handing over: the next daemon has them.
    pub(crate) fn not_handing_over(&self) -> Result<()> {
        if self.handing_over.load(Ordering::SeqCst) {
            bail!("the daemon is restarting; try again in a moment");
        }
        Ok(())
    }
}

/// Whether a member with `role`, who starts terminals as `me`, may end
/// `t`: an Owner any terminal, an Editor only one they started, from any
/// connection with the same key.
pub(crate) fn may_end(role: Role, me: Starter, t: &Terminal) -> Result<()> {
    match role {
        Role::Owner => Ok(()),
        Role::Editor if t.started_by() == Some(me) => Ok(()),
        Role::Editor => {
            bail!("editors can end only the terminals they started, and {} isn't one of them", t.address())
        }
        Role::Viewer => bail!("viewers can't end terminals"),
    }
}

/// Whether a member with `role`, who starts terminals as `me`, may `what`
/// (remove, keep) `t`: as for ending it, an Owner any terminal, an Editor
/// only one they started.
pub(crate) fn may_change(role: Role, me: Starter, t: &Terminal, what: &str) -> Result<()> {
    match role {
        Role::Owner => Ok(()),
        Role::Editor if t.started_by() == Some(me) => Ok(()),
        Role::Editor => {
            bail!("editors can {what} only the terminals they started, and {} isn't one of them", t.address())
        }
        Role::Viewer => bail!("viewers can't {what} terminals"),
    }
}

/// A command to start, if one is given, names a program.
pub(crate) fn check_command(command: &Option<Vec<String>>) -> Result<()> {
    if matches!(command, Some(argv) if argv.is_empty()) {
        bail!("the command is empty");
    }
    Ok(())
}

/// A folder to start in must be a full path: a relative one means nothing
/// to the client that sent it, and is refused, never taken for some other
/// folder (the home folder) or named after.
pub(crate) fn check_folder(cwd: &Option<String>) -> Result<()> {
    match cwd {
        Some(folder) if !Path::new(folder).is_absolute() => {
            bail!("the folder {folder:?} isn't a full path (one that starts with /)")
        }
        _ => Ok(()),
    }
}
