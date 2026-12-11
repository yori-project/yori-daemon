//! What a connection couldn't read from its daemon, logged: each kind at
//! `warn` the first time on the connection, and again only at `trace`, so
//! one is seen without a stream of them flooding the log. A daemon sends a
//! case of a later release only to a client that says it reads it, so one
//! is a bug, never routine. Nothing prints unless the program installs a
//! subscriber, so `yori attach`'s screen is never written over.

use std::collections::HashSet;

/// Something a connection couldn't read, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unread {
    pub(super) kind: UnreadKind,
    pub(super) why: String,
}

impl Unread {
    /// A message on `channel`, of the envelope's `field`, that couldn't be
    /// read, and why.
    pub(super) fn message(channel: u16, field: u32, why: impl std::fmt::Display) -> Unread {
        Unread { kind: UnreadKind::Message { field }, why: format!("on channel {channel}: {why}") }
    }
}

/// What kind of thing it was, which the log warns of once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum UnreadKind {
    /// A frame that didn't decode at all.
    Frame,
    /// A message, by its envelope's field in major 1 (0 in legacy).
    Message { field: u32 },
    /// An event's change.
    Change,
}

/// The kinds one connection has warned of.
#[derive(Default)]
pub(super) struct UnreadLog {
    warned: HashSet<UnreadKind>,
}

impl UnreadLog {
    /// Log `unread`, and `then`, what the client did about it.
    pub(super) fn log(&mut self, unread: &Unread, then: &str) {
        let Unread { kind, why } = unread;
        if self.first_of(*kind) {
            tracing::warn!(?kind, "a message from the daemon couldn't be read ({why}): {then}");
        } else {
            tracing::trace!(?kind, "a message from the daemon couldn't be read ({why}): {then}");
        }
    }

    /// Whether `kind` is new on this connection, which is then warned of.
    fn first_of(&mut self, kind: UnreadKind) -> bool {
        self.warned.insert(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v17::levels_logged::levels_logged;
    use tracing::Level;

    #[test]
    fn each_kind_is_warned_of_once_on_a_connection_and_traced_after() {
        let message = |field| Unread { kind: UnreadKind::Message { field }, why: "a role of 9".into() };
        let said = levels_logged(|| {
            let mut log = UnreadLog::default();
            for unread in [message(61), message(61), message(66), message(61)] {
                log.log(&unread, "passed over");
            }
            // Another connection warns of it again.
            UnreadLog::default().log(&message(61), "passed over");
        });
        assert_eq!(said, [Level::WARN, Level::TRACE, Level::WARN, Level::TRACE, Level::WARN]);
    }
}
