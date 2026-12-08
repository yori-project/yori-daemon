//! Who is in a chat, and who relays it, as others see them.

use crate::binding::{BINDING_LEN, Binding, BindingError, KeyUse};
use yori_net::PublicKey;

/// The bytes of a [`Device`] or a [`RelayIdentity`] outside MLS.
pub const IDENTITY_LEN: usize = BINDING_LEN;

/// A device in a chat: its device key and the chat key that key signed.
/// Always checked: there is no `Device` whose binding doesn't hold.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Device(Binding);

impl Device {
    pub(crate) fn bound(binding: Binding) -> Device {
        Device(binding)
    }

    /// The device key: who this is, as everywhere else.
    pub fn device(&self) -> &PublicKey {
        &self.0.device
    }

    pub fn chat_key(&self) -> &PublicKey {
        &self.0.key
    }

    /// Device key, chat key, signature.
    pub fn to_bytes(&self) -> [u8; IDENTITY_LEN] {
        self.0.to_bytes()
    }

    /// What [`Device::to_bytes`] gave, if the device key signed the chat
    /// key.
    pub fn from_bytes(bytes: &[u8]) -> Result<Device, BindingError> {
        Binding::from_bytes(bytes, KeyUse::Chat).map(Device)
    }

    pub(crate) fn binding(&self) -> &Binding {
        &self.0
    }
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Device({})", self.0.device.fingerprint().short())
    }
}

/// Who relays a chat: a device key and the relay key that key signed.
/// Always checked, as a [`Device`] is.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RelayIdentity(Binding);

impl RelayIdentity {
    pub(crate) fn bound(binding: Binding) -> RelayIdentity {
        RelayIdentity(binding)
    }

    /// The device key of the machine that relays.
    pub fn device(&self) -> &PublicKey {
        &self.0.device
    }

    pub fn relay_key(&self) -> &PublicKey {
        &self.0.key
    }

    /// Device key, relay key, signature.
    pub fn to_bytes(&self) -> [u8; IDENTITY_LEN] {
        self.0.to_bytes()
    }

    /// What [`RelayIdentity::to_bytes`] gave, if the device key signed
    /// the relay key.
    pub fn from_bytes(bytes: &[u8]) -> Result<RelayIdentity, BindingError> {
        Binding::from_bytes(bytes, KeyUse::Relay).map(RelayIdentity)
    }

    pub(crate) fn binding(&self) -> &Binding {
        &self.0
    }
}

impl std::fmt::Debug for RelayIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RelayIdentity({})", self.0.device.fingerprint().short())
    }
}
