//! The binding: a device key's signature over a chat key or
//! a relay key, which makes that key trusted exactly as its device is.
//! In MLS it travels as a basic credential: the device key, then the
//! signature.

use crate::wire::Reader;
use mls_rs::crypto::SignaturePublicKey;
use mls_rs::error::IntoAnyError;
use mls_rs::identity::SigningIdentity;
use mls_rs::identity::basic::BasicCredential;
use yori_net::key::SIGNATURE;
use yori_net::{DeviceKey, PublicKey};

/// What a bound key may sign. The device key signs the use with the key,
/// so a relay key is never taken for a member's chat key, nor a chat key
/// for a relay's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum KeyUse {
    Chat,
    Relay,
}

impl KeyUse {
    /// What the device key signs before the key itself.
    fn label(self) -> &'static [u8] {
        match self {
            KeyUse::Chat => b"yori chat key binding v1\0",
            KeyUse::Relay => b"yori relay key binding v1\0",
        }
    }
}

const KEY_LEN: usize = 32;

/// A key with its device and the device's signature, as they travel
/// outside MLS: device key, bound key, signature.
pub(crate) const BINDING_LEN: usize = KEY_LEN + KEY_LEN + SIGNATURE;

/// A key bound to a device for one use. Always checked: there is no
/// `Binding` whose signature doesn't hold.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Binding {
    pub(crate) device: PublicKey,
    pub(crate) key: PublicKey,
    signature: [u8; SIGNATURE],
}

impl Binding {
    pub(crate) fn sign(device: &DeviceKey, key: PublicKey, key_use: KeyUse) -> Binding {
        let signature = device.sign(&signed_bytes(&key, key_use));
        Binding { device: device.public(), key, signature }
    }

    fn checked(
        device: [u8; KEY_LEN],
        key: [u8; KEY_LEN],
        signature: [u8; SIGNATURE],
        key_use: KeyUse,
    ) -> Result<Binding, BindingError> {
        let device = PublicKey::from_bytes(device).map_err(|_| BindingError::NotAKey)?;
        let key = PublicKey::from_bytes(key).map_err(|_| BindingError::NotAKey)?;
        if !device.signed(&signed_bytes(&key, key_use), &signature) {
            return Err(BindingError::NotSigned);
        }
        Ok(Binding { device, key, signature })
    }

    pub(crate) fn to_bytes(self) -> [u8; BINDING_LEN] {
        let mut bytes = [0u8; BINDING_LEN];
        bytes[..KEY_LEN].copy_from_slice(self.device.as_bytes());
        bytes[KEY_LEN..2 * KEY_LEN].copy_from_slice(self.key.as_bytes());
        bytes[2 * KEY_LEN..].copy_from_slice(&self.signature);
        bytes
    }

    pub(crate) fn from_bytes(bytes: &[u8], key_use: KeyUse) -> Result<Binding, BindingError> {
        let mut reader = Reader::new(bytes);
        let (Some(device), Some(key), Some(signature), true) =
            (reader.array(), reader.array(), reader.array(), reader.is_empty())
        else {
            return Err(BindingError::Malformed);
        };
        Binding::checked(device, key, signature, key_use)
    }

    /// As MLS carries it: a basic credential of the device key and its
    /// signature, beside the bound key.
    pub(crate) fn signing_identity(&self) -> SigningIdentity {
        let mut identifier = self.device.as_bytes().to_vec();
        identifier.extend_from_slice(&self.signature);
        let credential = BasicCredential::new(identifier).into_credential();
        SigningIdentity::new(credential, SignaturePublicKey::from(self.key.as_bytes().to_vec()))
    }

    /// The binding an MLS identity carries, if it holds for `key_use`.
    pub(crate) fn from_signing_identity(identity: &SigningIdentity, key_use: KeyUse) -> Result<Binding, BindingError> {
        let mut identifier = Reader::new(identifier_of(identity)?);
        let (Some(device), Some(signature), true) = (identifier.array(), identifier.array(), identifier.is_empty())
        else {
            return Err(BindingError::Malformed);
        };
        let key = identity.signature_key.as_bytes().try_into().map_err(|_| BindingError::NotAKey)?;
        Binding::checked(device, key, signature, key_use)
    }
}

/// The device key an MLS identity names, whether or not its signature
/// holds: what tells two leaves of one device from two devices.
pub(crate) fn named_device(identity: &SigningIdentity) -> Result<[u8; KEY_LEN], BindingError> {
    Reader::new(identifier_of(identity)?).array().ok_or(BindingError::Malformed)
}

fn identifier_of(identity: &SigningIdentity) -> Result<&[u8], BindingError> {
    let basic = identity.credential.as_basic().ok_or(BindingError::NotBasic)?;
    Ok(basic.identifier())
}

fn signed_bytes(key: &PublicKey, key_use: KeyUse) -> Vec<u8> {
    [key_use.label(), key.as_bytes()].concat()
}

/// Why a key isn't taken as a device's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    /// The credential isn't a basic credential.
    NotBasic,
    /// The credential isn't a device key and a signature.
    Malformed,
    /// The device key or the bound key isn't an Ed25519 public key.
    NotAKey,
    /// The device key did not sign this key for this use.
    NotSigned,
}

impl std::fmt::Display for BindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            BindingError::NotBasic => "the credential isn't a device key's",
            BindingError::Malformed => "the credential isn't a device key and its signature",
            BindingError::NotAKey => "the credential holds no Ed25519 public key",
            BindingError::NotSigned => "the device key did not sign this key",
        })
    }
}

impl std::error::Error for BindingError {}

impl IntoAnyError for BindingError {
    /// Handed to the library as itself, so `error::known` finds it again.
    fn into_dyn_error(self) -> Result<Box<dyn std::error::Error + Send + Sync>, Self> {
        Ok(Box::new(self))
    }
}
