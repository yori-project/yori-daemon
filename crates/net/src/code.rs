//! Key codes: the words someone types to join with an
//! invite, `otter-lamp-49-river`.
//!
//! A key code is three words from a list of 1024 written for Yori
//! (`crates/net/words.txt`: short, common, distinct English words, none a
//! prefix of another, no two that sound alike) and two digits, in the form
//! word-word-NN-word: 3 × 10 bits and 100 numbers, about 36.6 bits. It is
//! typed in any case, with `-` or spaces between its parts.
//!
//! The daemon keeps a **verifier** of it ([`KeyCode::verifier`]): a hash
//! of the code with a random salt of the invite's own ([`Salt`]), so no
//! table of all codes' hashes, worked out once, reads every invite's. A
//! joiner never sends the code itself: it proves it knows it inside TLS
//! ([`proof`]), bound to that TLS session by a value exported from it, so a
//! proof can't be replayed on another connection.
//!
//! **The proof can be tested offline.** A joiner doesn't know the inviting
//! machine's key, so whoever answers its dial holds the exported value and
//! the salt, and can try every code (about 36.6 bits) against one proof in
//! minutes. A code is treated as revealed to whoever the joiner reaches:
//! what keeps someone who learned it out is the six digits both people
//! compare, and an invite is short-lived and lets one join in. The verifier is as
//! sensitive as the code itself: anyone holding it can make a proof, so it
//! lives only in the 0600 `trust.json`, and only while its invite is live.
//!
//! On the LAN a joiner looks the inviting machine up by a 16-bit
//! [`KeyCode::tag`] of the code, and it names that tag when it dials,
//! so the machine can answer with that invite's salt.
//!
//! A key code is a secret: its `Debug` and `Display` print `[secret]`, and
//! no error here says anything of what it held.

use crate::secret::Secret;
use anyhow::{Result, bail};
use sha2::{Digest as _, Sha256};
use std::sync::OnceLock;
use zeroize::Zeroizing;

/// The word list, one word a line.
const WORDS: &str = include_str!("../words.txt");

/// How many words the list has: each word is 10 bits.
pub const WORD_COUNT: usize = 1024;

/// What the stored hash hashes before the code.
const HASH_LABEL: &[u8] = b"yori key code\0";
/// What the LAN tag hashes before the code.
const TAG_LABEL: &[u8] = b"yori key code tag\0";
/// What a joiner's proof hashes before the TLS session's value and the
/// code's hash.
const PROOF_LABEL: &[u8] = b"yori key code proof\0";

/// The label the TLS session's value is exported under, for a proof
/// (RFC 5705; the TLS 1.3 exporter).
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-yori-join";

/// The words, in the list's (alphabetical) order.
pub fn words() -> &'static [&'static str] {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| WORDS.lines().map(str::trim).filter(|w| !w.is_empty()).collect())
}

/// The index of `word` in the list, if it is one.
fn index_of(word: &str) -> Option<usize> {
    words().binary_search(&word).ok()
}

/// A key code, as it is typed: `otter-lamp-49-river`, in lower case with
/// `-` between its parts.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyCode(Secret<String>);

impl std::fmt::Debug for KeyCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyCode([secret])")
    }
}

impl std::fmt::Display for KeyCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

impl KeyCode {
    /// A new code from the OS's random numbers: each word and the number
    /// chosen uniformly.
    pub fn generate() -> Result<KeyCode> {
        let mut parts = Vec::with_capacity(4);
        for i in 0..3 {
            let mut b = [0u8; 2];
            getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("the OS gave no random numbers: {e}"))?;
            // 1024 words: the low 10 bits are uniform.
            parts.push(words()[usize::from(u16::from_le_bytes(b)) % WORD_COUNT].to_string());
            if i == 1 {
                parts.push(format!("{:02}", uniform_below(100)?));
            }
        }
        Ok(KeyCode(Secret::new(parts.join("-"))))
    }

    /// A code as someone typed it: in any case, with `-` or spaces (or
    /// both) between its parts and around it. Refused, saying what is
    /// wrong but never what was typed, if it isn't one.
    pub fn parse(typed: &str) -> Result<KeyCode> {
        let lower = Zeroizing::new(typed.to_ascii_lowercase());
        let parts: Vec<&str> = lower.split(|c: char| c == '-' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
        const SHAPE: &str = "a key code is three words and two digits, like otter-lamp-49-river";
        if parts.len() != 4 {
            bail!("{SHAPE}: that has {} parts, not 4", parts.len());
        }
        let ordinal = ["first", "second", "", "third"];
        for (i, part) in parts.iter().enumerate() {
            if i == 2 {
                if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
                    bail!("{SHAPE}: its third part isn't two digits");
                }
            } else if index_of(part).is_none() {
                bail!("{SHAPE}: its {} word isn't one a key code uses (check its spelling)", ordinal[i]);
            }
        }
        Ok(KeyCode(Secret::new(parts.join("-"))))
    }

    /// The code itself: only to show the person who invites, once.
    pub fn expose(&self) -> &str {
        self.0.expose()
    }

    /// What the daemon keeps of it, with the invite's `salt`: never the code
    /// itself, but as sensitive (it makes proofs).
    pub fn verifier(&self, salt: &Salt) -> CodeHash {
        let digest = Sha256::new()
            .chain_update(HASH_LABEL)
            .chain_update(salt.0)
            .chain_update(self.expose().as_bytes())
            .finalize();
        CodeHash(Secret::new(digest.into()))
    }

    /// A 16-bit tag of it, which an inviting machine announces on the LAN
    /// while the code is live, so a joiner without an address finds
    /// it. It tells a stranger 16 of the code's bits, never the rest.
    pub fn tag(&self) -> u16 {
        let digest = Sha256::new().chain_update(TAG_LABEL).chain_update(self.expose().as_bytes()).finalize();
        u16::from_be_bytes([digest[0], digest[1]])
    }
}

