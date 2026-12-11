//! `Keep`: a terminal marked kept, or no longer kept.

use crate::Daemon;
use crate::conn::Conn;
use crate::grant_checks::may_change;
use crate::state;
use crate::terminal::Terminal;
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use yori_proto::{self as proto, ServerMsg};

impl Daemon {
    /// `Keep`: a terminal kept, or no longer kept, by someone who may change it.
    pub(super) async fn keep_terminal(&self, conn: &Conn, id: u64, terminal: &str, keep: bool) -> Result<ServerMsg> {
        let t = self.terminal_at(conn, terminal)?;
        may_change(conn.role_in(&t)?, conn.starter(), &t, "keep")?;
        // Lost and kept: still kept, or no longer kept.
        if t.is_lost_kept() {
            if !keep {
                self.keep_lost_no_more(conn, &t).await?;
            }
        } else {
            self.mark_kept(conn, &t, keep).await?;
        }
        Ok(ServerMsg::Done { id })
    }

    /// A running terminal, written down first, then marked: refused,
    /// nothing changes.
    async fn mark_kept(&self, conn: &Conn, t: &Arc<Terminal>, keep: bool) -> Result<()> {
        if !t.is_running() {
            bail!("{} has ended, so it can't be kept: an exited terminal never comes back", t.address());
        }
        self.not_handing_over()?;
        let changed = t.id();
        // Never on an exited one, even if it exited just now: it
        // never comes back.
        let patch = move |file: &mut state::SessionsFile| {
            let terminals = file.sessions.iter_mut().flat_map(|s| &mut s.terminals);
            for e in terminals.filter(|e| e.id == changed && e.ended.is_none()) {
                e.keep = keep;
            }
        };
        let marked = t.clone();
        // Refused if it exited between the check above and now.
        self.persist(patch, move || marked.set_keep(keep)).await.context(if keep {
            "it isn't kept"
        } else {
            "it is still kept"
        })?;
        let what = proto::Happened::TerminalKept { terminal: t.id(), address: t.address(), keep, by: conn.told() };
        self.history.record(t.session(), &t.session_name(), what);
        Ok(())
    }

    /// Lost and kept: no longer kept, a lost terminal like
    /// any other, which leaves the list and never comes back.
    async fn keep_lost_no_more(&self, conn: &Conn, t: &Arc<Terminal>) -> Result<()> {
        self.not_handing_over()?;
        let what =
            proto::Happened::TerminalKept { terminal: t.id(), address: t.address(), keep: false, by: conn.told() };
        self.remove_lost_kept(t, what, conn.told()).await.context("it is still kept")
    }
}
