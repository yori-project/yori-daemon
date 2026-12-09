//! Device keys: one Ed25519 key pair per Yori
//! home, the machine's identity. The private key lives in
//! `YORI_HOME/device.key` (PKCS#8 in PEM, 0600), made by the daemon on its
//! first start and never written over unasked; the public key is what other
//! machines trust, shown as 52 characters of base32 to paste, and as a
//! fingerprint to compare.

use crate::fs;
use anyhow::{Context as _, Result, bail};
use ed25519_dalek::pkcs8::spki::der::pem::LineEnding;
use ed25519_dalek::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use ed25519_dalek::{Signer as _, SigningKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};
use yori_proto::Fingerprint;
use yori_relay_protocol::key::Key;
use zeroize::Zeroizing;

mod relay_protocol;

/// The private key's file in a home.
pub const KEY_FILE: &str = "device.key";

/// The most of `device.key` read: a PEM key is about 120 bytes.
pub const MAX_KEY_FILE: u64 = 16 << 10;

/// The bytes of an Ed25519 signature.
pub const SIGNATURE: usize = yori_relay_protocol::key::SIGNATURE;

/// What a fingerprint hashes before the key, so it is never the hash of
/// anything else.
const FINGERPRINT_LABEL: &[u8] = b"yori device key fingerprint\0";

/// The base32 a key is shown in: RFC 4648's alphabet in lower case, no
/// padding (52 characters for 32 bytes).
fn base32() -> data_encoding::Encoding {
    let mut spec = data_encoding::Specification::new();
    spec.symbols.push_str("abcdefghijklmnopqrstuvwxyz234567");
    // Upper case reads too; what is printed is lower case.
    spec.translate.from.push_str("ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    spec.translate.to.push_str("abcdefghijklmnopqrstuvwxyz");
    // The spec is fixed and valid, so this can't fail.
    spec.encoding().unwrap_or_else(|_| data_encoding::BASE32_NOPAD.clone())
}

/// The fingerprint of a 32-byte public key: the first 8 bytes of SHA-256
/// over [`FINGERPRINT_LABEL`] and the key.
pub fn fingerprint(key: &[u8; 32]) -> Fingerprint {
    let digest = Sha256::new().chain_update(FINGERPRINT_LABEL).chain_update(key).finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    Fingerprint(first)
}

/// A device's public key: what other machines trust, and what decides who
/// a connection is (D3). Always a valid Ed25519 key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    /// `bytes`, if they are an Ed25519 public key: a point on the curve,
    /// and not a weak one (of small order), which anyone could sign for.
    pub fn from_bytes(bytes: [u8; 32]) -> Result<PublicKey> {
        Key::from_bytes(bytes).map(PublicKey::from)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn fingerprint(&self) -> Fingerprint {
        fingerprint(&self.0)
    }

    /// Whether `signature` is this key's over `message`: what a relay
    /// checks a key proof with. Strict: no signature that
    /// another key or message could share.
    pub fn signed(&self, message: &[u8], signature: &[u8; SIGNATURE]) -> bool {
        Key::from(*self).signed(message, signature)
    }

    /// A key as `yori key` prints it (52 characters of base32), in either
    /// case, with any spaces around it.
    pub fn parse(text: &str) -> Result<PublicKey> {
        let text = text.trim();
        let bytes = base32()
            .decode(text.as_bytes())
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .context("a device key is 52 letters and digits (`yori key` prints it)")?;
        PublicKey::from_bytes(bytes)
    }
}

impl std::fmt::Display for PublicKey {
    /// 52 characters of lower-case base32.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&base32().encode(&self.0))
    }
}

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", self.fingerprint().short())
    }
}

impl Serialize for PublicKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for PublicKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<PublicKey, D::Error> {
        let text = String::deserialize(d)?;
        PublicKey::parse(&text).map_err(|e| serde::de::Error::custom(format!("{e:#}")))
    }
}

/// This home's private key. Its `Debug` prints only its public half's
/// fingerprint, and it is never formatted otherwise.
#[derive(Clone)]
pub struct DeviceKey {
    signing: SigningKey,
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceKey([secret], public {})", self.public().fingerprint().short())
    }
}

