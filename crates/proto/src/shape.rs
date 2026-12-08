//! Fields appended to types every version reads go in the other side's
//! shape (protocol.md, Rules for changing the protocol): each is marked with
//! the version that added it, and is left out of what is written for, and not
//! looked for in what is read from, a peer of an older version. The peer's
//! version is set around one message's encoding or decoding
//! ([`crate::encode_server_on`], [`crate::decode_server_on`]); anywhere else
//! (JSON, files, a peer of this version) every field is written and read.

use serde::{Deserialize, Deserializer};
use std::cell::Cell;

thread_local! {
    static PEER: Cell<u32> = const { Cell::new(u32::MAX) };
}

/// Run `f` with the peer speaking `version`: what it encodes or
/// decodes is in that version's shape.
pub fn with_peer<R>(version: u32, f: impl FnOnce() -> R) -> R {
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            PEER.with(|p| p.set(self.0));
        }
    }
    let _restore = Restore(PEER.with(|p| p.replace(version)));
    f()
}

fn peer() -> u32 {
    PEER.with(Cell::get)
}

macro_rules! since {
    ($($before:ident, $since:ident, $v:expr;)*) => {$(
        /// The peer's version is older than the one this field came in:
        /// it isn't written.
        pub fn $before<T>(_: &T) -> bool {
            peer() < $v
        }

        /// Read only from a peer of the version this field came in or
        /// later; from an older one, its default, nothing read.
        pub fn $since<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
            if peer() < $v { Ok(T::default()) } else { T::deserialize(d) }
        }
    )*};
}

since! {
    before_16, since_16, 16;
    before_18, since_18, 18;
    before_20, since_20, 20;
    before_22, since_22, 22;
    before_agent_list, since_agent_list, crate::AGENT_LIST_SINCE;
    before_seen, since_seen, crate::SEEN_SINCE;
    before_orchestrate, since_orchestrate, crate::ORCHESTRATE_SINCE;
    before_shared, since_shared, crate::SHARED_SINCE;
    before_machine_seen, since_machine_seen, crate::MACHINE_SEEN_SINCE;
    before_worktree_sizes, since_worktree_sizes, crate::WORKTREE_SIZES_SINCE;
    before_conversation, since_conversation, crate::CONVERSATION_SINCE;
    before_relay, since_relay, crate::RELAY_SINCE;
    before_chat, since_chat, crate::CHAT_SINCE;
}
