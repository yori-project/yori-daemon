//! An invite's three joins: each is taken,
//! on disk, before its joiner is given anything the six digits could be
//! worked out from, and none is ever given back, however the join ends. So
//! what bounds the tries at the digits can't be undone by hanging up, by
//! cutting the inviter off, by a crash or by a disk that takes no writes.

use crate::{Daemon, identity, log};
use std::time::Instant;
use yori_net::trust::{Invite, show_id};
use yori_proto::{Happened, InviteEnd};

/// What a joiner is told when its invite's joins were all taken.
const ALL_TAKEN: &str = "the invite was revoked after 3 joins with it failed: ask whoever invited you for a new one";
/// What a joiner is told when its invite went while it proved its code.
const GONE: &str = "the invite lets nobody in any more: ask whoever invited you for a new one";
/// What a joiner is told when nothing could be written down in its time.
const BUSY: &str = "that machine is busy changing who it trusts, so nobody was asked: try again";
/// What a joiner is told when its join couldn't be written down.
const NOT_WRITTEN: &str = "that machine couldn't write the join down, so nobody was asked: try again";

impl Daemon {
    /// Take one of `invite`'s joins, written down: whether it was the last,
    /// or why there is none to take, for the joiner. Its caller holds the
    /// invite, and never waits for this inside anything that can be dropped:
    /// a change let go of half way could be written over.
    /// What it waits for before it changes anything, it waits for until `by`.
    pub(super) async fn take_a_join(&self, invite: u64, by: Instant) -> Result<bool, String> {
        let left = by.saturating_duration_since(Instant::now());
        let Ok(_one) = tokio::time::timeout(left, self.changing_trust.lock()).await else {
            return Err(BUSY.into());
        };
        let now = identity::now();
        match self.identity.read(|t| t.invite(invite).cloned()).flatten() {
            Some(i) if i.lets_in(now).is_none() => return Err(GONE.into()),
            Some(i) if i.joins_all_taken() => return Err(ALL_TAKEN.into()),
            Some(_) => {}
            None => return Err(GONE.into()),
        }
        self.write_trust(move |t| t.take_a_join(invite, now)).await.map_err(|e| {
            log!(self.config.log, "yori: a join with invite {} couldn't be written down: {e:#}", show_id(invite));
            NOT_WRITTEN.to_string()
        })
    }

    /// The join that took `invite`'s last ended without letting anyone in:
    /// the invite goes, and whoever waits on it is told. Only that join
    /// calls this, so one that ended never takes it from one under way.
    pub(super) async fn last_join_failed(&self, invite: &Invite) {
        let id = invite.id;
        let _one = self.changing_trust.lock().await;
        let there = self.identity.read(|t| t.invite(id).is_some()).unwrap_or(false);
        if !there {
            return;
        }
        // One that can't be written stays, every join of it taken, and goes
        // as the next daemon starts.
        let removed = self.write_trust(move |t| t.remove_invite(id)).await;
        drop(_one);
        match removed {
            Ok(_) => {
                log!(self.config.log, "yori: invite {} was revoked after 3 failed joins", show_id(id));
                let failed = Happened::InviteEnded { invite: id, how: InviteEnd::Failed, by: None };
                self.record_in(invite.session, failed);
            }
            Err(e) => log!(self.config.log, "yori: invite {} couldn't be taken away: {e:#}", show_id(id)),
        }
        self.invite_ended(id, InviteEnd::Failed, "3 joins with it failed, so it was revoked").await;
    }
}
