//! Every integration test of the daemon, as one test binary: each file here
//! is a module of it (docs/engineering/testing.md, "One test binary for
//! each crate"). A test binary links the whole crate and everything it
//! depends on, so a binary for each file was that many links of the same
//! code. A new file is a new `mod` line here; without it the file isn't
//! built.

#![allow(clippy::disallowed_methods, reason = "tests start their programs as they like")]

mod adopted_record;
mod agents;
mod chat;
mod control;
mod conversation;
mod cut_off;
mod cut_off_through_relay;
mod events;
mod fork_conversation;
mod history;
mod holder;
mod home_relay;
mod identity;
mod invites;
mod log;
mod major_one;
mod moved_in;
mod network;
mod orchestrate;
mod pairing;
mod private;
mod release;
mod remote;
mod restart;
mod session_history;
mod sessions;
mod settling;
mod sharing;
mod signed_tokens;
mod starts_in_flight;
mod structure;
mod support;
mod worktrees;
