//! When re-add holds end: a chat whose device's hold ends
//! is woken then, so its status lists that device as waiting again, which
//! every watch is told, and its letter's client (or an owner at a
//! person's word) adds it. Nothing is written as a hold ends: whether a
//! device is held back is read from its hold's end and the relay's clock.

use super::ChatRelays;

impl ChatRelays {
    /// Wake each session whose chat had a hold end after `since` and by
    /// now, by the relay's clock: now, and when the next hold ends, if
    /// any does (each in milliseconds since 1970).
    pub fn holds_ended(&self, since: u64) -> (u64, Option<u64>) {
        self.with_inner(|inner, _| {
            let now = inner.clock.now().unix_millis();
            let mut next: Option<u64> = None;
            for (session, chat) in &inner.chats {
                if chat.hold_ended_between(since, now) {
                    inner.untold.changed.push(*session);
                }
                next = match (next, chat.next_hold_end(now)) {
                    (Some(at), Some(end)) => Some(at.min(end)),
                    (at, end) => at.or(end),
                };
            }
            (now, next)
        })
    }

    /// Told each time a device is held back, so whoever waits for the next
    /// hold to end looks again.
    pub fn hold_news(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.hold_news.clone()
    }
}
