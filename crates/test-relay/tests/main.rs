//! Every integration test of `yori-test-relay`, as one test binary: each
//! file here is a module of it (docs/engineering/testing.md, "One test
//! binary for each crate"). A new file is a new `mod` line here; without it
//! the file isn't built.
//!
//! Each runs the relay program `YORI_RELAY_BIN` names, as the daemon side's
//! tests do.

mod starting;
