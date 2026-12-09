//! A chat: an end-to-end encrypted group of devices by
//! MLS (RFC 9420, through `mls-rs`), its keys, its rules and its
//! messages.
//!
//! It owns what a chat *is*: a group with the id whoever relays it gives ([`ChatId`]), the
//! devices in it ([`Device`]) and whoever relays it ([`RelayIdentity`]);
//! the chat key and relay key and their binding to a device key
//! ([`ChatKey`], [`RelayKey`]); the identity check and the rules MLS runs
//! (no key its device didn't sign, no add a device in the chat didn't
//! propose); a device's side ([`Home`], [`Chat`]: create, join, add,
//! remove, send, receive, pass history on, which a newcomer gathers in a
//! [`History`]) and the relay's ([`ChatRelay`]: order commits one to an
//! epoch, ask for a removal); and a message
//! ([`ChatMessage`], [`Text`], [`Origin`]) that proves itself wherever
//! it is read.
//!
//! It decides only. It doesn't know sessions, daemons, the network or
//! files: state goes to stores given in ([`store`]), time comes
//! from a clock given in ([`Clock`]), and bytes go wherever the caller
//! carries them. Roles, who may be let in, where the keys are kept and
//! what is shown are the callers'.
//!
//! Secrets (the chat key and the relay key) print only as `[secret]`
//! with their public half's fingerprint, and no error says anything of
//! what they hold.

mod binding;
mod change;
mod chat;
mod chat_relay;
mod current_epoch;
mod device;
mod error;
#[cfg(test)]
mod golden;
mod history;
mod home;
mod id;
mod identity;
mod key;
mod message;
mod message_id;
mod open;
mod origin;
mod outcome;
mod piece;
mod receive;
mod roster;
mod rules;
mod seal;
pub mod store;
mod text;
mod time;
mod wire;

pub use binding::BindingError;
pub use change::Change;
pub use chat::{Chat, Sent};
pub use chat_relay::{Asked, ChatRelay, Taken};
pub use device::{Device, IDENTITY_LEN, RelayIdentity};
pub use error::{Error, Failure, Refusal};
pub use history::{Gap, History, Hole, gaps, holes};
pub use home::{Home, Joined};
pub use id::{ChatId, MAX_CHAT_ID};
pub use key::{ChatKey, RelayKey, SECRET_LEN};
pub use message::ChatMessage;
pub use message_id::MessageId;
pub use origin::{MAX_ORIGIN_BYTES, Origin};
pub use outcome::{Commit, Proposal, ProposedChange, Proposer, Removal};
pub use piece::MAX_HISTORY_PIECE_BYTES;
pub use receive::{OwnCommit, Received};
pub use rules::RuleBreak;
pub use store::{MemoryStores, SentCounters, Stores};
pub use text::{MAX_TEXT_BYTES, Text};
pub use time::{Clock, Time};
