//! What a home's chat folder holds of the sessions of each machine.
//!
//! - [`session_files`]: what belongs to one session of one machine.
//! - [`chats_record`]: this home's own record of a session's chats.
//! - [`let_in`]: the devices this home's clients let in, which they add.

pub(crate) mod chats_record;
pub(crate) mod known;
pub(crate) mod let_in;
pub(crate) mod session_files;
