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

/// How long to wait for starts in flight to settle where the daemon's own
/// bound is `bound` (`Config::starts_settle_within`).
#[cfg(feature = "test-hooks")]
pub(crate) fn starts_settle_within(config: &Config, bound: std::time::Duration) -> std::time::Duration {
    config.starts_settle_within.unwrap_or(bound)
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn starts_settle_within(_: &Config, bound: std::time::Duration) -> std::time::Duration {
    bound
}

/// How many reads of a legacy holder's program's environment, as its
/// terminal is taken over with no record, read as none
/// (`Config::program_reads_missed`).
#[cfg(feature = "test-hooks")]
pub(crate) fn program_reads_missed(config: &Config) -> usize {
    config.program_reads_missed
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn program_reads_missed(_: &Config) -> usize {
    0
}

/// How many ended terminals' tokens to keep where the daemon's own bound
/// is `bound` (`Config::ended_tokens_at_most`).
#[cfg(feature = "test-hooks")]
pub(crate) fn ended_tokens_at_most(config: &Config, bound: usize) -> usize {
    config.ended_tokens_at_most.unwrap_or(bound)
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn ended_tokens_at_most(_: &Config, bound: usize) -> usize {
    bound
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
