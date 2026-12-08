//! A dial's attempts, raced: each is one
//! handshake by one path, a direct address or a relay. The relay's starts
//! at once, with the first address; each next address starts
//! [`STAGGER`] after the one before, or as soon as an attempt gives up.
//! The first handshake to finish with the right key is the connection,
//! and the others are dropped where they stand.

use super::{Connection, How, STAGGER, Tried};
use crate::relay::ConnectFailed;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use std::future::Future;
use std::pin::Pin;

/// One attempt to reach a machine by one path.
pub(super) type Attempt<'a> = Pin<Box<dyn Future<Output = Tried> + Send + 'a>>;

/// What the attempts of a dial that gave no connection came to.
#[derive(Default)]
pub(super) struct Unreached {
    /// Those that answered with another key, in words.
    pub wrong: Vec<String>,
    /// Those that failed: in words, and how.
    pub failures: Vec<(String, How)>,
    /// Why the relay it went through wasn't reached, if it wasn't.
    pub relay: Option<Box<ConnectFailed>>,
}

/// Race `at_once` and, one after another, `staggered`.
pub(super) async fn race<'a>(
    at_once: Option<Attempt<'a>>,
    mut staggered: impl Iterator<Item = Attempt<'a>>,
) -> Result<Connection, Unreached> {
    let mut unreached = Unreached::default();
    let mut trying: FuturesUnordered<Attempt<'a>> = at_once.into_iter().collect();
    let mut stagger = tokio::time::interval(STAGGER);
    stagger.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut more = true;
    loop {
        tokio::select! {
            _ = stagger.tick(), if more => match staggered.next() {
                Some(attempt) => trying.push(attempt),
                None => more = false,
            },
            Some(tried) = trying.next(), if !trying.is_empty() => {
                match tried {
                    Tried::Connected(conn) => return Ok(conn),
                    Tried::Other(why) => unreached.wrong.push(why),
                    Tried::Failed { why, how } => unreached.failures.push((why, how)),
                    Tried::RelayUnreached(failed) => unreached.relay = Some(Box::new(failed)),
                }
                // One gave up: the next is tried at once, not at the next tick.
                if more {
                    match staggered.next() {
                        Some(attempt) => trying.push(attempt),
                        None => more = false,
                    }
                    stagger.reset();
                }
            }
            else => break,
        }
    }
    Err(unreached)
}