/// A uniform number below `n`, from the OS's random numbers.
fn uniform_below(n: u32) -> Result<u32> {
    // Rejection sampling: no number is likelier than another.
    let zone = u32::MAX - (u32::MAX % n);
    loop {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("the OS gave no random numbers: {e}"))?;
        let v = u32::from_le_bytes(b);
        if v < zone {
            return Ok(v % n);
        }
    }
}

/// A random value of one invite's own, mixed into its code's verifier.
/// Not a secret: the inviting machine gives it to whoever names the code's
/// tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Salt(pub [u8; 16]);

impl Salt {
    /// A fresh one, from the OS's random numbers.
    pub fn generate() -> Result<Salt> {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("the OS gave no random numbers: {e}"))?;
        Ok(Salt(b))
    }

    /// As `trust.json` keeps it: 32 hex digits.
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(text: &str) -> Result<Salt> {
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("a salt is 32 hex digits");
        }
        let mut bytes = [0u8; 16];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16)?;
        }
        Ok(Salt(bytes))
    }
}

/// The salts a machine gives for tags no live invite's code has: each
/// tag's the same every time it is asked (as a live invite's is), and
/// unlike any other machine's. Its secret is wiped when it is dropped.
pub struct Decoys(Zeroizing<[u8; 32]>);

impl Decoys {
    /// Fresh ones, for this run only. Without random numbers from the OS, a
    /// fixed stand-in: it still says nothing about any invite.
    pub fn new() -> Decoys {
        let mut b = Zeroizing::new([0u8; 32]);
        let _ = getrandom::fill(&mut *b);
        Decoys(b)
    }

    /// A fresh secret to keep (in `trust.json`): 64 hex digits.
    pub fn new_secret() -> Result<Secret<String>> {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("the OS gave no random numbers: {e}"))?;
        Ok(Secret::new(b.iter().map(|x| format!("{x:02x}")).collect()))
    }

    /// The ones a kept secret makes: the same after a restart.
    pub fn from_secret(hex: &str) -> Option<Decoys> {
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut b = Zeroizing::new([0u8; 32]);
        for (i, x) in b.iter_mut().enumerate() {
            *x = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Decoys(b))
    }

    /// The salt for `tag`.
    pub fn salt(&self, tag: u16) -> Salt {
        let digest = Sha256::new()
            .chain_update(b"yori decoy salt\0")
            .chain_update(self.0.as_slice())
            .chain_update(tag.to_be_bytes())
            .finalize();
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&digest[..16]);
        Salt(salt)
    }
}

impl Default for Decoys {
    fn default() -> Decoys {
        Decoys::new()
    }
}

/// A key code's verifier ([`KeyCode::verifier`]), which the daemon keeps (in
/// `trust.json`, as 64 hex digits) to know the code when a joiner proves it.
/// As sensitive as the code: it is enough to make a proof.
#[derive(Clone, PartialEq, Eq)]
pub struct CodeHash(Secret<[u8; 32]>);

impl std::fmt::Debug for CodeHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodeHash([secret])")
    }
}

impl CodeHash {
    /// As `trust.json` keeps it: 64 hex digits.
    pub fn to_hex(&self) -> Secret<String> {
        Secret::new(self.0.expose().iter().map(|b| format!("{b:02x}")).collect())
    }

    /// One kept as [`CodeHash::to_hex`] writes it.
    pub fn from_hex(text: &str) -> Result<CodeHash> {
        if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("a key code's hash is 64 hex digits");
        }
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16)?;
        }
        Ok(CodeHash(Secret::new(bytes)))
    }

    fn bytes(&self) -> &[u8; 32] {
        self.0.expose()
    }
}

/// What a joiner sends to prove it knows the code whose verifier is
/// `hash`, on the TLS session that exported `exported` (under
/// [`EXPORTER_LABEL`]): SHA-256 over a label, that value and the verifier.
/// It can't be replayed on another connection, but whoever holds
/// `exported` (the machine the joiner reached) can test codes against it
/// offline (module docs).
pub fn proof(exported: &[u8; 32], hash: &CodeHash) -> [u8; 32] {
    Sha256::new().chain_update(PROOF_LABEL).chain_update(exported).chain_update(hash.bytes()).finalize().into()
}

/// Whether `proof` proves the code whose hash is `hash` on the TLS session
/// that exported `exported`: compared in constant time, so how long it
/// takes says nothing of how much of it matched.
pub fn proves(given: &[u8; 32], exported: &[u8; 32], hash: &CodeHash) -> bool {
    use subtle::ConstantTimeEq as _;
    bool::from(proof(exported, hash).ct_eq(given))
}

#[cfg(test)]
mod tests;
