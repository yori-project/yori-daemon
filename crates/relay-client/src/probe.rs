//! Measuring how quickly a relay can be reached, using the same UDP-then-TCP
//! handshake and TLS/pin verification as a real connection.

use crate::open::race::Cached;
use crate::open::{Outward, RelayAt, Transport, open_by};
use std::time::Duration;
use tokio::time::Instant;
use yori_net::relay::Why;

/// Outcome of a successful reachability and latency probe to one relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeResult {
    pub rtt: Duration,
    pub transport: Transport,
}

/// Measure how quickly `at` completes its QUIC (or fallback TLS) handshake,
/// bounded by `timeout`, verifying its certificate or pin, then close cleanly.
pub async fn probe_rtt(at: &RelayAt, timeout: Duration) -> Result<ProbeResult, Why> {
    let started = Instant::now();
    let opened = open_by(at, Outward::Own, &Cached::default(), Some(started + timeout)).await?;
    let result = ProbeResult { rtt: started.elapsed(), transport: opened.transport };
    if let Some(cut) = opened.cut {
        cut.now();
    }
    Ok(result)
}
