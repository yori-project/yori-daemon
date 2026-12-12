//! Every integration test of the network crate, as one test binary: each file here
//! is a module of it (docs/engineering/testing.md, "One test binary for
//! each crate"). A test binary links the whole crate and everything it
//! depends on, so a binary for each file was that many links of the same
//! code. A new file is a new `mod` line here; without it the file isn't
//! built.

mod across;
mod address_gone;
mod at_relay;
mod bulk;
mod dialing;
mod direct;
mod direct_pair;
mod forward;
mod heal;
mod heard;
mod host;
mod keystrokes;
mod long_lived;
mod majors;
mod moves;
mod namespace;
mod network;
mod new_network;
mod pair;
mod pair_majors;
mod props;
mod quic;
mod relay_dials;
mod relay_support;
mod relayed;
mod restart;
mod resume;
mod send_rule;
mod shaped_link;
mod sockets;
mod straight_first;
mod typing;
mod unanswered;
mod unreadable;
mod windows;
mod wire;
mod yielding;
