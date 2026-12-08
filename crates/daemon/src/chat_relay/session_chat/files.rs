//! What a chat's files hold: its hot file, which changes
//! with nearly every post, `ChatTaken` and `ChatRead` and stays a few
//! kilobytes, and
//! a generation of its cold file, written anew only when the relay's
//! state, the asks, the reports or the key packages change. The hot file
//! names the generation it goes with, so its rename is the one switch: a
//! new cold file, like a new item, is named by nothing until it is.

use super::{Cold, Held, Holding, Reads, Recent, Relaying, SessionChat, Unsaved, devices_of};
use crate::chat_relay::held::Follower;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use yori_chat::ChatRelay;
use yori_proto::ChatDevice;

/// A chat's hot file: how far each device got, what comes next, the
/// messages taken lately, what each person has read, and the generation
/// of its cold file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::chat_relay) struct HotFile {
    id: Vec<u8>,
    pub generation: u64,
    next_order: u64,
    followers: Vec<(ChatDevice, Follower)>,
    recent: Recent,
    reads: Reads,
}

impl HotFile {
    /// The order the chat's next item gets: an item file at or past it was
    /// never held.
    pub fn next_order(&self) -> u64 {
        self.next_order
    }
}

/// A generation of a chat's cold file: who relays it, and its [`Cold`]
/// part.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in crate::chat_relay) struct ColdFile<'a> {
    id: Vec<u8>,
    relay_identity: Vec<u8>,
    cold: Cow<'a, Cold>,
}

/// What was read of a chat: its hot file, the cold file it names, and
/// the items it counts that could be read.
pub(in crate::chat_relay) struct ReadBack {
    pub hot: HotFile,
    pub cold: ColdFile<'static>,
    pub items: Vec<Held>,
}

/// What a change to a chat writes, beside its new items and hot file.
pub(in crate::chat_relay) struct Changed {
    pub unsaved: Unsaved,
    /// The generation of the cold file written for it, and the one it
    /// supersedes; none when the cold part didn't change.
    pub cold: Option<(u64, u64)>,
}

impl SessionChat {
    /// Its hot file as it is now.
    pub fn hot_file(&self) -> HotFile {
        HotFile {
            id: self.id().to_vec(),
            generation: self.generation,
            next_order: self.next_order,
            followers: self.holding.followers(),
            recent: self.recent.clone(),
            reads: self.reads.clone(),
        }
    }

    /// Its cold file as it is now.
    pub fn cold_file(&self) -> ColdFile<'_> {
        ColdFile {
            id: self.id().to_vec(),
            relay_identity: self.keys.identity.to_bytes().to_vec(),
            cold: Cow::Borrowed(&self.cold),
        }
    }

    /// What changed since it was last written: a cold part changed moves
    /// it on to the next generation of its cold file.
    pub fn take_changed(&mut self) -> Changed {
        let unsaved = self.take_unsaved();
        let cold = self.cold.take_changed().then(|| {
            let superseded = self.generation;
            self.generation += 1;
            (self.generation, superseded)
        });
        Changed { unsaved, cold }
    }

    /// The chat `read` was kept of, or why it can't be had back. What no
    /// device is owed of its items is let go of (`take_unsaved`).
    pub fn restore(relaying: Relaying, read: ReadBack) -> Result<SessionChat, String> {
        let Relaying { keys, clock, bounds } = relaying;
        let ReadBack { hot, cold, items } = read;
        if hot.id != cold.id {
            return Err("its hot file and its cold file are of different chats".into());
        }
        if cold.relay_identity != keys.identity.to_bytes() {
            return Err("it names a relay identity that isn't this machine's now".into());
        }
        let mut cold = cold.cold.into_owned();
        // A hold ends at most its own length from now, whatever the clock
        // did while it was kept.
        cold.unfollowable.holds.read_back(clock.now().unix_millis());
        let relay = ChatRelay::restore(&keys.key, &keys.identity, &cold.relay_state, clock.clone())
            .map_err(|e| e.to_string())?;
        if relay.id().as_bytes() != hot.id.as_slice() {
            return Err("its relay's state is of another chat".into());
        }
        let devices = devices_of(&relay).map_err(|e| e.to_string())?;
        let mut chat = SessionChat {
            keys,
            clock,
            relay,
            generation: hot.generation,
            devices,
            next_order: hot.next_order,
            holding: Holding::restored(items, hot.followers),
            bounds,
            recent: hot.recent,
            reads: hot.reads,
            cold: super::Tracked::new(cold),
            unsaved: Unsaved::default(),
        };
        chat.let_go_of_the_taken();
        Ok(chat)
    }
}
