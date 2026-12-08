//! A chat's id.

/// The most bytes of a chat's id: what the MLS library makes one with
/// (the suite's hash length). A chat whose id is longer was made by
/// something else, and is refused before anything is kept of it: callers
/// name folders and files by it.
pub const MAX_CHAT_ID: usize = 32;

/// What names a chat: the bytes its group was made with, which whoever
/// relays it gives (a session's machine makes them from the session and
/// the chat's number). This crate takes
/// them as they come, and knows nothing of where a chat is used.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChatId(Vec<u8>);

impl ChatId {
    pub fn from_bytes(bytes: Vec<u8>) -> ChatId {
        ChatId(bytes)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Refused when `id` is longer than [`MAX_CHAT_ID`].
    pub(crate) fn check_len(id: &[u8]) -> Result<(), crate::Error> {
        if id.len() > MAX_CHAT_ID { Err(crate::Refusal::IdTooLong.into()) } else { Ok(()) }
    }
}

impl std::fmt::Debug for ChatId {
    /// The first bytes in hex: enough to tell chats apart in a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChatId(")?;
        for byte in self.0.iter().take(SHOWN_BYTES) {
            write!(f, "{byte:02x}")?;
        }
        f.write_str("…)")
    }
}

const SHOWN_BYTES: usize = 4;
