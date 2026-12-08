//! Who let this home in on a machine (the continuity rule; its
//! letter): the device whose word let this home in there, by a
//! pairing (every session) or a join (one session), learned by this home's
//! daemon in the exchange and kept by it with the machine's record. A
//! home's client reads it from the machine listing
//! ([`crate::MachineInfo::let_in`]), and joins by itself only a first
//! chat's welcome from that device.

use serde::{Deserialize, Serialize};

/// One letter: the device, the sessions it covers, and whether it is that
/// machine's own device key (decided by the daemon from the machine
/// record's key, never taken from a client).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Letter {
    pub device: [u8; 32],
    pub covers: Covers,
    pub machine_itself: bool,
}

/// The sessions a letter covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Covers {
    /// Every session of the machine: a pairing let this home in as an
    /// owner.
    Every,
    /// One session, by id: a join let this home in there.
    Session(u64),
}

/// The letter for `session` among `letters`: the session's own, else the
/// one for every session (a session's own wins, as it is the newer word
/// for that session).
pub fn letter_for(letters: &[Letter], session: u64) -> Option<&Letter> {
    let own = letters.iter().find(|letter| letter.covers == Covers::Session(session));
    own.or_else(|| letters.iter().find(|letter| letter.covers == Covers::Every))
}

#[cfg(test)]
mod tests {
    use super::{Covers, Letter, letter_for};

    fn letter(device: u8, covers: Covers) -> Letter {
        Letter { device: [device; 32], covers, machine_itself: false }
    }

    #[test]
    fn a_sessions_own_letter_is_read_before_the_one_for_every_session() {
        let letters = [letter(1, Covers::Every), letter(2, Covers::Session(7)), letter(3, Covers::Session(8))];
        assert_eq!(letter_for(&letters, 7).map(|l| l.device), Some([2; 32]));
        assert_eq!(letter_for(&letters, 9).map(|l| l.device), Some([1; 32]), "every session's for one without its own");
        assert_eq!(letter_for(&letters[1..], 9), None);
    }
}
