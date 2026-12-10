//! An owner drops a stuck chat: one that can never be
//! read here again (its status `Waits` for files that can't be read, or
//! relay keys that can't be loaded) is never thrown away by the relay
//! itself. An owner's device may drop it: the chat is read again first,
//! as a look does, so one that would have recovered is never dropped;
//! then its folder is renamed out of place, kept as it was and never read
//! again. The next owner's device to open chat starts a fresh one. A drop
//! refused is never tried again by the relay: a person asks again.

use super::store::Out;
use super::store::switch::Switched;
use super::{Answer, ChatRelays, Inner};
use crate::log::{Log, log};
use yori_proto::{ChatDevice, ChatRefusal, WhyWaits};

impl ChatRelays {
    /// `device` drops `session`'s stuck chat.
    pub fn drop_stuck(&self, session: u64, device: &ChatDevice) -> Answer<()> {
        self.with_inner(|inner, log| inner.drop_stuck(session, device, log))
    }
}

impl Inner {
    fn drop_stuck(&mut self, session: u64, device: &ChatDevice, log: &Log) -> Answer<()> {
        if self.sealed {
            return Ok(Err(ChatRefusal::Restarting));
        }
        // Roles that can't be read are a later release's: an update ends it.
        let Some(roles) = (self.roles)(session) else { return Ok(Err(ChatRefusal::NotStuck)) };
        if !roles.owns_the_machine(device) {
            return Ok(Err(ChatRefusal::OwnersOnly));
        }
        self.read_again(session, log);
        let Some(why) = self.left_alone.get(&session).copied().filter(|why| is_stuck(*why)) else {
            return Ok(Err(ChatRefusal::NotStuck));
        };
        let Some(store) = &self.store else { return Ok(Err(ChatRefusal::NotStuck)) };
        let (dropped, switched) = match store.move_out(session, Out::Dropped) {
            Ok(moved) => moved,
            Err(failed) => {
                log!(log, "yori: the stuck chat of session #{session:016x} couldn't be dropped ({failed:#}): not kept");
                return Ok(Err(ChatRefusal::NotKept));
            }
        };
        if let Switched::Unsynced(failed) = switched {
            log!(
                log,
                "yori: the drop of the chat of session #{session:016x} is made, and the disk couldn't be made to keep it ({failed:#}): a power loss may undo it"
            );
        }
        self.left_alone.remove(&session);
        self.waiting_since.remove(&session);
        self.next.remove(&session);
        let by = yori_net::key::fingerprint(device);
        log!(
            log,
            "yori: device {by} dropped the chat of session #{session:016x}, which waited as {}: kept as it was ({})",
            stuck_words(why),
            dropped.display()
        );
        self.untold.changed.push(session);
        Ok(Ok(()))
    }
}

/// Whether a chat that waits for `why` is one only a person can end: its
/// files can't be read, or the relay keys can't be loaded. One a newer
/// build kept, or whose roles can't be read, an update ends.
pub(super) fn is_stuck(why: WhyWaits) -> bool {
    matches!(why, WhyWaits::Unreadable | WhyWaits::RelayKeys)
}

fn stuck_words(why: WhyWaits) -> &'static str {
    match why {
        WhyWaits::Unreadable => "its files couldn't be read",
        WhyWaits::RelayKeys => "this machine's relay keys couldn't be loaded",
        WhyWaits::NewerBuild | WhyWaits::Roles => "it couldn't be had back",
    }
}
