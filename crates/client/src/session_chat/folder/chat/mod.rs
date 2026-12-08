//! This home's side of its chats, as the chat crate's
//! stores in the chat folder.
//!
//! - [`chat_home`]: the chat key, and the stores as files:
//!   [`chat_state`] (each chat's MLS state, and what this crate must not
//!   lose between two steps), [`key_packages`], [`sent_counters`].

pub(crate) mod chat_home;
pub(crate) mod chat_state;
pub(crate) mod key_packages;
pub(crate) mod sent_counters;
