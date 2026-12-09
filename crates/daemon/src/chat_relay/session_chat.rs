//! One session's chat as this machine relays it: it
//! follows the chat's public state, decides what a post becomes (ordered
//! and held, or refused with nothing changed), who it is held for, which
//! devices wait to be let in, and when to ask for a device to be removed.
//! Deciding only: what it holds is kept in memory here, and written by
//! [`super::store`] from what [`SessionChat::take_unsaved`] says. A change
//! is made on a copy ([`Clone`]), which takes the chat's place only once
//! it is written: its cold part is shared with the chat until changed.

mod facts;
mod files;
mod holds;
mod key_packages;
mod posting;
mod reads;
mod recent;
mod tracked;
mod unfollowable;

use super::bounds::Bounds;
use super::held::{Held, Holding, To, Window};
use bytes::Bytes;
pub(super) use files::{Carried, Changed, ColdFile, HotFile, Legacy, ReadBack};
use reads::{Reader, Reads};
use recent::Recent;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tracked::Tracked;
use unfollowable::Unfollowable;
use yori_chat::{ChatRelay, Clock, Error, RelayIdentity, RelayKey};
use yori_net::PublicKey;
use yori_proto::chat::MAX_CHAT_CHANGE;
use yori_proto::{ChatDevice, ChatPassed, ChatRefusal, Role};

/// Who may be in a session's chat, and who may remove from it: the
/// daemon's facts, read from the trust store as each change is decided.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Roles {
    /// The devices with a role in the session, and each one's role
    /// (`Owner` for the machine's owners' devices).
    pub with_a_role: BTreeMap<ChatDevice, Role>,
    /// Those of them that are devices of an owner of the session's machine.
    pub owners: BTreeSet<ChatDevice>,
}

impl Roles {
    pub fn has_role(&self, device: &ChatDevice) -> bool {
        self.with_a_role.contains_key(device)
    }

    /// `device`'s role in the session, if it has one.
    pub fn role_of(&self, device: &ChatDevice) -> Option<Role> {
        self.with_a_role.get(device).copied()
    }

    pub fn owns_the_machine(&self, device: &ChatDevice) -> bool {
        self.owners.contains(device)
    }
}

/// What a chat is relayed by: this machine's relay keys, its clock and
/// its bounds.
#[derive(Clone)]
pub(super) struct Relaying {
    pub keys: Arc<Keys>,
    pub clock: Arc<dyn Clock>,
    pub bounds: Bounds,
}

/// What this machine's chat relay signs with, and who it is to a chat.
pub(super) struct Keys {
    pub key: RelayKey,
    pub identity: RelayIdentity,
}

/// Whether an owner's device of the session's machine in a chat can still
/// follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Followed {
    BySomeone,
    /// No owner's device of the session's machine is in it and can follow
    /// it: none in it may let anyone in, those
    /// asked out among them.
    ByNobody,
}

/// A post that was taken: where it comes in the chat, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Posted {
    pub order: u64,
    pub at: u64,
}

/// What changed in memory since it was last written.
#[derive(Debug, Default, Clone)]
pub(super) struct Unsaved {
    /// The orders of the items held since.
    pub held: Vec<u64>,
    /// The orders of the items let go of since.
    pub dropped: Vec<u64>,
    /// What went wrong that nobody was answered with, for the log.
    pub said: Vec<String>,
}

/// What of a chat changes only on commits, asks, reports and key
/// packages: its cold file's, written as a new generation when it changed.
#[derive(Debug, Clone, Default)]
pub(super) struct Cold {
    /// The relay's state as last taken from it: its public state and the
    /// proposals that wait.
    relay_state: Vec<u8>,
    key_packages: BTreeMap<ChatDevice, Vec<Bytes>>,
    /// The key package each asker took of whom (asker, then the device it
    /// is of), since that device last gave some: one each.
    fetched: BTreeMap<(ChatDevice, ChatDevice), Bytes>,
    /// The devices whose removal was asked for in this epoch: a request
    /// dies with its epoch, so each is asked for again after a commit.
    asked: BTreeSet<ChatDevice>,
    /// The latest commits and who reported each as one they can't take,
    /// where each device was let in, and each device's re-add hold.
    unfollowable: Unfollowable,
}

#[derive(Clone)]
pub(super) struct SessionChat {
    keys: Arc<Keys>,
    clock: Arc<dyn Clock>,
    relay: ChatRelay,
    /// The generation of its cold file on disk: the next is written for a
    /// change to [`SessionChat::cold`].
    generation: u64,
    /// The devices in the chat, as the relay's state says.
    devices: Vec<ChatDevice>,
    next_order: u64,
    holding: Holding,
    bounds: Bounds,
    /// The messages taken lately: one posted again is answered from here.
    recent: Recent,
    /// What each person has read.
    reads: Reads,
    cold: Tracked<Cold>,
    unsaved: Unsaved,
    /// What its files had that this release doesn't understand, as they
    /// were last read or written: shared with every copy, as only a write
    /// changes it.
    carried: Arc<Carried>,
    /// What of its files a legacy reader read and its next write writes
    /// again in this release's formats.
    legacy: Legacy,
}

