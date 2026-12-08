//! Whether, and how, the process's looks hear the system say its
//! networks changed ([`super`]): not at all, for a test's listed
//! addresses; heard, on a thread of its own; or not heard now, tried
//! again at each look. What it hears only wakes a look. A hearing that
//! can't be opened, or stops, says why in the process's log once, until a
//! hearing has lasted [`LASTED`].

use super::Shared;
use super::nat64::Advertised;
use crate::platform::network_events::{NetworkEvents, Stopper, Waited};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::watch;

/// How long a hearing lasts before one that stops is said again.
const LASTED: Duration = Duration::from_secs(60);

/// What the looks hear of the system.
pub(super) enum Hearing {
    /// Nothing: a test's listed addresses change only in their file.
    Never,
    /// Not heard yet, or not now: opened again at the next look.
    Unheard,
    Heard(Heard),
}

/// A hearing under way.
pub(super) struct Heard {
    /// Counts each word, and says why once it can't hear any more.
    said: watch::Receiver<Said>,
    /// Ends its thread; `None` for a test's.
    stopper: Option<Stopper>,
    since: tokio::time::Instant,
}

/// What a hearing has said so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub words: u64,
    /// Why it can't hear any more, once it can't.
    pub failed: Option<String>,
    /// The NAT64 prefix routers last advertised on each interface, and
    /// when it was heard.
    pub advertised: Vec<(Advertised, tokio::time::Instant)>,
}

/// The most interfaces an advertisement is kept for.
const ADVERTISED: usize = 64;

impl Said {
    /// The system said something at `at`, advertising `advertised`.
    fn heard(&mut self, advertised: Vec<Advertised>, at: tokio::time::Instant) {
        self.words += 1;
        for heard in advertised {
            self.advertised.retain(|(kept, _)| kept.index != heard.index);
            if self.advertised.len() < ADVERTISED {
                self.advertised.push((heard, at));
            }
        }
    }
}

impl Drop for Heard {
    fn drop(&mut self) {
        if let Some(stopper) = &self.stopper {
            stopper.stop();
        }
    }
}

impl Hearing {
    /// A hearing told by `said`, as a test gives one.
    #[cfg(test)]
    pub(super) fn told_by(said: watch::Receiver<Said>) -> Hearing {
        Hearing::Heard(Heard { said, stopper: None, since: tokio::time::Instant::now() })
    }

    /// Hear the system again where it isn't heard now, and say why a
    /// hearing stopped or couldn't start.
    pub(super) async fn again(&mut self, shared: &Shared) {
        if let Hearing::Heard(heard) = self {
            let failed = failure(&heard.said);
            match failed {
                Some(why) => {
                    if !shared.said.failed.swap(true, Ordering::AcqRel) {
                        (shared.say)(unheard(format!("it stopped being heard: {why}")));
                    }
                    *self = Hearing::Unheard;
                }
                None if heard.since.elapsed() >= LASTED => shared.said.failed.store(false, Ordering::Release),
                None => return,
            }
        }
        if !matches!(self, Hearing::Unheard) {
            return;
        }
        match tokio::task::spawn_blocking(open).await {
            Ok(Ok(heard)) => {
                shared.said.unheard.store(false, Ordering::Release);
                *self = Hearing::Heard(heard);
            }
            Ok(Err(why)) if why.kind() == std::io::ErrorKind::Unsupported => *self = Hearing::Never,
            Ok(Err(why)) => {
                if !shared.said.unheard.swap(true, Ordering::AcqRel) {
                    (shared.say)(unheard(why));
                }
            }
            Err(_) => {}
        }
    }

    /// The NAT64 prefixes routers advertised, as last heard.
    pub(super) fn advertised(&self) -> Vec<(Advertised, tokio::time::Instant)> {
        match self {
            Hearing::Heard(heard) => heard.said.borrow().advertised.clone(),
            Hearing::Never | Hearing::Unheard => Vec::new(),
        }
    }

    /// Once the system says something; never, where it isn't heard.
    /// Cancel-safe.
    pub(super) async fn word(&mut self) {
        let Hearing::Heard(heard) = self else { return std::future::pending().await };
        if heard.said.changed().await.is_err() {
            std::future::pending().await
        }
    }
}

/// Why `said` can't hear any more, once it can't.
fn failure(said: &watch::Receiver<Said>) -> Option<String> {
    if said.has_changed().is_err() {
        return Some("what heard it ended".into());
    }
    said.borrow().failed.clone()
}

/// What the machine's log says once its networks can't be heard changing.
pub(super) fn unheard(why: impl std::fmt::Display) -> String {
    format!(
        "yori: this machine's networks can't be heard changing ({why}): they are looked at every few seconds instead"
    )
}

/// Hear the system from now on, on a thread of its own.
fn open() -> std::io::Result<Heard> {
    let mut events = NetworkEvents::open()?;
    let (tell, said) = watch::channel(Said::default());
    let stopper = events.stopper();
    std::thread::Builder::new().name("yori-networks".into()).spawn(move || {
        let heard = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hear(&mut events, &tell)));
        if heard.is_err() {
            tell.send_modify(|said| said.failed = Some("what heard it panicked".into()));
        }
    })?;
    Ok(Heard { said, stopper: Some(stopper), since: tokio::time::Instant::now() })
}

/// Hear `events` until stopped or they can't be heard, counting each word
/// in `tell`.
fn hear(events: &mut NetworkEvents, tell: &watch::Sender<Said>) {
    loop {
        match events.wait(None) {
            Ok(Waited::Said(advertised)) => {
                let at = tokio::time::Instant::now();
                tell.send_modify(|said| said.heard(advertised, at));
            }
            Ok(Waited::Quiet) => {}
            Ok(Waited::Stopped) => return,
            Err(failed) => {
                tell.send_modify(|said| said.failed = Some(failed.to_string()));
                return;
            }
        }
    }
}
