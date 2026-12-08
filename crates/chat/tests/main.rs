//! Every integration test of the chat crate, as one test binary: each
//! file here is a module of it (docs/engineering/testing.md, "One test
//! binary for each crate"). A new file is a new `mod` line here; without
//! it the file isn't built.

mod history;
mod join;
mod keys;
mod membership;
mod order;
mod rules;
mod store;
mod support;
mod talk;
