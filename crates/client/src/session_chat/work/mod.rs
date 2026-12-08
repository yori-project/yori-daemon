//! The steps of a client's work on a session's chat, each one under the
//! chat folder's lock ([`step`]): deciding what to do about the chat's
//! status ([`look`]), taking what is held ([`take`], [`history`]),
//! sending ([`say`], and [`seal_again`] what the chat relay refused as
//! stale) and changing who is in it ([`change`], [`removal`]).

pub(crate) mod change;
pub(crate) mod continuity;
pub(crate) mod history;
pub(crate) mod joining;
pub(crate) mod look;
pub(crate) mod removal;
pub(crate) mod say;
pub(crate) mod seal_again;
pub(crate) mod step;
pub(crate) mod take;
#[cfg(test)]
mod tests;
