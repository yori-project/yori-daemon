//! What the `yori` integration tests share: waiting for a condition that
//! something else brings about (a file the daemon writes or removes, a
//! process gone, a line logged), when nothing tells the test once it holds;
//! and a scratch home with a daemon of its own ([`machine`]).

use std::time::{Duration, Instant};

pub mod machine;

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

/// [`eventually`], for code that runs outside a runtime: a plain test, a
/// `Drop`, a helper that blocks its thread.
pub fn eventually_blocking<T, S>(within: Duration, mut check: impl FnMut() -> Result<T, S>) -> Result<T, S> {
    let deadline = Instant::now() + within;
    loop {
        match check() {
            Ok(value) => return Ok(value),
            Err(seen) if Instant::now() >= deadline => return Err(seen),
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

/// `Ok` when `holds`: for a check with nothing to say but whether.
pub fn holds(holds: bool) -> Result<(), ()> {
    if holds { Ok(()) } else { Err(()) }
}
