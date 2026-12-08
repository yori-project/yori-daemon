//! A connection that can move from path to path: the session its holder sees
//! ([`session`]), its stream carried by a pump from one underlying
//! connection to the next ([`pump`], [`frame`]), and the move itself
//! ([`handover`]).

pub(crate) mod frame;
pub(crate) mod handover;
pub(crate) mod pump;
pub(crate) mod session;
pub(crate) mod sessions;
#[cfg(feature = "test-hooks")]
pub(crate) mod trying;
