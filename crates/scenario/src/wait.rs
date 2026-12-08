//! Expectations: conditions awaited with a timeout.
//!
//! An expectation is a value you `.await`; `.within(d)` overrides its
//! timeout first. It returns as soon as its condition holds, re-checking
//! only when a message arrives, and on timeout fails with what was seen.

use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::transcript::Steps;

/// How long a check waits by default.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// How long anything that starts or stops a process may take: a `yori`
/// command run to its end, a terminal started (its holder and program), a
/// window's `yori` attaching or exiting, an app quitting, a daemon's or a
/// holder's exit (testing.md, "Sharing the machine": 60 s for a process to
/// start). A busy machine can hold a new process up for many seconds, a
/// debug build reading much of its 100 MB binary first; what a person
/// sees once it runs keeps a check's [`CHECK_TIMEOUT`]. The run's own
/// limit (60 s) still bounds the whole story.
pub const PROCESS_TIMEOUT: Duration = Duration::from_secs(60);

/// How many times a product's promise of time ("within a second"
/// across devices) a scenario waits for it: [`promised`].
pub const PROMISE_HEADROOM: u32 = 5;

/// How long a scenario waits for what the product promises within `d`: `d`
/// times [`PROMISE_HEADROOM`], never more than a check's
/// [`CHECK_TIMEOUT`]. A real clock on a loaded machine also counts the
/// harness asking for what it sees and the app drawing it, so the
/// promise itself can't be the bound; five times it still fails what
/// such a promise rules out (something seen only at a later refresh, a
/// retry, a connection timing out: 10 s and more). Say the promise beside
/// each use.
pub fn promised(d: Duration) -> Duration {
    (d * PROMISE_HEADROOM).min(CHECK_TIMEOUT)
}

/// How often [`poll`] looks again.
pub const POLL: Duration = Duration::from_millis(25);

/// Look at `check` every [`POLL`] until it gives `Ok`, for at most
/// `within`: its value, or once the time is up, what it saw last (`Err`),
/// for the failure to say. It is looked at once more at the deadline, so a
/// slow look never ends the wait early. The harness's one poll, for what
/// no message announces (a file, a process, a listing asked for again);
/// an error that should end the wait at once goes in `T` (a check of
/// `Result<anyhow::Result<T>, S>`). A closure returning a future, not an
/// async closure, so a step's future stays `Send`.
pub async fn poll<T, S, F>(within: Duration, mut check: impl FnMut() -> F) -> Result<T, S>
where
    F: Future<Output = Result<T, S>>,
{
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match check().await {
            Ok(value) => return Ok(value),
            Err(seen) if tokio::time::Instant::now() >= deadline => return Err(seen),
            Err(_) => tokio::time::sleep(POLL).await,
        }
    }
}

type Check<'a, T> =
    Box<dyn FnOnce(Duration) -> Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>> + Send + 'a>;

/// A pending expectation. Await it to check; it's recorded as one step.
#[must_use = "an expectation does nothing until it is awaited"]
pub struct Expect<'a, T = ()> {
    steps: Arc<Steps>,
    who: String,
    what: String,
    within: Duration,
    check: Check<'a, T>,
}

impl<'a, T: Send + 'a> Expect<'a, T> {
    /// `who` expects `what`, recorded in `steps` as one step once awaited:
    /// `check` waits up to the time it is given for it to be so.
    pub fn new<F>(steps: Arc<Steps>, who: &str, what: String, check: impl FnOnce(Duration) -> F + Send + 'a) -> Self
    where
        F: Future<Output = anyhow::Result<T>> + Send + 'a,
    {
        Expect { steps, who: who.into(), what, within: CHECK_TIMEOUT, check: Box::new(move |d| Box::pin(check(d))) }
    }

    /// Wait up to `d` instead of the default 10 s.
    pub fn within(mut self, d: Duration) -> Self {
        self.within = d;
        self
    }

    /// What Yori promises within `d` (`promise`: "the avatar moves"): waited
    /// for [`promised`]`(d)`, the step saying both.
    pub fn within_promise(mut self, d: Duration, promise: &str) -> Self {
        self.within = promised(d);
        self.what = format!(
            "{} (promised within {}, {promise}; waited up to {})",
            self.what,
            crate::client::secs(d),
            crate::client::secs(self.within)
        );
        self
    }

    /// Something that starts or stops a process: waits up to
    /// [`PROCESS_TIMEOUT`] unless [`Expect::within`] says otherwise.
    pub(crate) fn of_a_process(mut self) -> Self {
        self.within = PROCESS_TIMEOUT;
        self
    }
}

impl<'a, T: Send + 'a> IntoFuture for Expect<'a, T> {
    type Output = anyhow::Result<T>;
    type IntoFuture = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Expect { steps, who, what, within, check } = self;
            steps.record(&who, what, check(within)).await
        })
    }
}
