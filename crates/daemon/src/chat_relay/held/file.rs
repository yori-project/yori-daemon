//! An item held as its file's message, and a follower as its hot file's,
//! each checked as it is read back.

use super::{Follower, Held, To};
use crate::chat_relay::file_values::{device, present};
use crate::wire::yori::files::m1 as wire;
use wire::chat_relay_item::passed::What;
use wire::chat_relay_item::to::To as ToCase;
use yori_proto::{ChatDevice, ChatPassed};

impl Held {
    /// Its item file's message.
    pub fn to_wire(&self) -> wire::ChatRelayItem {
        let to = match self.to {
            To::Everyone => ToCase::Everyone(wire::chat_relay_item::to::Everyone {}),
            To::Device(device) => ToCase::Device(device.to_vec()),
        };
        let what = match &self.what {
            ChatPassed::ToChat(bytes) => What::ToChat(bytes.to_vec()),
            ChatPassed::Welcome(bytes) => What::Welcome(bytes.to_vec()),
            ChatPassed::History(bytes) => What::History(bytes.to_vec()),
        };
        wire::ChatRelayItem {
            required: Vec::new(),
            order: self.order,
            at: self.at,
            from: self.from.map(|device| device.to_vec()),
            to: Some(wire::chat_relay_item::To { to: Some(to) }),
            what: Some(wire::chat_relay_item::Passed { what: Some(what) }),
        }
    }

    /// The item an item file's message holds.
    pub fn from_wire(item: wire::ChatRelayItem) -> Result<Held, String> {
        let to = match present(present(item.to, "addressee")?.to, "addressee")? {
            ToCase::Everyone(_) => To::Everyone,
            ToCase::Device(bytes) => To::Device(device(bytes, "addressee")?),
        };
        let what = match present(present(item.what, "content")?.what, "content")? {
            What::ToChat(bytes) => ChatPassed::ToChat(bytes.into()),
            What::Welcome(bytes) => ChatPassed::Welcome(bytes.into()),
            What::History(bytes) => ChatPassed::History(bytes.into()),
        };
        let from = item.from.map(|bytes| device(bytes, "poster")).transpose()?;
        Ok(Held { order: item.order, at: item.at, from, to, what })
    }
}

impl Follower {
    /// `device`'s entry in its hot file, following as this says.
    pub fn to_wire(self, device: &ChatDevice) -> wire::chat_relay_hot::Follower {
        let Follower { taken, until, again_from, behind } = self;
        wire::chat_relay_hot::Follower { device: device.to_vec(), taken, until, again_from, behind }
    }

    /// The device a hot file's entry is of, and how far it got.
    pub fn from_wire(follower: wire::chat_relay_hot::Follower) -> Result<(ChatDevice, Follower), String> {
        let wire::chat_relay_hot::Follower { device: key, taken, until, again_from, behind } = follower;
        Ok((device(key, "follower")?, Follower { taken, until, again_from, behind }))
    }
}
