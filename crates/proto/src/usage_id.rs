//! A machine's **usage ID**: 16 random bytes its daemon makes and keeps, by
//! which the app's anonymous usage counts know the machine again. It is made
//! from nothing, names nobody and proves nothing.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A machine's usage ID. Shown as 32 hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageId(pub [u8; UsageId::BYTES]);

impl UsageId {
    /// How long one is.
    pub const BYTES: usize = 16;
}

impl fmt::Display for UsageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usage_id_is_shown_as_32_hex_digits() {
        let mut bytes = [0; UsageId::BYTES];
        (bytes[0], bytes[15]) = (0x0a, 0xff);
        assert_eq!(UsageId(bytes).to_string(), "0a0000000000000000000000000000ff");
    }
}