impl SessionChat {
    /// The chat whose public state `opener` gave: it must name this relay
    /// and hold that device alone.
    pub fn open(
        Relaying { keys, clock, bounds }: Relaying,
        public_state: &[u8],
        opener: ChatDevice,
    ) -> Result<SessionChat, ChatRefusal> {
        too_big(public_state, MAX_CHAT_CHANGE)?;
        let relay = ChatRelay::observe(&keys.key, &keys.identity, public_state, clock.clone()).map_err(invalid)?;
        let devices = devices_of(&relay).map_err(invalid)?;
        if devices != [opener] {
            return Err(ChatRefusal::Invalid { why: "a chat is opened by the one device in it".into() });
        }
        let relay_state = relay.state().map_err(invalid)?;
        let mut holding = Holding::default();
        holding.follow(opener, 0);
        // Only an owner's device opens a chat.
        let mut reads = Reads::default();
        reads.let_in(Reader::Owners, 0);
        Ok(SessionChat {
            keys,
            clock,
            relay,
            generation: 1,
            devices,
            next_order: 1,
            holding,
            bounds,
            recent: Recent::default(),
            reads,
            cold: Tracked::new(Cold { relay_state, ..Cold::default() }),
            unsaved: Unsaved::default(),
            carried: Arc::default(),
            legacy: Legacy::default(),
        })
    }

    pub fn take_unsaved(&mut self) -> Unsaved {
        std::mem::take(&mut self.unsaved)
    }

    pub fn item(&self, order: u64) -> Option<&Held> {
        self.holding.item(order)
    }

    /// The orders of the items it holds.
    #[cfg(test)]
    pub fn held_orders(&self) -> Vec<u64> {
        self.holding.orders()
    }

    /// How many milliseconds of `device`'s re-add hold are left now.
    #[cfg(test)]
    pub fn hold_left(&self, device: &ChatDevice) -> Option<u64> {
        self.cold.unfollowable.holds.remaining(device, self.clock.now().unix_millis())
    }

    /// How long `device`'s next re-add hold is, if it has one kept.
    #[cfg(test)]
    pub fn next_wait(&self, device: &ChatDevice) -> Option<u64> {
        self.cold.unfollowable.holds.next_wait(device)
    }

    /// What it holds past its floor, in bytes: what counts against the
    /// machine's bound.
    pub fn counted(&self) -> usize {
        self.counted_with(0)
    }

    /// What it would count holding `more` bytes more.
    fn counted_with(&self, more: usize) -> usize {
        (self.holding.bytes() + more).saturating_sub(self.bounds.chat_floor)
    }

    /// What `device` is owed after `after`, within `window`, and the newest it is owed.
    pub fn owed(&self, device: &ChatDevice, after: u64, window: Window) -> (Vec<Held>, u64) {
        (self.holding.owed(device, after, window), self.holding.newest_owed(device))
    }

    /// `device` took every item for it up to `through`: once that is past
    /// the welcome that let it in, its re-add wait goes back to a minute. Not
    /// for a device behind: what it says it took was sent before it fell
    /// behind, and says nothing of following now.
    pub fn taken(&mut self, device: &ChatDevice, through: u64) {
        let behind = self.holding.is_behind(device);
        self.holding.taken(device, through);
        self.let_go_of_the_taken();
        let welcome = self.cold.unfollowable.let_in_of(device).map_or(0, |let_in| let_in.welcome);
        if !behind && through > welcome && self.cold.unfollowable.holds.would_reset(device) {
            self.cold.change().unfollowable.holds.reset(device);
        }
    }

    /// Put the chat in order, by its bounds and by who has a role now
    /// (`None`: not known, so nothing is decided by it): what was held too
    /// long or is too much goes; a device without a role is held nothing
    /// more and waits no longer; and the chat is asked to remove each
    /// device that has no role or fell behind. Whether an owner's device
    /// in the chat can still follow it: one where none can lets nobody in
    /// again, and is ended so that one opens afresh.
    pub fn tend(&mut self, roles: Option<&Roles>) -> Followed {
        self.keep_within_bounds();
        let Some(roles) = roles else { return Followed::BySomeone };
        for (device, _) in self.holding.followers() {
            if !roles.has_role(&device) {
                self.holding.unfollow(&device);
            }
        }
        self.forget_the_roleless(roles);
        self.reads.keep_only(roles);
        // One given its role back before it was removed missed what was
        // passed meanwhile.
        for device in self.devices.clone() {
            if roles.has_role(&device) && !self.holding.follows(&device) {
                self.holding.follow_behind(device, self.next_order - 1);
            }
        }
        self.let_go_of_the_taken();
        if self.cold.unfollowable.holds_others_than(&self.devices) {
            self.cold.change().unfollowable.keep_only(&self.devices);
        }
        self.ask_removals(roles);
        // Only an owner's device lets anyone in: a
        // chat none follows can't take anyone back.
        let follows = |device: &ChatDevice| roles.owns_the_machine(device) && !self.holding.is_behind(device);
        if self.devices.iter().any(follows) { Followed::BySomeone } else { Followed::ByNobody }
    }

