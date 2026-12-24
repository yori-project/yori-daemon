use crate::wire::yori::client::m1::PasteHandover;
use std::fmt;

impl fmt::Debug for PasteHandover {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PasteHandover([redacted])")
    }
}

impl fmt::Debug for crate::wire::yori::holder::m1::CheckedPaste {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CheckedPaste([redacted])")
    }
}
