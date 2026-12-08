//! How a change to the trust store reaches the connections it let in, at
//! once: sessions taken away closed as `Leave` closes them,
//! roles lowered taken by every terminal watched, and a connection left
//! with nothing closed with the reason.

use crate::identity::Trusted;
use crate::served::Hangup;
use crate::{Conn, Daemon, Grant, TrustedConn, events, flush_wait};
use yori_proto::ServerMsg;

/// How many [`flush_wait`]s a connection the daemon closes may take to
/// end, at most: its chat watches, its reason and its writer each wait one,
/// and one more is the margin.
const CLOSING_WAITS: u32 = 4;

impl Daemon {
    /// Close each of `closing`, its key no longer trusted, saying why, all
    /// at once: nothing it sends is read from then on, and it drives and
    /// watches nothing. Then wait until each has been served to its end,
    /// its writer finished or cut off: at most [`flush_wait`] for a
    /// member's chat watches to say why they ended, [`flush_wait`] to take
    /// the reason and [`flush_wait`] more to be written what it was owed
    /// (so about 6 s for one that stopped reading). Takes them: no way to
    /// their writers may be held here while they end.
    pub(super) async fn close_untrusted(&self, closing: Vec<TrustedConn>) {
        let cut_off = |c: &TrustedConn| {
            Hangup::CutOff(format!("this machine no longer trusts your key {}", c.key.fingerprint().short()))
        };
        self.hang_up(closing.into_iter().map(|c| (cut_off(&c), c)).collect()).await;
    }

    /// End `c`, its key let in still, which didn't take in time what it was
    /// owed: nothing more is sent to it, and it is told nothing of being
    /// let in no more, so its client dials again (#231). Waits, as
    /// [`Daemon::close_untrusted`] does, until it has been served to its end.
    async fn end_unflushed(&self, c: TrustedConn) {
        self.hang_up(vec![(Hangup::Unflushed, c)]).await;
    }

    /// Hang up on each connection as said, all at once, then wait until
    /// each has been served to its end.
    async fn hang_up(&self, closing: Vec<(Hangup, TrustedConn)>) {
        let mut ending = Vec::new();
        for (hangup, c) in closing {
            c.conn.hangup.send_if_modified(|now| hang_up_as(now, hangup));
            ending.push(c.ended.clone());
        }
        for mut ended in ending {
            // Bounded by the connection's own three waits; this bound is a
            // safety net past them, with one more wait's margin for the
            // rest of its teardown on a loaded machine, so it never cuts a
            // connection's end short. Over the network, its close says why
            // too, once its last message has been delivered, the daemon
            // listening meanwhile ([`crate::served::CutOff`]).
            let _ = tokio::time::timeout(flush_wait() * CLOSING_WAITS, ended.wait_for(|e| *e)).await;
        }
    }

    /// `c` now has what `now` gives its key: sessions taken away are
    /// revoked, roles changed are taken at once, sessions given are added.
    /// A connection left with nothing is closed.
    pub(crate) async fn apply_trust(&self, c: TrustedConn, now: Option<&Trusted>) {
        self.apply_trust_by(c, now, None).await;
    }

    /// As [`Daemon::apply_trust`], a role changed by `by` where an Owner's
    /// `MemberRole` changed it: what control news says lowered a driver.
    pub(super) async fn apply_trust_by(
        &self,
        c: TrustedConn,
        now: Option<&Trusted>,
        by: Option<&crate::terminal::Who>,
    ) {
        if loses_everything(&c.conn.grant, now) {
            self.close_untrusted(vec![c]).await;
            return;
        }
        let (Grant::Sessions(grants), Some(now)) = (&c.conn.grant, now) else { return };
        if now.owner {
            // A member trusted as a device too: it keeps what it has until
            // it connects again, as Owner of the machine.
            return;
        }
        let before = c.conn.grant.roles().unwrap_or_default();
        let (mut revoked, mut handed_over) = (false, true);
        for (session, role) in &before {
            match now.sessions.get(session) {
                None => {
                    handed_over &= self.revoke(&c.conn, *session).await;
                    revoked = true;
                }
                Some(r) if r != role => {
                    grants.give(*session, *r);
                    self.sessions.lock().unwrap().set_role(*session, c.conn.id, *r, by);
                    // Its listing's role, kept current.
                    self.events.role_changed(c.conn.id, *session, *r);
                }
                Some(_) => {}
            }
        }
        for (session, role) in &now.sessions {
            if !before.contains_key(session) {
                grants.give(*session, *role);
            }
        }
        // Nothing about what was taken may reach it after this answers: one
        // that doesn't take what it was sent in time is closed instead.
        if revoked && !(handed_over && c.conn.flushed().await) {
            self.end_unflushed(c).await;
        }
    }

    /// Take session `session` from `conn`'s grant, as `Leave` would: out of
    /// the session's members, its channels there closed (each answered
    /// `Closed`), told why, and nothing more of it sent. Whether all of it
    /// was handed to its writer in time (a connection that stopped reading
    /// fills its queue).
    pub(super) async fn revoke(&self, conn: &Conn, session: u64) -> bool {
        let label = self.session_label(session);
        if let Grant::Sessions(g) = &conn.grant {
            g.take(session);
        }
        // Its watch of the session's chat ends now.
        self.chat_relays.woke(session);
        // Its subscription forgets it (as removed), then the session its member.
        self.events.revoked(conn.id, session);
        self.sessions.lock().unwrap().leave(session, conn.id);
        // Each channel closed is told why first, so whoever shows it can say
        // so (a pane: "detached: your access to pair was removed"); channel 0
        // too, for a connection with none open.
        let why = format!("your access to {label} was removed");
        let mut told = Vec::new();
        for channel in conn.close_session(session).await {
            told.push((channel, ServerMsg::Error { id: None, message: why.clone() }));
            told.push((channel, ServerMsg::Closed));
        }
        told.push((0, ServerMsg::Error { id: None, message: why }));
        let send_all = async {
            for msg in told {
                let closed = (matches!(msg.1, ServerMsg::Closed)).then_some(msg.0);
                if conn.out.send(msg).await.is_err() {
                    return false;
                }
                // Its `Closed` is queued: the number may go to another now.
                if let Some(n) = closed {
                    conn.closed(n);
                }
            }
            // What its subscription had on its way is handed over before the end.
            let (_, now) = self.events.now();
            events::listed_first(&self.events, conn.id, now).await;
            true
        };
        matches!(tokio::time::timeout(flush_wait(), send_all).await, Ok(true))
    }
}

/// A connection hung up on as `now` says is hung up on as `hangup` says,
/// unless it is cut off already: that is never taken back, as its last
/// message says so (#231). Whether `now` changed.
pub(super) fn hang_up_as(now: &mut Option<Hangup>, hangup: Hangup) -> bool {
    if matches!(now, Some(Hangup::CutOff(_))) {
        return false;
    }
    *now = Some(hangup);
    true
}

/// A connection with `grant` keeps nothing once its key gives `now`: none
/// at all, or a device that is a device no more.
pub(super) fn loses_everything(grant: &Grant, now: Option<&Trusted>) -> bool {
    match (grant, now) {
        (_, None) => true,
        (Grant::Machine, Some(t)) => !t.owner,
        (Grant::Sessions(_), Some(_)) => false,
    }
}

#[cfg(test)]
mod tests;
