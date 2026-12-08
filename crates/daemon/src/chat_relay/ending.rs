//! A chat's end: recorded first, by one rename
//! of the chat's folder out of its place, then the chat leaves memory, a
//! new `next` is chosen for its session, and its watches are told it
//! has none. A rename that isn't done changes nothing: the chat stays
//! live, in memory and in place, relays as before and is tried again at
//! its next tend; nothing of the session is refused for it, and the
//! failure is said once for as long as it stays the same. The folder
//! that ended is removed, best effort, and one left at the next start.

use super::Inner;
use super::store::Out;
use super::store::switch::Switched;
use crate::log::{Log, log};

impl Inner {
    /// `session`'s chat ends, for `why` (said in the log once it has).
    pub(super) fn end_chat(&mut self, session: u64, why: &str, log: &Log) {
        if !self.chats.contains_key(&session) {
            return;
        }
        if let Some(store) = &self.store {
            let (ended, switched) = match store.move_out(session, Out::Ended) {
                Ok(moved) => moved,
                Err(failed) => return self.unended(session, &failed, log),
            };
            if let Switched::Unsynced(failed) = switched {
                log!(
                    log,
                    "yori: the end of the chat of session #{session:016x} is made, and the disk couldn't be made to keep it ({failed:#}): a power loss may undo it"
                );
            }
            if let Err(failed) = store.remove_ended(&ended) {
                log!(
                    log,
                    "yori: the chat of session #{session:016x} that ended couldn't be deleted ({failed:#}): it is deleted at the next start"
                );
            }
        }
        self.unended.remove(&session);
        self.chats.remove(&session);
        self.next.remove(&session);
        log!(log, "yori: the chat of session #{session:016x} ended: {why}");
        self.untold.changed.push(session);
    }

    /// `session`'s chat's end couldn't be recorded, as `failed` says: it
    /// carries on, said once while the failure stays the same.
    fn unended(&mut self, session: u64, failed: &anyhow::Error, log: &Log) {
        let said = format!("{failed:#}");
        if self.unended.get(&session) == Some(&said) {
            return;
        }
        log!(
            log,
            "yori: the chat of session #{session:016x} should end, and its end couldn't be recorded ({said}): it carries on, and is ended at its next tend"
        );
        self.unended.insert(session, said);
    }
}
