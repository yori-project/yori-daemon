//! The tokens of the terminals a daemon starts ([`holder::sweep::TOKEN_VAR`]):
//! each is a random part and a MAC of it under the home's token key, so
//! the daemon knows a token it made even once it knows the terminal no
//! more (its record lost while its holder isn't answering, or it ended
//! long ago). A call carrying such a token is refused, never taken for one
//! from outside every terminal, which acts as the machine's owner. A token
//! keeps the form the sweep and the holders look for, 32 hex digits: 8
//! random bytes, then the first 8 bytes of their HMAC-SHA256.
//!
//! The key is made once for a home and kept beside `device.key`, as
//! private as it is (0600, never read through a symlink, never logged or
//! sent anywhere). It proves nothing to a process of this machine's user,
//! who can read it: it tells this home's tokens from another home's and
//! from made-up ones. Its fingerprint, a hash of it, is written with the
//! terminals' records, so a daemon finding another key in the home says
//! so: the tokens the old one signed are then known only by their records
//! and the ended terminals' list.
//!
//! [`holder::sweep::TOKEN_VAR`]: crate::holder::sweep::TOKEN_VAR

use crate::holder::sweep;
use anyhow::{Context as _, Result};
use ring::hmac;
use std::path::Path;
use yori_net::fs;

/// The token key's file in a home: the key's 32 secret bytes.
pub const KEY_FILE: &str = "terminal-tokens.key";

/// Bytes in the key.
const KEY_BYTES: usize = 32;

/// Bytes in a token's random part, and in its MAC: a token's 16 bytes.
const RANDOM_BYTES: usize = 8;
const MAC_BYTES: usize = 8;

/// What a key's fingerprint hashes ahead of it, so it is no hash of the
/// key alone that anything else might make.
const FINGERPRINT_OF: &[u8] = b"yori terminal-tokens.key fingerprint\0";

/// The key a daemon signs its terminals' tokens with.
pub struct TokenKey {
    mac_key: hmac::Key,
    fingerprint: [u8; 32],
}

impl TokenKey {
    /// The token key of `home`: read, or made and written if it has none.
    /// With no home, or one whose key can't be read or written, one that
    /// lasts as long as the daemon, and why (never anything the file held:
    /// it is left as it is). Its tokens are then known only while it runs.
    pub fn of_home(home: Option<&Path>) -> (TokenKey, Option<String>) {
        let Some(home) = home else { return (TokenKey::fresh(), None) };
        match read_or_make(home) {
            Ok(key) => (key, None),
            Err(why) => {
                let why = format!(
                    "{KEY_FILE} can't be used ({why:#}): this daemon signs with a key of its own, so after it \
                     stops, a call carrying the token of a terminal it started that is no longer known is taken \
                     for one from outside every terminal"
                );
                (TokenKey::fresh(), Some(why))
            }
        }
    }

    /// A new token for a terminal, signed by this key.
    pub fn new_token(&self) -> Result<String> {
        let mut random = [0u8; RANDOM_BYTES];
        getrandom::fill(&mut random).context("making a terminal's token")?;
        let mac = self.mac(&random);
        Ok(hex(&random) + &hex(&mac))
    }

    /// Whether `token` is one this key signed: made by this home's daemon.
    pub fn made(&self, token: &str) -> bool {
        if !sweep::is_token(token) {
            return false;
        }
        let (Some(random), Some(mac)) = (unhex(&token[..2 * RANDOM_BYTES]), unhex(&token[2 * RANDOM_BYTES..])) else {
            return false;
        };
        let expected = self.mac(&random);
        // Every byte compared, whatever differs first.
        expected.iter().zip(&mac).fold(0u8, |differ, (a, b)| differ | (a ^ b)) == 0
    }

    /// This key's fingerprint: a SHA-256 hash of it, which tells it from
    /// another key and gives nothing of it away.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    /// The key whose secret bytes are `secret`.
    fn of_secret(secret: &[u8]) -> TokenKey {
        let mut hashed = ring::digest::Context::new(&ring::digest::SHA256);
        hashed.update(FINGERPRINT_OF);
        hashed.update(secret);
        let fingerprint = hashed.finish().as_ref().try_into().expect("a SHA-256 hash is 32 bytes");
        TokenKey { mac_key: hmac::Key::new(hmac::HMAC_SHA256, secret), fingerprint }
    }

    /// A key of its own, made now.
    fn fresh() -> TokenKey {
        let mut secret = [0u8; KEY_BYTES];
        // The system's random source failing leaves nothing to sign with.
        getrandom::fill(&mut secret).expect("the system's random source");
        TokenKey::of_secret(&secret)
    }

    /// The first [`MAC_BYTES`] of `random`'s HMAC-SHA256 under this key.
    fn mac(&self, random: &[u8]) -> Vec<u8> {
        hmac::sign(&self.mac_key, random).as_ref()[..MAC_BYTES].to_vec()
    }
}

/// The key in `home`: read, or made if there is none; if one appeared
/// meanwhile (another daemon starting in the same home), read that. Temps
/// a write that died left are removed first, never one still being made.
fn read_or_make(home: &Path) -> Result<TokenKey> {
    let path = home.join(KEY_FILE);
    fs::clean_temps(home, &[KEY_FILE]);
    for _ in 0..2 {
        match fs::read_capped(&path, KEY_BYTES as u64) {
            fs::Read::Bytes(bytes) if bytes.len() == KEY_BYTES => {
                return Ok(TokenKey::of_secret(&bytes));
            }
            fs::Read::Bytes(bytes) => anyhow::bail!("it is {} bytes, not {KEY_BYTES}", bytes.len()),
            fs::Read::Unreadable(why) => anyhow::bail!("{why}"),
            fs::Read::Missing => {
                let mut secret = [0u8; KEY_BYTES];
                getrandom::fill(&mut secret).context("making the key")?;
                if fs::write_new(&path, &secret)? {
                    return Ok(TokenKey::of_secret(&secret));
                }
            }
        }
    }
    anyhow::bail!("it exists but can't be read")
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hex digits as bytes: `None` if any isn't one.
fn unhex(digits: &str) -> Option<Vec<u8>> {
    (0..digits.len()).step_by(2).map(|i| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests;
