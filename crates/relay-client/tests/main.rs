//! Every integration test of a machine's end of the relay protocol, as one
//! test binary: each file here is a module of it
//! (docs/engineering/testing.md, "One test binary for each crate"). A new
//! file is a new `mod` line here; without it the file isn't built.
//!
//! Each reaches the relay program, `yori-relay`, started for the test
//! (`yori_test_relay`, the program `YORI_RELAY_BIN` names), on
//! 127.0.0.1, on ports the OS picks, with a certificate made for the test
//! (a test that needs an address of each kind adds sockets of its own on
//! ::1), and nothing reaches past this machine.

mod attempts;
mod dial;
mod limits;
mod majors;
mod proof;
mod support;
mod take_over;
mod tcp;
mod unreached;
