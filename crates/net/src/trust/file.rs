//! `trust.json` in a home, and beside it what released builds drop of it
//! ([`super::aside`]): each read, and written atomically (0600).

use super::{Decoded, MAX_TRUST_FILE, TRUST_FILE, Trust, aside};
use crate::fs;
use anyhow::Result;
use std::path::{Path, PathBuf};
use yori_proto::LeftAlone;

/// `trust.json` in `home`.
pub fn trust_file(home: &Path) -> PathBuf {
    home.join(TRUST_FILE)
}

/// What [`load`] found.
#[derive(Debug)]
pub enum TrustLoad {
    /// The store (empty if there was no file).
    Read(Trust),
    /// Not for this release: a newer format, or features it lacks. Left
    /// as it is, and why.
    LeftAlone(LeftAlone),
    /// It couldn't be read, and why: moved aside to `aside` (`None` if even
    /// that failed, and it is left where it is).
    Damaged { why: String, aside: Option<PathBuf> },
}

/// Read `home`'s trust store: one a released build wrote has what it
/// dropped put back from beside it ([`aside::restored`]).
pub fn load(home: &Path) -> TrustLoad {
    let path = trust_file(home);
    let why = match fs::read_capped(&path, MAX_TRUST_FILE) {
        fs::Read::Missing => return TrustLoad::Read(Trust::default()),
        fs::Read::Bytes(bytes) => match decode_restored(home, &bytes) {
            Ok(Decoded::Trust(t)) => return TrustLoad::Read(t),
            Ok(Decoded::LeftAlone(why)) => return TrustLoad::LeftAlone(why),
            Err(e) => format!("{e:#}"),
        },
        fs::Read::Unreadable(why) => why,
    };
    TrustLoad::Damaged { why, aside: fs::set_aside(&path).ok() }
}

/// Write `home`'s trust store, atomically, then what a released build
/// would drop of it, beside it: the bytes of `trust.json` written. The
/// store comes first, so the side file is never ahead of it: a write cut
/// off between the two leaves it one change behind at most, which is put
/// back only to entries that are still exactly what they were.
pub fn save(home: &Path, trust: &Trust) -> Result<Vec<u8>> {
    let bytes = trust.encode()?;
    fs::write_private(&trust_file(home), &bytes)?;
    fs::write_private(&aside::aside_file(home), &aside::of(&bytes)?)?;
    Ok(bytes)
}

/// `bytes`, `home`'s `trust.json`, decoded with what was kept aside put
/// back when a released build wrote it. What can't be put back, or makes
/// the store unreadable once put back, is left out, said in its notes:
/// the side file never costs the store.
fn decode_restored(home: &Path, bytes: &[u8]) -> Result<Decoded> {
    let side = aside::aside_file(home);
    let kept = match fs::read_capped(&side, MAX_TRUST_FILE) {
        fs::Read::Bytes(kept) => kept,
        fs::Read::Missing | fs::Read::Unreadable(_) => return Trust::decode(bytes),
    };
    let restored = match aside::restored(bytes, &kept) {
        Ok(Some(restored)) => restored,
        Ok(None) => return Trust::decode(bytes),
        Err(e) => return noted(Trust::decode(bytes), format!("what {} kept can't be read: {e:#}", side.display())),
    };
    match Trust::decode(&restored.bytes) {
        Ok(Decoded::Trust(t)) => noted(Ok(Decoded::Trust(t)), restored.said()),
        other @ Ok(Decoded::LeftAlone(_)) => other,
        Err(e) => noted(Trust::decode(bytes), format!("what was kept aside couldn't be put back: {e:#}")),
    }
}

/// `decoded`, with `note` among its notes for the daemon to log.
fn noted(decoded: Result<Decoded>, note: String) -> Result<Decoded> {
    decoded.map(|decoded| match decoded {
        Decoded::Trust(mut t) => {
            t.notes.push(note);
            Decoded::Trust(t)
        }
        left_alone => left_alone,
    })
}
