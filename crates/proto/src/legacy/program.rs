//! A terminal's foreground program, and the text a listing may show.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// A terminal's **foreground program**: the leader of the
/// process group in its PTY's foreground, by name only, so the app can
/// match it to the catalog. Never its arguments: they can hold secrets.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub script: Option<String>,
}
