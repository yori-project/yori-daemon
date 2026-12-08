//! What a message says.

use crate::error::{Error, Refusal};

/// The most a message's text may be, in bytes of UTF-8.
pub const MAX_TEXT_BYTES: usize = 4096;

/// A message's text: UTF-8, at most [`MAX_TEXT_BYTES`]. It is kept as it
/// was sent, control characters and all: it is not safe to print to a
/// terminal as it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Text(String);

impl std::fmt::Debug for Text {
    /// Only how long it is: what people wrote never reaches a log, an
    /// error or a panic through a `Debug`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Text({} bytes)", self.0.len())
    }
}

impl Text {
    /// `text`, unless it is over the limit.
    pub fn new(text: impl Into<String>) -> Result<Text, Error> {
        let text = text.into();
        if text.len() > MAX_TEXT_BYTES {
            return Err(Error::Refused(Refusal::TextTooLong));
        }
        Ok(Text(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