    /// Nothing is kept for a device without a role any more: its key
    /// packages, and those taken of it. Changed only if there are any.
    fn forget_the_roleless(&mut self, roles: &Roles) {
        let roleless = |device: &ChatDevice| !roles.has_role(device);
        let kept = &self.cold;
        let holds = kept.unfollowable.holds.holds_any(roleless);
        if holds || kept.key_packages.keys().any(roleless) || kept.fetched.keys().any(|(_, of)| roleless(of)) {
            let cold = self.cold.change();
            cold.key_packages.retain(|device, _| roles.has_role(device));
            cold.fetched.retain(|(_, of), _| roles.has_role(of));
            cold.unfollowable.holds.keep_only(|device| roles.has_role(device));
        }
    }

    /// Let go of what was held longer than the bounds allow, and of the
    /// oldest while the chat holds more than they allow.
    fn keep_within_bounds(&mut self) {
        let (now, bounds) = (self.clock.now().unix_millis(), self.bounds);
        let expired =
            |holding: &Holding| holding.oldest_at().is_some_and(|at| now.saturating_sub(at) >= bounds.held_for);
        let over = |holding: &Holding| holding.bytes() > bounds.chat_bytes || holding.len() > bounds.chat_items;
        while expired(&self.holding) || over(&self.holding) {
            self.drop_oldest();
        }
    }

    /// Let go of the oldest item held, whoever is owed it.
    pub fn drop_oldest(&mut self) {
        self.unsaved.dropped.extend(self.holding.drop_oldest());
        self.let_go_of_the_taken();
    }

    /// The item at `order` couldn't be read back: whoever may have been
    /// owed it is behind.
    pub fn lost(&mut self, order: u64) {
        self.holding.lost(order);
        self.let_go_of_the_taken();
    }

    fn let_go_of_the_taken(&mut self) {
        self.unsaved.dropped.extend(self.holding.trim());
    }

    fn in_chat(&self, device: &ChatDevice) -> Result<(), ChatRefusal> {
        if self.devices.contains(device) { Ok(()) } else { Err(ChatRefusal::NotInChat { device: *device }) }
    }

    /// Ask the chat to remove each device in it that has no role or fell
    /// behind, once an epoch: the request goes
    /// to every device, and the first online commits it.
    fn ask_removals(&mut self, roles: &Roles) {
        let goes = |device: &ChatDevice| !roles.has_role(device) || self.holding.is_behind(device);
        let to_ask: Vec<ChatDevice> =
            self.devices.iter().filter(|device| goes(device) && !self.cold.asked.contains(*device)).copied().collect();
        for device in to_ask {
            match self.ask_removal(&device) {
                Ok(()) => drop(self.cold.change().asked.insert(device)),
                Err(why) => self.unsaved.said.push(format!("couldn't ask a chat to remove a device: {why}")),
            }
        }
    }

    fn ask_removal(&mut self, device: &ChatDevice) -> Result<(), String> {
        let key = PublicKey::from_bytes(*device).map_err(|e| format!("{e:#}"))?;
        let asked = self.relay.ask_removal(&key).map_err(|e| e.to_string())?;
        self.cold.change().relay_state = asked.state;
        self.hold(None, To::Everyone, ChatPassed::ToChat(asked.request.into()));
        Ok(())
    }

    /// Hold what `from` posted (the relay's own with none), the newest.
    fn hold(&mut self, from: Option<ChatDevice>, to: To, what: ChatPassed) -> Posted {
        let posted = Posted { order: self.next_order, at: self.clock.now().unix_millis() };
        self.next_order += 1;
        self.holding.hold(Held { order: posted.order, at: posted.at, from, to, what });
        self.unsaved.held.push(posted.order);
        posted
    }
}

fn too_big(bytes: &[u8], most: usize) -> Result<(), ChatRefusal> {
    if bytes.len() > most { Err(ChatRefusal::TooBig { most: most as u32 }) } else { Ok(()) }
}

fn invalid(error: Error) -> ChatRefusal {
    ChatRefusal::Invalid { why: error.to_string() }
}

fn devices_of(relay: &ChatRelay) -> Result<Vec<ChatDevice>, Error> {
    Ok(relay.devices()?.iter().map(|device| *device.device().as_bytes()).collect())
}
