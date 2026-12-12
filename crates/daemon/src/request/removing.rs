//! `Remove`: an exited terminal, or a kept one lost, taken off the list.

use crate::Daemon;
use crate::conn::Conn;
use crate::grant_checks::may_change;
use crate::state;
use crate::terminal::{Ending, Terminal};
use anyhow::{Context as _, Result, bail};
use yori_proto::{self as proto, ServerMsg};

impl Daemon {
    /// `Remove`: written down first, then removed, so a refusal changes nothing.
    pub(super) async fn remove_exited(&self, conn: &Conn, id: u64, terminal: &str) -> Result<ServerMsg> {
        let t = self.terminal_at(conn, terminal)?;
        may_change(conn.role_in(&t)?, conn.starter(), &t, "remove")?;
        removable(&t)?;
        self.not_handing_over()?;
        // Written down first, then removed: refused, nothing changes.
        let (session, gone) = (t.session(), t.id());
        let patch = move |file: &mut state::SessionsFile| {
            for s in file.sessions.iter_mut().filter(|s| s.id == session) {
                s.terminals.retain(|e| e.id != gone);
            }
            file.sessions.retain(|s| s.id != session || !s.terminals.is_empty());
        };
        let me = self.me.clone();
        let removed = t.clone();
        let by = conn.told();
        self.persist(patch, move || {
            if let Some(d) = me.upgrade() {
                // Recorded before it goes: its session may end with it.
                let what = proto::Happened::TerminalRemoved {
                    terminal: removed.id(),
                    address: removed.address(),
                    by: Some(by.clone()),
                };
                d.history.record(removed.session(), &removed.session_name(), what);
                // Its removal names them, the session's going after it.
                d.sessions.lock().unwrap().remove_by(&removed, by);
            }
            Ok(())
        })
        .await
        .context("it wasn't removed")?;
        self.forget_screen(gone);
        self.forget_put_folder(gone);
        // Its exited helpers go with it.
        self.remove_helpers_of(gone, session, conn.told()).await;
        Ok(ServerMsg::Done { id })
    }
}

/// Only an exited terminal, or a kept one lost, is removed.
fn removable(t: &Terminal) -> Result<()> {
    if !matches!(t.ending(), Some(Ending::Exited(_))) && !t.is_lost_kept() {
        bail!("{} is still running: end it first (only an exited terminal is removed)", t.address());
    }
    Ok(())
}
