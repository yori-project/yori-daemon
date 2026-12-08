//! Every integration test of the terminal core, as one test binary: each file here
//! is a module of it (docs/engineering/testing.md, "One test binary for
//! each crate"). A test binary links the whole crate and everything it
//! depends on, so a binary for each file was that many links of the same
//! code. A new file is a new `mod` line here; without it the file isn't
//! built.

mod clipboard;
mod encode;
mod out_of_memory;
mod props;
mod render;
mod render_cache_props;
mod render_props;
mod screen;
