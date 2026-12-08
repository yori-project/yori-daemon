//! A run's time budget: the story's own time, leaving out what this process
//! spends getting `yori` ready meanwhile.

use std::time::Duration;

/// `story` within `budget`, leaving out the time this process spends
/// getting `yori` ready meanwhile (`machine::time_preparing`: its build
/// and the one copy every home links to, which a busy disk has made take
/// over half a minute): the budget is the story's, never the binary's.
/// `Err` once the story has had its budget.
pub(super) async fn within_budget<F: std::future::Future>(budget: Duration, story: F) -> Result<F::Output, ()> {
    leaving_out(budget, story, crate::machine::time_preparing).await
}

/// [`within_budget`], with the time spent preparing so far told by
/// `preparing` (its tests give their own, on tokio's clock).
async fn leaving_out<F: std::future::Future>(
    budget: Duration,
    story: F,
    preparing: impl Fn() -> Duration,
) -> Result<F::Output, ()> {
    let prepared = preparing();
    let started = tokio::time::Instant::now();
    tokio::pin!(story);
    loop {
        let extra = preparing().saturating_sub(prepared);
        let deadline = started + budget + extra;
        tokio::select! {
            done = &mut story => return Ok(done),
            _ = tokio::time::sleep_until(deadline) => {
                // Preparing went on meanwhile: the budget moves on with it.
                if preparing().saturating_sub(prepared) == extra {
                    return Err(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
