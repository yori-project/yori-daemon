//! An invite's one join in progress: held while the join
//! runs, and told how its invite ended meanwhile, if it did (withdrawn,
//! expired, revoked by failed joins, its session ended), so the joiner is
//! told that, never only that nobody waits for it (#232).

use super::{Waiter, tell};
use crate::Daemon;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use yori_proto::{InviteEnd, JoinOutcome, ServerMsg};

/// An invite's join in progress.
pub(super) struct Joining {
    join: u64,
    /// How the invite ended meanwhile, if it did: what the joiner is told.
    ended: Option<InviteEnd>,
}

/// Holds an invite's one join in progress until dropped.
pub(super) struct JoinGuard<'d> {
    daemon: &'d Daemon,
    invite: u64,
    join: u64,
}

impl<'d> JoinGuard<'d> {
    /// `join` is `invite`'s join in progress, unless another is: then
    /// `None`.
    pub(super) fn hold(daemon: &'d Daemon, invite: u64, join: u64) -> Option<JoinGuard<'d>> {
        let mut joining = daemon.invites.joining.lock().unwrap();
        if joining.contains_key(&invite) {
            return None;
        }
        joining.insert(invite, Joining { join, ended: None });
        Some(JoinGuard { daemon, invite, join })
    }
}

impl Drop for JoinGuard<'_> {
    fn drop(&mut self) {
        let mut joining = self.daemon.invites.joining.lock().unwrap();
        if joining.get(&self.invite).is_some_and(|joining| joining.join == self.join) {
            joining.remove(&self.invite);
        }
        drop(joining);
        self.daemon.invites.asked.lock().unwrap().remove(&self.join);
    }
}

/// A join's hold on its invite, let go of once, as it is known to have
/// failed: by the inviter's no before the joiner hears it, so a joiner who
/// tries again at once finds the invite free.
pub(super) struct Hold<'d> {
    guard: Mutex<Option<JoinGuard<'d>>>,
    told: AtomicBool,
}

impl<'d> Hold<'d> {
    pub(super) fn of(guard: JoinGuard<'d>) -> Hold<'d> {
        Hold { guard: Mutex::new(Some(guard)), told: AtomicBool::new(false) }
    }

    /// The join `join` failed, as `why` says: the inviter on `waiter` is
    /// told, then the invite is free, so it is never told after it is asked
    /// about the next. Dropped half way and called again, it tells once.
    pub(super) async fn failed(&self, daemon: &Daemon, waiter: &Waiter, join: u64, why: String) {
        daemon.stops.before_letting_go().await;
        if !self.told() {
            tell(waiter, ServerMsg::JoinEnded { join, outcome: JoinOutcome::Refused(why) }).await;
            self.told.store(true, Ordering::Relaxed);
        }
        self.let_go();
    }

    /// Whether the inviter asked about it was told how it ended.
    pub(super) fn told(&self) -> bool {
        self.told.load(Ordering::Relaxed)
    }

    pub(super) fn let_go(&self) {
        drop(self.guard.lock().unwrap().take());
    }
}

impl Daemon {
    /// Invite `invite` ended, `how`: its join in progress, if any, is told
    /// so as it next looks.
    pub(super) fn join_ends_with(&self, invite: u64, how: &InviteEnd) {
        if let Some(joining) = self.invites.joining.lock().unwrap().get_mut(&invite) {
            joining.ended = Some(how.clone());
        }
    }

    /// Why the join `join` with `invite` stops, in the joiner's words: how
    /// the invite ended, if it did meanwhile, else `otherwise`.
    pub(super) fn join_stopped(&self, invite: u64, join: u64, otherwise: &str) -> String {
        let joining = self.invites.joining.lock().unwrap();
        match joining.get(&invite).filter(|joining| joining.join == join).and_then(|joining| joining.ended.as_ref()) {
            Some(how) => format!("{}: ask whoever invited you for a new one", ended_for_the_joiner(how)),
            None => otherwise.to_string(),
        }
    }
}

/// How an invite ended, as its joiner is told.
fn ended_for_the_joiner(how: &InviteEnd) -> String {
    match how {
        InviteEnd::Used { by } => format!("the invite was used meanwhile, by {by}"),
        InviteEnd::Expired => "the invite expired".into(),
        InviteEnd::Revoked => "whoever invited you took the invite away".into(),
        InviteEnd::Failed => "the invite was revoked after 3 joins with it failed".into(),
        InviteEnd::SessionEnded => "the session you were invited to ended".into(),
    }
}
