//! What came of a caller's request to a session's chat: a message sent,
//! a waiting device added, or why not, as values (D27).

use super::events::Failure;
use super::status::Standing;
use crate::chat::Refusal;

/// A message the session's machine took: where it put it among the chat,
/// and when by its clock (milliseconds since 1970).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Said {
    /// Its place among everything the machine took for the chat.
    pub order: u64,
    /// When the machine took it.
    pub at: u64,
}

/// Why a message wasn't sent. Nobody can read it: nothing left this
/// client, or the machine passed nothing on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotSent {
    /// It is over 4 KiB of UTF-8.
    TooLong,
    /// This home isn't in the chat: where it stands instead.
    NotInChat(Standing),
    /// The chat changed again and again while it was being sent: try
    /// again.
    ChatBusy,
    /// The machine refused it, as the value it sent.
    Refused(Refusal),
    /// A step failed beneath.
    Failed(Failure),
}

/// How passing the chat this home keeps on to a device it added went,
/// as this client knows it once it is through with what it was doing
/// ([`super::SessionChat::passing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passing {
    /// This client passed it: all of it (`whole`), or as much as the
    /// machine took before it refused a piece (the device left, or can't
    /// be passed more).
    Here {
        /// Every piece was posted.
        whole: bool,
    },
    /// Another client of this home (the app, say) is through with it.
    ByAnotherClient,
    /// Not through: the device isn't in the chat yet, or a pass was cut
    /// short (the connection ended); the rest goes from the next status,
    /// or with the next client of this home.
    Unfinished,
}

/// Why an offered welcome wasn't accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAccepted {
    /// No welcome from that device waits for a person here now.
    NotOffered,
}

/// Why a device wasn't removed from the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRemoved {
    /// That device isn't in the chat, or this home isn't (another owner's
    /// device may have just removed it).
    NotInChat,
    /// It is this home's own device: no commit removes its committer.
    Yourself,
    /// This home is adding or removing a device or committing a change
    /// already: remove this one once that is through.
    Busy,
    /// The machine refused, as the value it sent: from a device not an
    /// owner's, `NotYoursToRemove`.
    Refused(Refusal),
}

/// Why a waiting device wasn't added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAdded {
    /// That device doesn't wait to be let in.
    NotWaiting,
    /// This home isn't in the chat, so it can add nobody.
    NotInChat,
    /// This home is adding a device or committing a change already: add
    /// this one once that is through.
    Busy,
    /// The key package the machine gave isn't that device's, or is
    /// outside its lifetime, in the chat crate's words: nothing was added.
    KeyPackage(String),
    /// The machine refused, as the value it sent.
    Refused(Refusal),
    /// A step failed beneath.
    Failed(Failure),
}
