//! What the daemon's integration tests share: waiting for a condition
//! that something else brings about (a file written, a process gone, a
//! line logged), when nothing tells the test once it holds; speaking to a
//! holder as a daemon would ([`as_a_daemon`]); asking a daemon to hand
//! over ([`hand_over`]); a holder of legacy ([`legacy_holder`]); and a
//! sessions file only a later release reads ([`later_sessions`]).

pub mod as_a_daemon;
pub mod hand_over;
pub mod later_sessions;
pub mod legacy_holder;

use std::time::Duration;

/// How often [`eventually`] looks again.
pub const POLL: Duration = Duration::from_millis(10);

/// Look at `check` every [`POLL`] until it gives `Ok`, for at most
/// `within`: its value, or once the time is up, what it saw last (`Err`),
/// for the failure to say. It is looked at once more at the deadline, so a
/// slow look never ends the wait early.
pub async fn eventually<T, S>(within: Duration, mut check: impl AsyncFnMut() -> Result<T, S>) -> Result<T, S> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match check().await {
            Ok(value) => return Ok(value),
            Err(seen) if tokio::time::Instant::now() >= deadline => return Err(seen),
            Err(_) => tokio::time::sleep(POLL).await,
        }
    }
}

/// `Ok` when `holds`: for a check with nothing to say but whether.
pub fn holds(holds: bool) -> Result<(), ()> {
    if holds { Ok(()) } else { Err(()) }
}
