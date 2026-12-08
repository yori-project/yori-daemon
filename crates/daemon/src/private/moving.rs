//! A private move under way: what it changed before it is applied, so it
//! is given up whole however it ends short of that.

use crate::Daemon;
use crate::grant::SessionGrants;
use crate::state::TerminalRecord;
use std::sync::Weak;

/// A private move under way, from its new session's start until it is
/// applied in memory ([`Moving::applied`]). Refused, or dropped at any of
/// its awaits (its connection gone), it is given up whole: each moved
/// terminal's record as it was, a role given in the new session taken
/// back, and the new session gone, its name free. A move the sessions'
/// lock saw applied first stands: an applied move is never undone.
pub(super) struct Moving {
    daemon: Weak<Daemon>,
    /// The new session, whose own start ([`crate::session::Sessions::begin_private`])
    /// is held by its id.
    to: u64,
    /// Each moved terminal's record as it was, by its holder's instance
    /// and its id there.
    before: Vec<((u64, u64), Option<TerminalRecord>)>,
    /// The grant given a role in the new session, if one was.
    given: Option<SessionGrants>,
    /// Applied or refused: nothing is left to give up when it is dropped.
    settled: bool,
}

impl Moving {
    /// The move into session `to`, just begun.
    pub(super) fn begun(daemon: &Daemon, to: u64) -> Moving {
        Moving { daemon: daemon.me.clone(), to, before: Vec::new(), given: None, settled: false }
    }

    /// The record of the terminal at `key` as it was before the move.
    pub(super) fn record_was(&mut self, key: (u64, u64), record: Option<TerminalRecord>) {
        self.before.push((key, record));
    }

    /// `grant` was given a role in the new session.
    pub(super) fn granted(&mut self, grant: SessionGrants) {
        self.given = Some(grant);
    }

    /// The move is applied: it stands.
    pub(super) fn applied(mut self) {
        self.settled = true;
    }

    /// The move was refused: given up now, the records written as they
    /// were before it is answered.
    pub(super) async fn refused(mut self, d: &Daemon) {
        self.settled = true;
        if self.give_up(d) {
            let _ = d.records_written().await;
        }
    }

    /// Give the move up, unless it was applied meanwhile (the new session's
    /// start no longer held, under the sessions' lock its apply takes):
    /// whether it was given up.
    fn give_up(&mut self, d: &Daemon) -> bool {
        if !d.sessions.lock().unwrap().abandoned(self.to, self.to) {
            return false;
        }
        {
            let mut records = d.records.lock().unwrap();
            for (key, was) in self.before.drain(..) {
                // Each still there: a program may have ended meanwhile.
                if let (Some(was), Some(r)) = (was, records.get_mut(&key)) {
                    *r = was;
                }
            }
        }
        if let Some(grant) = self.given.take() {
            grant.take(self.to);
            d.reshare();
        }
        true
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        if let Some(d) = self.daemon.upgrade()
            && self.give_up(&d)
        {
            d.save_records();
        }
    }
}
