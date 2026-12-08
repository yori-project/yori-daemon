//! The key packages a chat relay keeps for the devices that wait to be
//! let into a chat: at
//! most 8 a device, given in place of any before, for at most 64 devices
//! at once, a device in the chat that keeps some for later among them
//! (it waits once it is out); each device in the chat takes one of each,
//! the same again.

use super::{Roles, SessionChat, too_big};
use bytes::Bytes;
use yori_proto::chat::{MAX_KEY_PACKAGE, MAX_KEY_PACKAGES};
use yori_proto::{ChatDevice, ChatRefusal};

impl SessionChat {
    /// These are `device`'s key packages now: each device in the chat may
    /// take one of them.
    pub fn give_key_packages(&mut self, device: ChatDevice, packages: Vec<Bytes>) -> Result<(), ChatRefusal> {
        if packages.len() > MAX_KEY_PACKAGES {
            return Err(ChatRefusal::TooBig { most: MAX_KEY_PACKAGES as u32 });
        }
        for package in &packages {
            too_big(package, MAX_KEY_PACKAGE)?;
        }
        let most = self.bounds.waiting;
        let joins_the_waiting = !packages.is_empty() && !self.keeps_key_packages(&device);
        if joins_the_waiting && self.kept_for() >= most {
            return Err(ChatRefusal::TooManyWaiting { most: u32::try_from(most).unwrap_or(u32::MAX) });
        }
        let cold = self.cold.change();
        cold.key_packages.insert(device, packages);
        cold.fetched.retain(|(_, of), _| *of != device);
        Ok(())
    }

    /// Whether key packages of `device`'s are kept: it waits to be let
    /// in, or will once it is out of the chat.
    fn keeps_key_packages(&self, device: &ChatDevice) -> bool {
        self.cold.key_packages.get(device).is_some_and(|packages| !packages.is_empty())
    }

    /// How many devices' key packages are kept.
    fn kept_for(&self) -> usize {
        self.cold.key_packages.keys().filter(|device| self.keeps_key_packages(device)).count()
    }

    /// One key package of `device`, for `asker` to add it with: one to each,
    /// the same when asked again, so a lost answer loses none.
    pub fn take_key_package(
        &mut self,
        asker: &ChatDevice,
        device: &ChatDevice,
        roles: &Roles,
    ) -> Result<Bytes, ChatRefusal> {
        self.in_chat(asker)?;
        if !roles.has_role(device) {
            return Err(ChatRefusal::NoRole { device: *device });
        }
        // Held back, it is let in by nobody, a person's add as a client's
        // own, until its hold ends.
        let now = self.clock.now().unix_millis();
        if let Some(remaining) = self.cold.unfollowable.holds.remaining(device, now) {
            return Err(ChatRefusal::HeldBack { remaining });
        }
        if let Some(given) = self.cold.fetched.get(&(*asker, *device)) {
            return Ok(given.clone());
        }
        if self.cold.key_packages.get(device).is_none_or(Vec::is_empty) {
            return Err(ChatRefusal::NoKeyPackage);
        }
        let cold = self.cold.change();
        let package = cold.key_packages.get_mut(device).and_then(Vec::pop).ok_or(ChatRefusal::NoKeyPackage)?;
        cold.fetched.insert((*asker, *device), package.clone());
        Ok(package)
    }
}
