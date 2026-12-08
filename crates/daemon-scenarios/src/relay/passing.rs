//! What a run's relay passed between machines: counted by its counts
//! socket, totals since it last started, so a count of one start is never
//! compared with one of another.

use super::{Relay, WHO};
use anyhow::{Result, bail};
use yori_scenario::{CHECK_TIMEOUT, Link, poll};

/// How many datagrams each end sends over a link while the relay is
/// watched for passing nothing: more than the keepalives of a direct path
/// in the time a connection through the relay sends one of its own.
const OVER_THE_LINK: u64 = 4;

/// How many packets the relay had passed between machines, and in which
/// of its starts: its counts start again at zero each time it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passed {
    start: u32,
    packets: u64,
}

impl Relay {
    /// How many packets it has passed between machines so far, in which of
    /// its starts, for [`Relay::passed_none_of`] and
    /// [`Relay::passes_again_since`]. None while it is stopped.
    pub async fn passed(&self) -> Passed {
        let relay = self.0.relay.lock().await;
        let packets = match relay.is_running() {
            true => relay.counts().await.packets,
            false => 0,
        };
        Passed { start: relay.start_number(), packets }
    }

    /// How many more packets it passed since `before`, of the same start:
    /// a restart between the two starts its counts again, which would
    /// make the difference mean nothing.
    async fn passed_since(&self, before: Passed) -> Result<u64> {
        let now = self.passed().await;
        if now.start != before.start {
            bail!("the relay started again between two of its counts ({} and {})", before.start, now.start);
        }
        Ok(now.packets - before.packets)
    }

    /// The machines `link` joins reach each other on it, not through the
    /// relay: it passes nothing while the link carries what each sends.
    pub async fn is_bypassed_on(&self, link: &Link) -> Result<()> {
        let [a, b] = link.ends();
        let what = format!("passes nothing between {a} and {b} while their link carries what they send");
        self.0.steps.record(WHO, what, self.bypassed(link)).await
    }

    async fn bypassed(&self, link: &Link) -> Result<()> {
        let deadline = tokio::time::Instant::now() + CHECK_TIMEOUT;
        loop {
            let before = self.passed().await;
            for end in link.ends() {
                let sent = link.counts(end)?.delivered;
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                link.until(end, left, |counts| counts.delivered >= sent + OVER_THE_LINK).await?;
            }
            let passed = self.passed_since(before).await?;
            if passed == 0 {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("it still passed {passed} packets while the link carried what they sent");
            }
        }
    }

    /// It passed fewer packets between machines since it had passed
    /// `before` than `lines` typed meanwhile, each of which goes one way
    /// and is echoed back: none of them went through it. (The connection
    /// a move left closes through it, a packet or two.)
    pub async fn passed_none_of(&self, lines: usize, before: Passed) -> Result<()> {
        let result = match self.passed_since(before).await {
            Ok(passed) if passed < lines as u64 => Ok(passed),
            Ok(passed) => Err(anyhow::anyhow!("it passed {passed} packets while {lines} lines were typed")),
            Err(e) => Err(e),
        };
        let said = result.as_ref().map_or_else(|_| "?".to_string(), u64::to_string);
        self.0.steps.record_now(
            WHO,
            format!("passed none of the {lines} lines typed ({said} packets)"),
            result.map(drop),
        )
    }

    /// It passes packets between machines again, past the `before` it
    /// had passed.
    pub async fn passes_again_since(&self, before: Passed) -> Result<()> {
        let checking = async {
            let passed = || async {
                match self.passed_since(before).await {
                    Ok(0) => Err("it passed nothing".to_string()),
                    Ok(_) => Ok(()),
                    Err(e) => Err(format!("{e:#}")),
                }
            };
            poll(CHECK_TIMEOUT, passed).await.map_err(|why| anyhow::anyhow!("{why}"))
        };
        self.0.steps.record(WHO, "passes what goes between them again".to_string(), checking).await
    }
}
