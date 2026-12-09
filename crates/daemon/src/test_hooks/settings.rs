//! The settings only a test gives a daemon, in its `Config`: what each
//! means where the daemon asks. In a build without the `test-hooks`
//! feature none is there, and each answer is what a daemon with no test
//! does.

use crate::Config;

/// Whether no screen may be made for any terminal the daemon adopts
/// (`Config::no_screens`).
#[cfg(feature = "test-hooks")]
pub(crate) fn no_screens(config: &Config) -> bool {
    config.no_screens
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn no_screens(_: &Config) -> bool {
    false
}

/// Whether the terminals' records and the sessions may be written behind
/// a change, with nothing waiting for the write
/// (`Config::only_awaited_writes`).
#[cfg(feature = "test-hooks")]
pub(crate) fn background_writes(config: &Config) -> bool {
    !config.only_awaited_writes
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn background_writes(_: &Config) -> bool {
    true
}

/// A starting daemon, once every holder has been tried and before it
/// prunes the exited screens (`Config::before_pruning`).
#[cfg(feature = "test-hooks")]
pub(crate) fn before_pruning(config: &Config) {
    if let Some(hold) = &config.before_pruning {
        hold.hold();
    }
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn before_pruning(_: &Config) {}
