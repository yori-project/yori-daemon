//! What a chat's files hold: its hot file, which changes
//! with nearly every post, `ChatTaken` and `ChatRead` and stays a few
//! kilobytes, and
//! a generation of its cold file, written anew only when the relay's
//! state, the asks, the reports or the key packages change. The hot file
//! names the generation it goes with, so its rename is the one switch: a
//! new cold file, like a new item, is named by nothing until it is.
//! What they had that this release doesn't understand is carried by each
//! rewrite, and what a legacy reader read is written again in this
//! release's formats by the chat's next write.

mod messages;

use super::{Cold, Held, Holding, Reads, Recent, Relaying, SessionChat, Unsaved, devices_of};
use crate::chat_relay::held::Follower;
use crate::wire::yori::files::m1 as wire;
use std::borrow::Cow;
use std::sync::Arc;
use yori_chat::ChatRelay;
use yori_proto::ChatDevice;
use yori_proto::keeping::Kept;

/// A chat's hot file: how far each device got, what comes next, the
/// messages taken lately, what each person has read, and the generation
/// of its cold file.
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone)]
pub(in crate::chat_relay) struct ColdFile<'a> {
    id: Vec<u8>,
    relay_identity: Vec<u8>,
    cold: Cow<'a, Cold>,
}

/// What was read of a chat: its hot file, the cold file it names, and
/// the items it counts that could be read; what they had that this
/// release doesn't understand, and what of them a legacy reader read.
pub(in crate::chat_relay) struct ReadBack {
    pub hot: HotFile,
    pub cold: ColdFile<'static>,
    pub items: Vec<Held>,
    pub carried: Carried,
    pub legacy: Legacy,
}

/// What a chat's hot file and cold file had that this release doesn't
/// understand, as they were last read or written: each rewrite of them
/// carries it. None for a file a legacy reader read.
#[derive(Default)]
pub(in crate::chat_relay) struct Carried {
    pub hot: Option<Kept<wire::ChatRelayHot>>,
    pub cold: Option<Kept<wire::ChatRelayCold>>,
}

impl Carried {
    /// How many items of their lists this release can't understand: kept
    /// whole, written back, and never acted on.
    pub fn not_understood(&self) -> usize {
        let hot = self.hot.as_ref().map_or(0, |kept| kept.not_understood().len());
        hot + self.cold.as_ref().map_or(0, |kept| kept.not_understood().len())
    }
}

/// What of a chat's files a legacy reader read, which its next write
/// writes in this release's formats: its hot file, its cold file (in a new
/// generation), and its items at these orders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::chat_relay) struct Legacy {
    pub hot: bool,
    pub cold: bool,
    pub items: Vec<u64>,
}

impl Legacy {
    /// Whether a legacy reader read any of them.
    pub fn any(&self) -> bool {
        self.hot || self.cold || !self.items.is_empty()
    }
}

/// What a change to a chat writes, beside its new items and hot file.
pub(in crate::chat_relay) struct Changed {
    pub unsaved: Unsaved,
    /// The orders of the items still held that a legacy reader read,
    /// written again in this release's file major.
    pub converted: Vec<u64>,
    /// The generation of the cold file written for it, and the one it
    /// supersedes; none when the cold part didn't change.
    pub cold: Option<(u64, u64)>,
    /// It writes what a legacy reader read in this release's formats.
    pub converts: bool,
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

    /// What its files had that this release doesn't understand, which
    /// each rewrite of them carries.
    pub fn carried(&self) -> &Carried {
        &self.carried
    }

    /// Its files were written, and carry `carried`: what the next rewrite
    /// of each carries, and no more.
    pub fn wrote(&mut self, carried: Carried) {
        self.carried = Arc::new(carried);
    }

    /// Whether a legacy reader read any of its files and they aren't
    /// written in this release's formats yet.
    pub fn is_legacy(&self) -> bool {
        self.legacy.any()
    }

    /// What changed since it was last written: a cold part changed moves
    /// it on to the next generation of its cold file. What a legacy reader
    /// read is written again: its cold file in the next generation, and
    /// its items still held.
    pub fn take_changed(&mut self) -> Changed {
        let legacy = std::mem::take(&mut self.legacy);
        let unsaved = self.take_unsaved();
        let converted = legacy.items.iter().copied().filter(|order| self.holding.item(*order).is_some()).collect();
        let cold_changed = self.cold.take_changed();
        let cold = (cold_changed || legacy.cold).then(|| {
            let superseded = self.generation;
            self.generation += 1;
            (self.generation, superseded)
        });
        Changed { unsaved, converted, cold, converts: legacy.any() }
    }

    /// The chat `read` was kept of, or why it can't be had back. What no
    /// device is owed of its items is let go of (`take_unsaved`).
    pub fn restore(relaying: Relaying, read: ReadBack) -> Result<SessionChat, String> {
        let Relaying { keys, clock, bounds } = relaying;
        let ReadBack { hot, cold, items, carried, legacy } = read;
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
            carried: Arc::new(carried),
            legacy,
        };
        chat.let_go_of_the_taken();
        Ok(chat)
    }
}
