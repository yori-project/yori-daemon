//! The chat a home keeps of each session.
//!
//! - [`kept`]: what is kept, one file a step; [`kept_reader`], reading it
//!   to tell.
//! - [`given_up`]: the entries of the messages given up with a chat's
//!   state; [`unsent`], how what was set aside is given up and settled;
//!   [`stillborn`], what a chat never opened set aside.
//! - [`retention`]: how long it is kept; [`forgotten`], the machines
//!   forgotten, whose chats a client still at work keeps no more.

pub(crate) mod forgotten;
pub(crate) mod given_up;
pub(crate) mod kept;
pub(crate) mod kept_reader;
pub(crate) mod restart_lines;
pub(crate) mod retention;
pub(crate) mod stillborn;
pub(crate) mod unsent;
