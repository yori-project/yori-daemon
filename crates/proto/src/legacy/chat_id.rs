//! A session's chat's id: the half its machine chose for the next one.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

/// The bytes of the half of a chat's id its session's machine chose.
pub const NEXT_LEN: usize = 16;

/// The first half of a session's next chat's id, as its machine chose it.
pub type Next = [u8; NEXT_LEN];
