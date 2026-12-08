//! Waiting in the worktree tests for something another process does.

use std::time::{Duration, Instant};

/// Wait, at most 30 s, until `holds`; past that the test fails saying
/// `or`.
pub(crate) async fn until(or: &str, holds: impl Fn() -> bool) {
    let began = Instant::now();
    while !holds() {
        assert!(began.elapsed() < Duration::from_secs(30), "{or}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
