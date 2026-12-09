//! A chat's hot file and a generation of its cold file as their files'
//! messages, each checked as it is read back. The relay's state and the
//! relay identity stay the bytes they were: the identity is a binding
//! that was signed, never encoded again.

use super::{ColdFile, HotFile};
use crate::chat_relay::file_values::{device, present};
use crate::chat_relay::held::Follower;
use crate::chat_relay::session_chat::Cold;
use crate::chat_relay::session_chat::reads::Reads;
use crate::chat_relay::session_chat::recent::Recent;
use crate::chat_relay::session_chat::unfollowable::Unfollowable;
use crate::wire::yori::files::m1 as wire;
use bytes::Bytes;
use std::borrow::Cow;
use std::collections::BTreeMap;
use yori_proto::ChatDevice;

impl HotFile {
    pub fn to_wire(&self) -> wire::ChatRelayHot {
        wire::ChatRelayHot {
            required: Vec::new(),
            id: self.id.clone(),
            generation: self.generation,
            next_order: self.next_order,
            followers: self.followers.iter().map(|(device, follower)| follower.to_wire(device)).collect(),
            recent: self.recent.to_wire(),
            reads: Some(self.reads.to_wire()),
        }
    }

    pub fn from_wire(hot: wire::ChatRelayHot) -> Result<HotFile, String> {
        Ok(HotFile {
            id: hot.id,
            generation: hot.generation,
            next_order: hot.next_order,
            followers: hot.followers.into_iter().map(Follower::from_wire).collect::<Result<_, String>>()?,
            recent: Recent::from_wire(hot.recent)?,
            reads: Reads::from_wire(present(hot.reads, "reads")?)?,
        })
    }
}

impl ColdFile<'_> {
    pub fn to_wire(&self) -> wire::ChatRelayCold {
        let cold = &*self.cold;
        let key_packages = cold.key_packages.iter().map(|(device, packages)| wire::chat_relay_cold::KeyPackages {
            device: device.to_vec(),
            packages: packages.iter().map(|package| package.to_vec()).collect(),
        });
        wire::ChatRelayCold {
            required: Vec::new(),
            id: self.id.clone(),
            relay_identity: self.relay_identity.clone(),
            relay_state: cold.relay_state.clone(),
            key_packages: key_packages.collect(),
            fetched: fetched_to_wire(&cold.fetched),
            asked: cold.asked.iter().map(|device| device.to_vec()).collect(),
            unfollowable: Some(cold.unfollowable.to_wire()),
        }
    }

    pub fn from_wire(cold: wire::ChatRelayCold) -> Result<ColdFile<'static>, String> {
        let key_packages = |given: wire::chat_relay_cold::KeyPackages| {
            Ok((device(given.device, "key packages' device")?, given.packages.into_iter().map(Bytes::from).collect()))
        };
        let asked = cold.asked.into_iter().map(|key| device(key, "device asked out"));
        let unfollowable = present(cold.unfollowable, "devices that can't follow it")?;
        let kept = Cold {
            relay_state: cold.relay_state,
            key_packages: cold.key_packages.into_iter().map(key_packages).collect::<Result<_, String>>()?,
            fetched: fetched_from_wire(cold.fetched)?,
            asked: asked.collect::<Result<_, String>>()?,
            unfollowable: Unfollowable::from_wire(unfollowable)?,
        };
        Ok(ColdFile { id: cold.id, relay_identity: cold.relay_identity, cold: Cow::Owned(kept) })
    }
}

/// The key package each asker took of each device, by asker.
fn fetched_to_wire(fetched: &BTreeMap<(ChatDevice, ChatDevice), Bytes>) -> Vec<wire::chat_relay_cold::Fetched> {
    let mut by_asker: BTreeMap<&ChatDevice, Vec<wire::chat_relay_cold::fetched::Of>> = BTreeMap::new();
    for ((asker, device), package) in fetched {
        let took = wire::chat_relay_cold::fetched::Of { device: device.to_vec(), package: package.to_vec() };
        by_asker.entry(asker).or_default().push(took);
    }
    by_asker.into_iter().map(|(asker, took)| wire::chat_relay_cold::Fetched { asker: asker.to_vec(), took }).collect()
}

fn fetched_from_wire(
    fetched: Vec<wire::chat_relay_cold::Fetched>,
) -> Result<BTreeMap<(ChatDevice, ChatDevice), Bytes>, String> {
    let mut all = BTreeMap::new();
    for by in fetched {
        let asker = device(by.asker, "asker")?;
        for took in by.took {
            all.insert((asker, device(took.device, "device asked of")?), Bytes::from(took.package));
        }
    }
    Ok(all)
}
