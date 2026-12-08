//! What a session's chat is, as anyone may know it: its id, and what each
//! device is told of it.
//! Nothing here opens a message.

use super::{Reader, Roles, SessionChat};
use bytes::Bytes;
use yori_proto::{ChatDevice, ChatInfo, ChatStanding, HeldBack};

impl SessionChat {
    /// Its public facts, for `device`. A device held back from being let
    /// in again is listed with what is left of its hold, not as waiting.
    pub fn info(&self, device: &ChatDevice, roles: &Roles) -> ChatInfo {
        let now = self.clock.now().unix_millis();
        let holds = &self.cold.unfollowable.holds;
        let held_back: Vec<HeldBack> = holds
            .held(now)
            .into_iter()
            .filter(|(held, _)| roles.has_role(held) && !self.devices.contains(held))
            .map(|(device, remaining)| HeldBack { device, remaining })
            .collect();
        let waits = |(waiting, packages): (&ChatDevice, &Vec<Bytes>)| {
            let held = holds.remaining(waiting, now).is_some();
            let outside = !self.devices.contains(waiting);
            (!packages.is_empty() && roles.has_role(waiting) && outside && !held).then_some(*waiting)
        };
        let waiting: Vec<ChatDevice> = self.cold.key_packages.iter().filter_map(waits).collect();
        let listed = self.devices.iter().chain(&waiting).chain(held_back.iter().map(|held| &held.device));
        let roles_told = listed.filter_map(|listed| roles.role_of(listed).map(|role| (*listed, role))).collect();
        ChatInfo {
            id: self.id(),
            epoch: self.relay.epoch(),
            devices: self.devices.clone(),
            waiting,
            held_back,
            you: self.standing(device),
            roles: roles_told,
            unread: self.reads.unread(Reader::of(device, roles)),
        }
    }

    fn standing(&self, device: &ChatDevice) -> ChatStanding {
        if !self.devices.contains(device) {
            let held = self.cold.key_packages.get(device).map_or(0, Vec::len);
            return ChatStanding::Outside { key_packages: u32::try_from(held).unwrap_or(u32::MAX) };
        }
        if self.holding.is_behind(device) {
            return ChatStanding::Behind;
        }
        match self.cold.unfollowable.let_in_of(device) {
            Some(let_in) if self.holding.owes_welcome(device) => ChatStanding::Joining { epoch: let_in.epoch },
            _ => ChatStanding::Inside,
        }
    }

    /// Whether a re-add hold ended in `(since, now]`, by the relay's clock.
    pub fn hold_ended_between(&self, since: u64, now: u64) -> bool {
        self.cold.unfollowable.holds.ended_between(since, now)
    }

    /// When the next re-add hold to end after `now` ends.
    pub fn next_hold_end(&self, now: u64) -> Option<u64> {
        self.cold.unfollowable.holds.next_end(now)
    }

    /// Its id, which every device names it by.
    pub fn id(&self) -> Bytes {
        Bytes::copy_from_slice(self.relay.id().as_bytes())
    }

    /// Whether it is the chat with the id `chat`: a session's chat opened
    /// afresh is another, counting its items from 1 again.
    pub fn is(&self, chat: &[u8]) -> bool {
        self.relay.id().as_bytes() == chat
    }
}
