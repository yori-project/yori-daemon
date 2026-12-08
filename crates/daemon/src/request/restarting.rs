//! `Update`, `Handover` and `HandoverInPlace`: an owner putting a new
//! daemon in this one's place.

use crate::Daemon;
use crate::conn::Conn;
use crate::connection::ASKED_HANDOVER;
use crate::update;
use anyhow::{Result, bail};
use std::sync::atomic::Ordering;
use yori_proto::{BuildInfo, ServerMsg};

impl Daemon {
    /// `Update`: an owner may update the
    /// machine over the network too; what is installed is checked by its
    /// signature, never by who asked.
    pub(super) async fn update_machine(&self, conn: &Conn, id: u64, version: Option<String>) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can update it");
        }
        let (Some(home), Some(updater)) = (self.config.home.clone(), self.config.updater.clone()) else {
            bail!("this daemon can't update its machine: it runs without a yori binary of its own");
        };
        tokio::task::spawn_blocking(move || update::start(&home, &updater, version)).await??;
        Ok(ServerMsg::Done { id })
    }

    /// `Handover`: to a binary started on this machine,
    /// answered with how many terminals it hands over.
    pub(super) async fn restart_by_handover(
        &self,
        conn: &Conn,
        successor: &BuildInfo,
        force: bool,
        check: bool,
    ) -> Result<u32> {
        only_an_owner_here(conn)?;
        let terminals = self.hand_over(successor, force, check, false).await?;
        if !check {
            conn.handed_over.store(ASKED_HANDOVER, Ordering::SeqCst);
        }
        Ok(terminals)
    }

    /// `HandoverInPlace`: only a daemon its service manager started restarts
    /// in place; any other hands over and exits, as it always has.
    pub(super) async fn restart_in_place(
        &self,
        conn: &Conn,
        id: u64,
        successor: &BuildInfo,
        force: bool,
    ) -> Result<ServerMsg> {
        only_an_owner_here(conn)?;
        if !self.config.service {
            let terminals = self.hand_over(successor, force, false, false).await?;
            conn.handed_over.store(ASKED_HANDOVER, Ordering::SeqCst);
            Ok(ServerMsg::HandoverOk { id, terminals })
        } else {
            let (terminals, round) = self.hand_over_in_place(successor, force).await?;
            conn.handed_over.store(round, Ordering::SeqCst);
            Ok(ServerMsg::HandingOverInPlace { id, terminals })
        }
    }
}

/// Who may restart the daemon: an owner, on this machine, never over the network.
fn only_an_owner_here(conn: &Conn) -> Result<()> {
    if !conn.grant.owns_machine() {
        bail!("only an owner can restart the daemon");
    }
    if conn.peer.is_network() {
        bail!("the daemon is restarted only on this machine, never over the network");
    }
    Ok(())
}
