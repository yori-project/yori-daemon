//! Every integration test of the command line, as one test binary: each file here
//! is a module of it (docs/engineering/testing.md, "One test binary for
//! each crate"). A test binary links the whole crate and everything it
//! depends on, so a binary for each file was that many links of the same
//! code. A new file is a new `mod` line here; without it the file isn't
//! built.

#![allow(clippy::disallowed_methods, reason = "tests start their programs as they like")]

mod app_bridge;
mod connect;
mod daemon;
mod layout;
mod limits;
mod mcp;
mod orchestrate;
mod ports;
mod programs_folder;
mod relay;
mod remote;
mod restart;
mod setup_agents;
mod stop;
mod support;
mod trial_install;
mod update;
