//! Invites and roles taken away by time or with their session: invites as
//! they expire, and a removed session's invites and members' roles.

use crate::identity;
use crate::{Daemon, TaskGuard, TrustedConn, log};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use yori_net::trust::show_id;
use yori_proto::{Happened, InviteEnd};

impl Daemon {
    /// Session `session` was removed (its last terminal gone):
    /// its invites and its members' roles there go, written down, and every
    /// connection that loses something is told as `Untrust` tells it.
    pub(crate) async fn session_gone(&self, session: u64) {
        // Its chat goes with it, and everything held of it.
        self.chat_session_ended(session).await;
        let has = self
            .identity
            .read(|t| {
                t.invites.iter().any(|i| i.session == session)
                    || t.members.iter().any(|m| m.sessions.iter().any(|s| s.session == session))
            })
            .unwrap_or(false);
        if !has {
            return;
        }
        let _one = self.changing_trust.lock().await;
        // It goes on listening until the members cut off have been told
        // why, as `Untrust` does (#231): stopping first would close their
        // connections with nothing said, and their clients would dial
        // again where nothing listens.
        let closing = crate::access::Closing::begin(self);
        let forgotten = match self.write_trust(move |t| Ok(t.forget_session(session))).await {
            Ok(f) => f,
            Err(e) => {
                log!(self.config.log, "yori: couldn't forget a removed session's invites and members: {e:#}");
                closing.end().await;
                return;
            }
        };
        for key in &forgotten.members {
            let now = self.identity.trusted(key);
            let live: Vec<TrustedConn> =
                self.trusted.lock().unwrap().values().filter(|c| c.key == *key).cloned().collect();
            futures_util::future::join_all(live.into_iter().map(|c| self.apply_trust(c, now.as_ref()))).await;
        }
        drop(_one);
        closing.end().await;
        for invite in forgotten.invites {
            self.invite_ended(invite, InviteEnd::SessionEnded, "its session ended").await;
        }
    }

    /// Every session the trust store names (invites, members' roles) that
    /// isn't there once the daemon has adopted what comes back: forgotten
    /// as if it had just been removed. Removals while it
    /// runs are handed on as they happen; this catches any whose hand-on
    /// was lost (no runtime to run it, a crash in between). A session the
    /// sessions file keeps for a later release's terminals is there,
    /// though this release holds none of it; and while the sessions file
    /// couldn't be read, which sessions are there isn't known, so none is
    /// forgotten.
    pub(crate) async fn forget_gone_sessions(&self) {
        if self.sessions_unread.load(Ordering::SeqCst) {
            return;
        }
        let named: BTreeSet<u64> = self
            .identity
            .read(|t| {
                let invited = t.invites.iter().map(|i| i.session);
                invited.chain(t.members.iter().flat_map(|m| m.sessions.iter().map(|s| s.session))).collect()
            })
            .unwrap_or_default();
        let kept = self.sessions_kept.lock().unwrap().sessions_holding_kept_whole().clone();
        let gone: Vec<u64> = {
            let sessions = self.sessions.lock().unwrap();
            named.into_iter().filter(|id| sessions.get(*id).is_none() && !kept.contains(id)).collect()
        };
        for id in gone {
            self.session_gone(id).await;
        }
    }

    /// Take away every invite expired by now, if any is: the one place an
    /// invite is found over by its time, so each one's waiter is told
    /// (`InviteOver`, expired) and its session's history says so. Making an
    /// invite never takes one away by itself.
    pub(crate) async fn take_expired_away(&self) -> anyhow::Result<()> {
        let now = identity::now();
        if !self.identity.read(|t| t.invites.iter().any(|i| !i.is_live(now))).unwrap_or(false) {
            return Ok(());
        }
        let _one = self.changing_trust.lock().await;
        // Each one's session, for its history.
        let sessions: std::collections::BTreeMap<u64, u64> =
            self.identity.read(|t| t.invites.iter().map(|i| (i.id, i.session)).collect()).unwrap_or_default();
        let gone = self.write_trust(move |t| Ok(t.prune_invites(identity::now()))).await?;
        drop(_one);
        for id in gone {
            log!(self.config.log, "yori: invite {} expired", show_id(id));
            if let Some(session) = sessions.get(&id) {
                self.record_in(*session, Happened::InviteEnded { invite: id, how: InviteEnd::Expired, by: None });
            }
            self.invite_ended(id, InviteEnd::Expired, "it expired").await;
        }
        Ok(())
    }

    /// Take expired invites away when they expire, so a machine with
    /// nobody else to let in stops listening at once: for as long as the
    /// task this returns is kept.
    pub(crate) fn expire_invites(self: &Arc<Self>) -> TaskGuard {
        let me = Arc::downgrade(self);
        let mut changed = self.trust_changed.subscribe();
        TaskGuard::spawn(async move {
            loop {
                let Some(daemon) = me.upgrade() else { return };
                changed.borrow_and_update();
                let next = daemon.identity.read(|t| t.invites.iter().map(|i| i.expires).min()).flatten();
                let now = identity::now();
                if next.is_some_and(|at| at <= now) {
                    match daemon.take_expired_away().await {
                        Ok(()) => continue,
                        // Tried again in a minute, or at the next change.
                        Err(e) => log!(daemon.config.log, "yori: couldn't take expired invites away: {e:#}"),
                    }
                }
                drop(daemon);
                // The wall clock may jump: looked at again at least once a minute.
                let wait =
                    next.map_or(Duration::from_secs(60), |at| Duration::from_secs(at.saturating_sub(now).clamp(1, 60)));

                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    r = changed.changed() => if r.is_err() { return },
                }
            }
        })
    }
}
