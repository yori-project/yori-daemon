//! Why a body isn't written: a change a rewrite can't apply, said rather
//! than dropped.

use std::fmt;

use super::keys::ItemKey;

/// A change a rewrite can't apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotWritten {
    /// Two items written to one list or map have the same key.
    SameKey { list: String, key: ItemKey },
}

impl fmt::Display for NotWritten {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotWritten::SameKey { list, key } => write!(f, "{list} would hold two items with key {key}"),
        }
    }
}

impl std::error::Error for NotWritten {}
