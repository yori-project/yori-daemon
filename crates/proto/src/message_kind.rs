//! The kind of a message, by its variant's name (`Attach`, `Snapshot`), for
//! words and logs that name it: never its contents, which may be a
//! terminal's bytes or a code.

use crate::{ClientMsg, ServerMsg};
use std::fmt::{self, Debug, Write as _};

impl ClientMsg {
    /// Its variant's name.
    pub fn kind(&self) -> String {
        variant_name(self)
    }
}

impl ServerMsg {
    /// Its variant's name.
    pub fn kind(&self) -> String {
        variant_name(self)
    }
}

/// The name `value`'s `Debug` begins with, the rest never formatted:
/// writing stops at the first character that can't be in a name.
fn variant_name(value: &impl Debug) -> String {
    struct Name(String);
    impl fmt::Write for Name {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let end = s.find(|c: char| !(c.is_alphanumeric() || c == '_'));
            self.0.push_str(&s[..end.unwrap_or(s.len())]);
            match end {
                Some(_) => Err(fmt::Error),
                None => Ok(()),
            }
        }
    }
    let mut name = Name(String::new());
    // Its error is the stop at the name's end.
    let _ = write!(name, "{value:?}");
    name.0
}

#[cfg(test)]
mod tests {
    use crate::{ClientMsg, ServerMsg};

    #[test]
    fn a_messages_kind_is_its_variants_name_alone() {
        assert_eq!(ClientMsg::Input(bytes::Bytes::from_static(b"secret")).kind(), "Input");
        assert_eq!(ServerMsg::Missed.kind(), "Missed");
        assert_eq!(ClientMsg::Status { id: 3 }.kind(), "Status");
    }
}
