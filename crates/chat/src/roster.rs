//! Who is in a chat, read from the MLS library's list of members.

use crate::binding::{Binding, KeyUse};
use crate::device::Device;
use crate::error::{Error, Refusal};
use mls_rs::group::Roster;
use mls_rs::identity::SigningIdentity;
use yori_net::PublicKey;

/// The device an MLS identity is, if its binding holds.
pub(crate) fn device_of(identity: &SigningIdentity) -> Result<Device, Error> {
    let binding = Binding::from_signing_identity(identity, KeyUse::Chat).map_err(Refusal::UnboundKey)?;
    Ok(Device::bound(binding))
}

pub(crate) fn devices(roster: &Roster<'_>) -> Result<Vec<Device>, Error> {
    roster.member_identities_iter().map(device_of).collect()
}

/// The device at a leaf of the tree.
pub(crate) fn device_at(roster: &Roster<'_>, index: u32) -> Result<Device, Error> {
    let member = roster.member_with_index(index).map_err(|_| Error::NotInChat)?;
    device_of(&member.signing_identity)
}

/// The leaf of the device with this device key.
pub(crate) fn index_of(roster: &Roster<'_>, device: &PublicKey) -> Result<u32, Error> {
    for member in roster.members_iter() {
        if device_of(&member.signing_identity)?.device() == device {
            return Ok(member.index);
        }
    }
    Err(Error::NotInChat)
}