impl DeviceKey {
    /// A new key, from the OS's random numbers.
    pub fn generate() -> Result<DeviceKey> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("the OS gave no random numbers for a key: {e}"))?;
        let signing = SigningKey::from_bytes(&secret);
        secret.fill(0);
        Ok(DeviceKey { signing })
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(self.signing.verifying_key().to_bytes())
    }

    /// This key's signature over `message`. The caller makes `message`
    /// one that nothing else signs: it starts with a label of its own.
    pub fn sign(&self, message: &[u8]) -> [u8; SIGNATURE] {
        self.signing.sign(message).to_bytes()
    }

    /// A secret of `label`'s own, made from this key alone (HMAC-SHA256
    /// under the key's secret half): the same for the same key and label
    /// every time, and telling nothing of the key or of another label's.
    /// Wiped from memory when dropped.
    pub(crate) fn derive(&self, label: &[u8]) -> Zeroizing<[u8; 32]> {
        let secret = Zeroizing::new(self.signing.to_bytes());
        let tag = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_ref()), label);
        Zeroizing::new(tag.as_ref().try_into().expect("HMAC-SHA256 is 32 bytes"))
    }

    /// As `device.key` holds it: PKCS#8 in PEM, wiped from memory when
    /// dropped.
    fn to_pem(&self) -> Result<Zeroizing<String>> {
        self.signing.to_pkcs8_pem(LineEnding::LF).map_err(|_| anyhow::anyhow!("encoding the key failed"))
    }

    /// As PKCS#8 DER, for TLS to sign with, wiped from
    /// memory when dropped.
    pub(crate) fn pkcs8_der(&self) -> Result<Zeroizing<Vec<u8>>, rustls::Error> {
        match self.signing.to_pkcs8_der() {
            Ok(doc) => Ok(Zeroizing::new(doc.as_bytes().to_vec())),
            Err(_) => Err(rustls::Error::General("encoding the key failed".into())),
        }
    }

    /// A key from `device.key`'s text. The error never says anything of
    /// what the text held.
    fn from_pem(text: &str) -> Result<DeviceKey> {
        match SigningKey::from_pkcs8_pem(text) {
            Ok(signing) => Ok(DeviceKey { signing }),
            Err(_) => bail!("it isn't an Ed25519 private key in PKCS#8 PEM"),
        }
    }
}

/// `device.key` in `home`.
pub fn key_file(home: &Path) -> PathBuf {
    home.join(KEY_FILE)
}

/// What [`load_or_make`] found.
#[derive(Debug)]
pub enum KeyFile {
    /// There was no key: this one was made, and written.
    Made(DeviceKey),
    /// The key that was there.
    Read(DeviceKey),
    /// There is one but it can't be used, and why. It is left as it is,
    /// never replaced unasked.
    Unreadable(String),
}

/// The home's key: read, or made if there is none. `Err` only when one had
/// to be made and couldn't be written.
pub fn load_or_make(home: &Path) -> Result<KeyFile> {
    let path = key_file(home);
    // Read; if there is none, make one; if one appeared meanwhile, read
    // that. Never more: a name that is taken but reads as missing (it
    // can't be, once symlinks aren't followed) is said, never looped on.
    for _ in 0..2 {
        match fs::read_capped(&path, MAX_KEY_FILE) {
            fs::Read::Bytes(bytes) => {
                // The bytes held the key: wiped when they go.
                let bytes = Zeroizing::new(bytes);
                let read = std::str::from_utf8(&bytes)
                    .map_err(|_| anyhow::anyhow!("it isn't text"))
                    .and_then(DeviceKey::from_pem);
                return Ok(match read {
                    Ok(key) => KeyFile::Read(key),
                    Err(e) => KeyFile::Unreadable(format!("{e:#}")),
                });
            }
            fs::Read::Unreadable(why) => return Ok(KeyFile::Unreadable(why)),
            fs::Read::Missing => {
                let key = DeviceKey::generate()?;
                if fs::write_new(&path, key.to_pem()?.as_bytes())? {
                    return Ok(KeyFile::Made(key));
                }
            }
        }
    }
    Ok(KeyFile::Unreadable(format!("{KEY_FILE} exists but can't be read")))
}

