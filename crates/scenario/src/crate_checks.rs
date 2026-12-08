//! The checks a scenario crate's own tests make of it, the same for each
//! end: that its section of the catalog and its scenarios agree, that its
//! scenarios that reach a server are tagged `ssh`, and which test files the
//! heavy tests' filters name for it. Each crate's test reads its own files
//! and passes their text here, so the rules live once.

pub mod catalog;
pub mod heavy_tests;
pub mod server_tags;
