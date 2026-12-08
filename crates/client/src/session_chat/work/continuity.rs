//! The continuity rule: whether a
//! welcome is joined by itself or offered to a person here. A home joins
//! by itself only a welcome whose adder (as MLS authenticated it) it knows
//! for the session: before it was ever in a chat there, the device that
//! let it in (its letter); once it was, a device it saw in the latest
//! chat it was in, which a re-add into that same chat names too; and a
//! device a person here accepted for the chat the welcome is to. A welcome
//! whose adder is the session's machine's own device is always offered,
//! apart, whatever the home knows of it: accepting it lets in that welcome
//! alone. Deciding only.

use crate::session_chat::folder::sessions::known::Known;

/// What becomes of a welcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Welcomed {
    /// Joined by itself, or as a person here accepted (`accepted`).
    Joined { accepted: bool },
    /// Offered to a person here; `the_machine` when the adder is the
    /// session's machine's own device.
    Offered { the_machine: bool },
}

/// Who a welcome is from, and what this home has to go on.
pub(crate) struct Welcome<'a> {
    /// The chat it is to.
    pub(crate) chat: &'a [u8],
    /// The device whose commit added this home.
    pub(crate) adder: [u8; 32],
    /// The session's machine's own device key.
    pub(crate) machine: [u8; 32],
    /// This home was in a chat of the session before.
    pub(crate) was_in_a_chat: bool,
    /// The device its letter names for the session, if it has one.
    pub(crate) letter: Option<[u8; 32]>,
    /// A person here accepted this very welcome now.
    pub(crate) accepted_now: bool,
}

/// What the rule makes of `welcome`, by what this home `known`s.
pub(crate) fn welcomed(welcome: &Welcome<'_>, known: &Known) -> Welcomed {
    if welcome.adder == welcome.machine {
        return match welcome.accepted_now {
            true => Welcomed::Joined { accepted: true },
            false => Welcomed::Offered { the_machine: true },
        };
    }
    if welcome.accepted_now || known.accepted(welcome.chat, &welcome.adder) {
        return Welcomed::Joined { accepted: true };
    }
    let knows = match welcome.was_in_a_chat {
        true => known.devices.contains(&welcome.adder),
        false => welcome.letter == Some(welcome.adder),
    };
    match knows {
        true => Welcomed::Joined { accepted: false },
        false => Welcomed::Offered { the_machine: false },
    }
}

#[cfg(test)]
mod tests;
