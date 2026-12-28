//! What differs between operating systems, one module per concern
//! (architecture.md, Platform policy): shared code calls these and never
//! gates on the OS itself.

pub mod command;
pub mod dumps;
pub mod exchange;
pub mod fds;
pub mod inherited_children;
pub mod limits;
#[cfg(target_os = "linux")]
pub mod procfs;
pub mod reexec;
pub mod sync;
