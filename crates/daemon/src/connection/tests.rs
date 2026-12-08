//! The connection's tests: which close of a connection ends the daemon.

use super::*;

/// A connection's close ends the daemon for a handover, or for the
/// very round of a handover in place still in progress; never for a
/// round that failed and was carried on from, or an earlier one while a
/// later is in progress.
#[test]
fn only_the_asker_of_the_round_in_progress_ends_the_daemon() {
    assert!(!ends_the_daemon(ASKED_NOTHING, None));
    assert!(!ends_the_daemon(ASKED_NOTHING, Some(1)));
    assert!(ends_the_daemon(ASKED_HANDOVER, None));
    assert!(ends_the_daemon(3, Some(3)));
    assert!(!ends_the_daemon(3, None), "its exec failed and the daemon carried on");
    assert!(!ends_the_daemon(3, Some(4)), "a later round is in progress");
}
