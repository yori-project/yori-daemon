//! The signing keys of chat: a
//! home's **chat key**, which signs its MLS messages and its chat
//! messages, and a relay's **relay key**, which signs only its requests
//! to remove a device. Both are Ed25519 and both are signed once by the
//! device key of their home, which stays for TLS and pairing alone.

use crate::binding::{Binding, KeyUse};
use crate::device::{Device, RelayIdentity};
use crate::error::{Error, Failure};
use ed25519_dalek::{Signer as _, SigningKey};
use mls_rs::crypto::SignatureSecretKey;
use yori_net::key::SIGNATURE;
use yori_net::{DeviceKey, PublicKey, Secret};

/// The bytes a key is made from.
pub const SECRET_LEN: usize = 32;

/// A home's chat key. Its `Debug` prints only its public half's
/// fingerprint.
pub struct ChatKey(Keypair);

impl ChatKey {
    /// A new key, from the OS's random numbers.
    pub fn generate() -> Result<ChatKey, Error> {
        Keypair::generate().map(ChatKey)
    }

    /// The key [`ChatKey::secret`] gave.
    pub fn from_secret(secret: &Secret<[u8; SECRET_LEN]>) -> Result<ChatKey, Error> {
        Keypair::from_secret(secret.expose()).map(ChatKey)
    }

    /// What to keep of the key, to have it again. Never print it.
    pub fn secret(&self) -> Secret<[u8; SECRET_LEN]> {
        self.0.secret()
    }

    pub fn public(&self) -> PublicKey {
        self.0.public
    }

    /// This key as `device`'s: the device key signs it, once.
    pub fn bind(&self, device: &DeviceKey) -> Device {
        Device::bound(Binding::sign(device, self.0.public, KeyUse::Chat))
    }

    pub(crate) fn keypair(&self) -> &Keypair {
        &self.0
    }
}

impl std::fmt::Debug for ChatKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ChatKey([secret], public {})", self.0.public.fingerprint().short())
    }
}

/// A relay's key: it signs the relay's requests to remove a device, and
/// opens nothing. Its `Debug` prints only its public half's fingerprint.
pub struct RelayKey(Keypair);

impl RelayKey {
    /// A new key, from the OS's random numbers.
    pub fn generate() -> Result<RelayKey, Error> {
        Keypair::generate().map(RelayKey)
    }

    /// The key [`RelayKey::secret`] gave.
    pub fn from_secret(secret: &Secret<[u8; SECRET_LEN]>) -> Result<RelayKey, Error> {
        Keypair::from_secret(secret.expose()).map(RelayKey)
    }

    /// What to keep of the key, to have it again. Never print it.
    pub fn secret(&self) -> Secret<[u8; SECRET_LEN]> {
        self.0.secret()
    }

    pub fn public(&self) -> PublicKey {
        self.0.public
    }

    /// This key as `device`'s: the device key signs it, once.
    pub fn bind(&self, device: &DeviceKey) -> RelayIdentity {
        RelayIdentity::bound(Binding::sign(device, self.0.public, KeyUse::Relay))
    }

    pub(crate) fn keypair(&self) -> &Keypair {
        &self.0
    }
}

impl std::fmt::Debug for RelayKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RelayKey([secret], public {})", self.0.public.fingerprint().short())
    }
}

/// An Ed25519 key pair, whichever use it is for.
pub(crate) struct Keypair {
    signing: SigningKey,
    public: PublicKey,
}

impl Keypair {
    fn generate() -> Result<Keypair, Error> {
        let mut secret = [0u8; SECRET_LEN];
        getrandom::fill(&mut secret).map_err(|_| Error::Failed(Failure::NoRandom))?;
        let keypair = Keypair::from_secret(&secret);
        secret.fill(0);
        keypair
    }

    fn from_secret(secret: &[u8; SECRET_LEN]) -> Result<Keypair, Error> {
        let signing = SigningKey::from_bytes(secret);
        let public = PublicKey::from_bytes(signing.verifying_key().to_bytes())
            .map_err(|_| Error::Failed(Failure::UnusableKey))?;
        Ok(Keypair { signing, public })
    }

    fn secret(&self) -> Secret<[u8; SECRET_LEN]> {
        Secret::new(self.signing.to_bytes())
    }

    pub(crate) fn sign(&self, message: &[u8]) -> [u8; SIGNATURE] {
        self.signing.sign(message).to_bytes()
    }

    /// The key as the MLS library's Ed25519 takes it: the secret, then
    /// the public key. Wiped when dropped.
    pub(crate) fn mls_secret(&self) -> SignatureSecretKey {
        SignatureSecretKey::from(self.signing.to_keypair_bytes().to_vec())
    }
}
