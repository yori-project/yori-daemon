//! When a terminal's ports are looked up next: pure, from why it was woken
//! and when it was last looked at.

use std::time::{Duration, Instant};

/// Why a terminal's ports may have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// Its program wrote output: a server says it is ready as it starts
    /// listening, so it is looked at a moment later.
    Output,
    /// A process holding one of its ports ended: its socket may be closed.
    Ended,
    /// Its program started: as for output, nothing listens yet.
    Started,
    /// The daemon took a running one over (adopted it across a restart,
    /// or reached its holder again): what it listens on is read at once.
    Taken,
}

/// When a terminal woken for `why` at `now` is looked at: `after` past an
/// output, at once for anything else, but never sooner than `after` past
/// its last look (`last`), and never later than a look already `due`.
pub(super) fn next_look(
    why: Why,
    now: Instant,
    last: Option<Instant>,
    due: Option<Instant>,
    after: Duration,
) -> Instant {
    let wanted = match why {
        Why::Output | Why::Started => now + after,
        Why::Ended | Why::Taken => now,
    };
    let allowed = last.map_or(wanted, |last| wanted.max(last + after));
    due.map_or(allowed, |due| due.min(allowed))
}

#[cfg(test)]
mod tests;
