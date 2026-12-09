//! What tells a chat's devices to ask again what was refused `NotKept`:
//! the session's
//! next write whose switch is done, any request's or a tend's, tells its
//! watches `ChatAgain(Kept)`. Until one is, the relay tries a write of the
//! session itself, 1 second after the refusal, doubling to a minute while
//! each try fails (the daemon deciding, D27), so a session no request or
//! tend writes (one with no chat, whose open was refused) hears too. A try
//! makes every operation a change makes: a live chat's `hot` written again
//! by the rule; for a session with no chat, a file in `state/chat-relay/`
//! written, synced, renamed, the folder synced, then removed (on a full
//! disk a folder can be made while a file can't be written).

use super::store;
use super::store::switch::{Change, Superseded};
use super::{ChatRelays, Inner};
use crate::file_body::say_replaced;
use crate::log::{Log, log};
use anyhow::Result;
use std::time::{Duration, Instant};
use yori_proto::keeping::NotUnderstood;

/// How soon after a `NotKept` the relay first tries a write itself.
const FIRST_TRY: Duration = Duration::from_secs(1);

/// The longest the relay waits between its tries.
const MOST_WAIT: Duration = Duration::from_secs(60);

/// When the relay next tries a write of a session refused `NotKept`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Retry {
    pub at: Instant,
    /// How long it waited before this try: twice that after it, if it fails.
    wait: Duration,
    /// The last failure said of it, so one that stays the same is said once.
    said: String,
}

impl ChatRelays {
    /// Try a write of each session refused `NotKept` whose try is due by
    /// `now`: when the next is due, if any is. Nothing while sealed, and
    /// none due then: unsealing tells [`ChatRelays::retry_news`].
    pub fn retry_due(&self, now: Instant) -> Option<Instant> {
        self.with_inner(|inner, log| {
            if inner.sealed {
                return None;
            }
            let due: Vec<u64> =
                inner.refused_since.iter().filter(|(_, retry)| retry.at <= now).map(|(s, _)| *s).collect();
            inner.try_writes(due, now, log);
            inner.refused_since.values().map(|retry| retry.at).min()
        })
    }

    /// Told each time a session is refused `NotKept` that wasn't already.
    pub fn retry_news(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.inner.lock().unwrap().retry_news.clone()
    }
}

impl Inner {
    /// `session`'s devices were refused `NotKept`: the relay tries a write
    /// of it soon, unless it is already to.
    pub(super) fn not_kept(&mut self, session: u64) {
        if self.refused_since.contains_key(&session) {
            return;
        }
        let retry = Retry { at: Instant::now() + FIRST_TRY, wait: FIRST_TRY, said: String::new() };
        self.refused_since.insert(session, retry);
        self.retry_news.notify_one();
    }

    /// A write of `session` succeeded: if its devices were refused
    /// `NotKept` since they were last told, they are told they may ask
    /// again.
    pub(super) fn kept(&mut self, session: u64) {
        if self.refused_since.remove(&session).is_some() {
            self.untold.kept_again.push(session);
        }
    }

    /// Try a write of each of `sessions` at `now`: one that succeeds tells
    /// its watches `ChatAgain(Kept)`; one that fails waits twice as long
    /// for its next try, at most [`MOST_WAIT`], said once while it fails
    /// the same way.
    pub(super) fn try_writes(&mut self, sessions: Vec<u64>, now: Instant, log: &Log) {
        for session in sessions {
            let Some(retry) = self.refused_since.get(&session).cloned() else { continue };
            let why = match self.try_a_write(session) {
                Ok(replaced) => {
                    say_replaced(log, &format!("the chat of session #{session:016x}"), &replaced);
                    self.kept(session);
                    continue;
                }
                Err(why) => why,
            };
            let said = format!("{why:#}");
            if retry.said != said {
                log!(log, "yori: the chat of session #{session:016x} still can't be written ({said}): tried again");
            }
            let wait = (retry.wait * 2).min(MOST_WAIT);
            self.refused_since.insert(session, Retry { at: now + wait, wait, said });
        }
    }

    /// A write of `session` through every operation a change makes: each
    /// item kept whole that one of this release's at its key replaced.
    fn try_a_write(&self, session: u64) -> Result<Vec<NotUnderstood>> {
        let Some(store) = &self.store else { return Ok(Vec::new()) };
        let Some(chat) = self.chats.get(&session) else { return store.try_a_write().map(|()| Vec::new()) };
        let hot = store::encode_hot(&chat.hot_file(), chat.carried().hot.as_ref())?;
        let change = Change {
            items: Vec::new(),
            converted: Vec::new(),
            cold: None,
            hot: hot.bytes,
            superseded: Superseded::default(),
        };
        store.switch(session, change)?;
        Ok(hot.replaced)
    }
}
