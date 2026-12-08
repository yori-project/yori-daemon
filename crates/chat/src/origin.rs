//! Where a message says it was written, beside its sender's device: a
//! short label its sender signs with it. In a session's chat, the
//! terminal a message was sent from, by its title; this
//! crate knows only that it is a label.

/// The most an origin may be, in bytes of UTF-8.
pub const MAX_ORIGIN_BYTES: usize = 256;

/// A message's origin: UTF-8, never empty, at most [`MAX_ORIGIN_BYTES`].
/// Like a message's text it is kept as it was sent, and is not safe to
/// print to a terminal as it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Origin(String);

impl std::fmt::Debug for Origin {
    /// Only how long it is, as a text's.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Origin({} bytes)", self.0.len())
    }
}

impl Origin {
    /// `label`, cut at a character's end to fit (a label is still one
    /// cut short); `None` when it is empty.
    pub fn new(label: &str) -> Option<Origin> {
        let mut end = label.len().min(MAX_ORIGIN_BYTES);
        while !label.is_char_boundary(end) {
            end -= 1;
        }
        (end > 0).then(|| Origin(label[..end].to_string()))
    }

    /// `bytes` as a sender sealed them, if they are an origin.
    pub(crate) fn read(bytes: &[u8]) -> Option<Origin> {
        let label = std::str::from_utf8(bytes).ok()?;
        (!label.is_empty() && label.len() <= MAX_ORIGIN_BYTES).then(|| Origin(label.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_cut_at_a_characters_end_and_is_never_empty() {
        assert_eq!(Origin::new(""), None);
        assert_eq!(Origin::new("api/1").map(|o| o.as_str().to_string()), Some("api/1".into()));
        let long = "é".repeat(MAX_ORIGIN_BYTES);
        let cut = Origin::new(&long).unwrap();
        assert_eq!(cut.as_str().len(), MAX_ORIGIN_BYTES);
        assert!(cut.as_str().chars().all(|c| c == 'é'));
        assert_eq!(Origin::read(long.as_bytes()), None, "too long as sealed");
        assert_eq!(Origin::read(b""), None);
    }
}
