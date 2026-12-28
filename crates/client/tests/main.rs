//! Every integration test of the client crate, as one test binary: each file here
//! is a module of it (docs/engineering/testing.md, "One test binary for
//! each crate"). A test binary links the whole crate and everything it
//! depends on, so a binary for each file was that many links of the same
//! code. A new file is a new `mod` line here; without it the file isn't
//! built.

mod agent_tools;
mod chat;
mod checked_end;
mod connection;
mod contract;
mod cut_off;
mod daemonless_home;
mod file_ops;
mod forwards;
mod home_relay;
mod major_one;
mod release;
mod session_chat;
mod support;
mod worktrees;