/// The home's key, if it has one that can be read: what a client dials
/// with. Never makes one (the daemon does, on its first
/// start), and the error never says anything of what the file held.
pub fn load(home: &Path) -> Result<DeviceKey> {
    match fs::read_capped(&key_file(home), MAX_KEY_FILE) {
        fs::Read::Bytes(bytes) => {
            let bytes = Zeroizing::new(bytes);
            let text = std::str::from_utf8(&bytes).map_err(|_| anyhow::anyhow!("{KEY_FILE} isn't text"))?;
            DeviceKey::from_pem(text).with_context(|| format!("{KEY_FILE} can't be used"))
        }
        fs::Read::Missing => bail!("this home has no {KEY_FILE} yet (its daemon makes it when it first starts)"),
        fs::Read::Unreadable(why) => bail!("{KEY_FILE} can't be read: {why}"),
    }
}

/// A new key in place of whatever `device.key` holds (`yori key --new`),
/// written atomically.
pub fn make_new(home: &Path) -> Result<DeviceKey> {
    let key = DeviceKey::generate()?;
    fs::write_private(&key_file(home), key.to_pem()?.as_bytes())?;
    Ok(key)
}

#[cfg(test)]
pub(crate) mod as_is;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests::{Scratch, mode};

    #[test]
    fn a_fingerprint_is_fixed_by_the_key() {
        // Fixed vectors: a change to how fingerprints are made shows here.
        assert_eq!(fingerprint(&[0; 32]).hex(), FINGERPRINT_ZERO);
        assert_eq!(fingerprint(&[0xff; 32]).hex(), FINGERPRINT_ONES);
        assert_ne!(fingerprint(&[0; 32]), fingerprint(&[1; 32]));
    }

    #[test]
    fn a_derived_secret_is_the_key_s_and_the_label_s_alone() {
        let (key, other) = (DeviceKey::generate().unwrap(), DeviceKey::generate().unwrap());
        let again = DeviceKey::from_pem(&key.to_pem().unwrap()).unwrap();
        assert_eq!(*key.derive(b"one"), *again.derive(b"one"), "the same key read back derives the same");
        assert_ne!(*key.derive(b"one"), *key.derive(b"two"));
        assert_ne!(*key.derive(b"one"), *other.derive(b"one"));
    }

    #[test]
    fn release_agrees_with_legacy_on_the_fingerprint_label() {
        assert_eq!(FINGERPRINT_LABEL, crate::legacy::key::FINGERPRINT_LABEL, "0.1.1 fingerprints otherwise");
    }

    const FINGERPRINT_ZERO: &str = "4a549dae93c26187";
    const FINGERPRINT_ONES: &str = "53beb90bdcd4ed20";

    #[test]
    fn a_key_prints_as_52_characters_of_base32_and_reads_back() {
        let key = DeviceKey::generate().unwrap().public();
        let text = key.to_string();
        assert_eq!(text.len(), 52, "{text}");
        assert!(text.chars().all(|c| c.is_ascii_lowercase() || ('2'..='7').contains(&c)), "{text}");
        assert_eq!(PublicKey::parse(&text).unwrap(), key);
        assert_eq!(PublicKey::parse(&format!("  {}\n", text.to_uppercase())).unwrap(), key);
        assert!(PublicKey::parse(&text[..51]).is_err());
        assert!(PublicKey::parse("").is_err());
        assert!(PublicKey::parse(&format!("{text}a")).is_err());
        // Its fingerprint is stable, and its Debug shows only that.
        assert_eq!(PublicKey::parse(&text).unwrap().fingerprint(), key.fingerprint());
        assert_eq!(format!("{key:?}"), format!("PublicKey({})", key.fingerprint().short()));
    }

    #[test]
    fn only_an_ed25519_point_is_a_public_key() {
        // y = 2 is not on the curve.
        let mut bytes = [0u8; 32];
        bytes[0] = 2;
        assert!(PublicKey::from_bytes(bytes).is_err());
        // The identity and other points of small order are weak.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        assert!(PublicKey::from_bytes(identity).is_err());
        assert!(PublicKey::from_bytes([0; 32]).is_err());
        assert!(PublicKey::from_bytes(DeviceKey::generate().unwrap().public().0).is_ok());
    }

    #[test]
    fn a_key_is_made_once_privately_read_back_and_never_written_over() {
        let home = Scratch::new("key");
        let KeyFile::Made(made) = load_or_make(&home.0).unwrap() else { panic!("expected a new key") };
        let path = key_file(&home.0);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(home.names(), [KEY_FILE], "no temp file left");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("-----BEGIN PRIVATE KEY-----\n"), "PKCS#8 PEM");
        let KeyFile::Read(read) = load_or_make(&home.0).unwrap() else { panic!("expected the same key") };
        assert_eq!(read.public(), made.public());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "never written again");
    }

    #[test]
    fn a_damaged_key_is_left_as_it_is_and_says_why_without_its_bytes() {
        let home = Scratch::new("damaged");
        let path = key_file(&home.0);
        let secret = "-----BEGIN PRIVATE KEY-----\nc2VjcmV0LWJ5dGVzLWhlcmU=\n-----END PRIVATE KEY-----\n";
        std::fs::write(&path, secret).unwrap();
        let KeyFile::Unreadable(why) = load_or_make(&home.0).unwrap() else { panic!("expected it unreadable") };
        assert!(why.contains("isn't an Ed25519 private key"), "{why}");
        assert!(!why.contains("c2VjcmV0") && !why.contains("secret-bytes"), "{why}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), secret, "left for the owner");
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(matches!(load_or_make(&home.0).unwrap(), KeyFile::Unreadable(why) if why.contains("isn't text")));
        // `yori key --new` replaces it.
        let new = make_new(&home.0).unwrap();
        assert!(matches!(load_or_make(&home.0).unwrap(), KeyFile::Read(k) if k.public() == new.public()));
        assert_eq!(mode(&path), 0o600);
        assert_eq!(home.names(), [KEY_FILE]);
    }

    #[test]
    fn a_key_file_that_is_a_fifo_or_a_symlink_is_left_and_never_waited_or_looped_on() {
        for (what, odd) in crate::fs::tests::odd_files(&Scratch::new("oddkeys").0, "k") {
            let home = Scratch::new("oddkey");
            std::fs::rename(&odd, key_file(&home.0)).unwrap();
            let started = std::time::Instant::now();
            let found = load_or_make(&home.0).unwrap();
            assert!(matches!(found, KeyFile::Unreadable(_)), "{what}: {found:?}");
            assert!(started.elapsed() < std::time::Duration::from_secs(1), "{what}");
            assert!(std::fs::symlink_metadata(key_file(&home.0)).is_ok(), "{what} left where it was");
        }
    }

    #[test]
    fn a_signature_is_good_only_for_its_key_and_its_message() {
        let key = DeviceKey::generate().unwrap();
        let signature = key.sign(b"a label\0and what it covers");
        assert!(key.public().signed(b"a label\0and what it covers", &signature));
        assert!(!key.public().signed(b"a label\0and something else", &signature));
        assert!(!DeviceKey::generate().unwrap().public().signed(b"a label\0and what it covers", &signature));
        let mut changed = signature;
        changed[0] ^= 1;
        assert!(!key.public().signed(b"a label\0and what it covers", &changed));
    }

    #[test]
    fn a_device_key_never_prints_its_secret() {
        let key = DeviceKey::generate().unwrap();
        let shown = format!("{key:?} {key:#?}");
        let secret = key.signing.to_bytes();
        let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let pem = key.to_pem().unwrap();
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        assert!(shown.contains("[secret]"), "{shown}");
        for leak in [hex.as_str(), &base32().encode(&secret), &body] {
            assert!(!shown.contains(leak), "{shown}");
        }
    }
}
