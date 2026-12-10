//! Who let this home in on each machine it dials (its letters): learned by this daemon in a pairing
//! or handed to it with a join's machine record (`MachineAdd`), and kept
//! with that machine's record in `trust.json` (`let_in`, an optional
//! field, so the store stays format 1). How a letter is merged:
//!
//! - a newer letter for a session replaces the older one for it, and a
//!   newer pairing's the older one for every session; one learned again
//!   is the newest;
//! - sessions are named by id;
//! - at most [`MOST_LETTERS`] a machine: past that the oldest session's
//!   letter goes, never the one for every session;
//! - whether it is that machine's own device key is decided here, from the
//!   machine record's key, never taken from a client;
//! - a `MachineAdd` without a letter keeps every letter, and
//!   `MachineRemove` forgets them with the record.

use super::Trust;
use crate::key::PublicKey;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::letter::{Covers, Letter};

/// The most letters kept for one machine.
pub const MOST_LETTERS: usize = 64;

/// One letter as `trust.json` keeps it: the device by its key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptLetter {
    pub device: PublicKey,
    /// The sessions it covers: ones a later release wrote that this one
    /// can't read are kept, and the letter is never shown.
    pub covers: OrUnknown<Covers>,
    pub machine_itself: bool,
    #[serde(flatten)]
    pub other: OtherKeys,
}

impl KeptLetter {
    /// As a machine listing says it: none when this release can't read
    /// the sessions it covers.
    pub fn letter(&self) -> Option<Letter> {
        let covers = *self.covers.known()?;
        Some(Letter { device: *self.device.as_bytes(), covers, machine_itself: self.machine_itself })
    }
}

impl Trust {
    /// Keep `device` as who let this home in on machine `machine`, for the
    /// sessions `covers` says: whether that changed what is kept.
    pub fn keep_letter(&mut self, machine: &PublicKey, device: PublicKey, covers: Covers) -> Result<bool> {
        let Some(m) = self.machines.iter_mut().find(|m| m.key == *machine) else {
            bail!("this home doesn't dial {}", machine.fingerprint().short())
        };
        let machine_itself = device == m.key;
        let letter =
            KeptLetter { device, covers: OrUnknown::Known(covers), machine_itself, other: OtherKeys::default() };
        // One learned again is the newest, so it isn't the next to go.
        if m.let_in.last() == Some(&letter) {
            return Ok(false);
        }
        m.let_in = merged(std::mem::take(&mut m.let_in), letter);
        Ok(true)
    }
}

/// `letters` with `letter`, by the rules above.
fn merged(mut letters: Vec<KeptLetter>, letter: KeptLetter) -> Vec<KeptLetter> {
    letters.retain(|kept| kept.covers != letter.covers);
    letters.push(letter);
    while letters.len() > MOST_LETTERS {
        let oldest = letters.iter().position(|kept| matches!(kept.covers.known(), Some(Covers::Session(_))));
        let Some(oldest) = oldest else { break };
        letters.remove(oldest);
    }
    letters
}

#[cfg(test)]
mod tests;
