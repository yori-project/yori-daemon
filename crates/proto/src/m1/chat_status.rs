//! A session's chat as its machine tells it, each way: open with its
//! public facts, unopened with the `next` to open it by, or waiting, and
//! where the asking device stands. Every device is checked to be a whole
//! key where it arrives.

use super::checked::{array_of, required};
use super::people::{role_of, wire_role};
use crate::chat_id::{NEXT_LEN, Next};
use crate::wire::yori::client::m1 as wire;
use crate::{ChatDevice, ChatInfo, ChatNow, ChatStanding, ChatStatus, HeldBack, WhyWaits};
use anyhow::{Result, bail};
use bytes::Bytes;
use wire::chat_info::standing::Standing;
use wire::chat_status::Chat;

/// The bytes of a device's key.
const DEVICE_LEN: usize = 32;

/// A device, by its whole key.
pub(super) fn device_of(bytes: Vec<u8>) -> Result<ChatDevice> {
    array_of::<DEVICE_LEN>("a device", bytes)
}

/// A chat's status: a case this build doesn't know (a later release's)
/// refuses it.
pub(super) fn status_of(status: wire::ChatStatus) -> Result<ChatStatus> {
    let chat = match required("the session's chat", status.chat)? {
        Chat::Open(open) => {
            ChatNow::Open { relay: Bytes::from(open.relay), info: info_of(required("the chat", open.info)?)? }
        }
        Chat::Unopened(none) => ChatNow::None { relay: Bytes::from(none.relay), next: next_of(none.next)? },
        Chat::Waits(waits) => ChatNow::Waits { why: why_waits_of(waits.why)?, waited: waits.waited },
    };
    Ok(ChatStatus { chat })
}

fn next_of(bytes: Vec<u8>) -> Result<Next> {
    array_of::<NEXT_LEN>("the next chat's id", bytes)
}

fn info_of(info: wire::ChatInfo) -> Result<ChatInfo> {
    let devices = |listed: Vec<Vec<u8>>| listed.into_iter().map(device_of).collect::<Result<Vec<_>>>();
    let held_back =
        info.held_back.into_iter().map(|h| Ok(HeldBack { device: device_of(h.device)?, remaining: h.remaining }));
    let roles = info.roles.into_iter().map(|r| Ok((device_of(r.device)?, role_of(r.role)?)));
    Ok(ChatInfo {
        id: Bytes::from(info.id),
        epoch: info.epoch,
        devices: devices(info.devices)?,
        waiting: devices(info.waiting)?,
        held_back: held_back.collect::<Result<_>>()?,
        you: standing_of(required("where this device stands", info.you)?)?,
        roles: roles.collect::<Result<_>>()?,
        unread: info.unread,
    })
}

/// Where a device stands: a case this build doesn't know refuses the
/// status, since what a client asks rests on it.
fn standing_of(standing: wire::chat_info::Standing) -> Result<ChatStanding> {
    Ok(match required("where this device stands", standing.standing)? {
        Standing::Outside(o) => ChatStanding::Outside { key_packages: o.key_packages },
        Standing::Inside(_) => ChatStanding::Inside,
        Standing::Behind(_) => ChatStanding::Behind,
        Standing::Joining(j) => ChatStanding::Joining { epoch: j.epoch },
    })
}

/// Why a chat waits: a number this build doesn't know refuses the
/// message, since a client asks nothing of a chat that waits, and how it
/// words it rests on why.
pub(super) fn why_waits_of(number: i32) -> Result<WhyWaits> {
    match wire::WhyWaits::try_from(number) {
        Ok(wire::WhyWaits::Unreadable) => Ok(WhyWaits::Unreadable),
        Ok(wire::WhyWaits::NewerBuild) => Ok(WhyWaits::NewerBuild),
        Ok(wire::WhyWaits::Roles) => Ok(WhyWaits::Roles),
        Ok(wire::WhyWaits::RelayKeys) => Ok(WhyWaits::RelayKeys),
        Ok(wire::WhyWaits::Unspecified) => bail!("why the chat waits is missing"),
        Err(_) => bail!("a chat waits for reason {number}, which this release doesn't know"),
    }
}

pub(super) fn wire_why_waits(why: WhyWaits) -> wire::WhyWaits {
    match why {
        WhyWaits::Unreadable => wire::WhyWaits::Unreadable,
        WhyWaits::NewerBuild => wire::WhyWaits::NewerBuild,
        WhyWaits::Roles => wire::WhyWaits::Roles,
        WhyWaits::RelayKeys => wire::WhyWaits::RelayKeys,
    }
}

pub(super) fn wire_status(status: &ChatStatus) -> wire::ChatStatus {
    let chat = match &status.chat {
        ChatNow::Open { relay, info } => {
            Chat::Open(wire::chat_status::Open { relay: relay.to_vec(), info: Some(wire_info(info)) })
        }
        ChatNow::None { relay, next } => {
            Chat::Unopened(wire::chat_status::Unopened { relay: relay.to_vec(), next: next.to_vec() })
        }
        ChatNow::Waits { why, waited } => {
            Chat::Waits(wire::chat_status::Waits { why: wire_why_waits(*why).into(), waited: *waited })
        }
    };
    wire::ChatStatus { chat: Some(chat) }
}

fn wire_info(info: &ChatInfo) -> wire::ChatInfo {
    let devices = |listed: &[ChatDevice]| listed.iter().map(|d| d.to_vec()).collect();
    let held_back =
        info.held_back.iter().map(|h| wire::chat_info::HeldBack { device: h.device.to_vec(), remaining: h.remaining });
    let roles = info
        .roles
        .iter()
        .map(|(device, role)| wire::chat_info::DeviceRole { device: device.to_vec(), role: wire_role(*role).into() });
    wire::ChatInfo {
        id: info.id.to_vec(),
        epoch: info.epoch,
        devices: devices(&info.devices),
        waiting: devices(&info.waiting),
        held_back: held_back.collect(),
        you: Some(wire_standing(&info.you)),
        roles: roles.collect(),
        unread: info.unread,
    }
}

fn wire_standing(standing: &ChatStanding) -> wire::chat_info::Standing {
    let nothing = wire::Nothing {};
    let standing = match standing {
        ChatStanding::Outside { key_packages } => {
            Standing::Outside(wire::chat_info::Outside { key_packages: *key_packages })
        }
        ChatStanding::Inside => Standing::Inside(nothing),
        ChatStanding::Behind => Standing::Behind(nothing),
        ChatStanding::Joining { epoch } => Standing::Joining(wire::chat_info::Joining { epoch: *epoch }),
    };
    wire::chat_info::Standing { standing: Some(standing) }
}
