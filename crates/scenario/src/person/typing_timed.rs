//! Typing timed (S-143): how long each key takes to echo in a terminal on
//! a machine across a link of the run's network, and what waited ahead of
//! its echo at that link's bottleneck meanwhile, alone and beside
//! something else on the link.

use crate::Machine;
use crate::client::{self, Client};
use crate::net::Link;
use crate::person::{Person, Terminal};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, anyhow};
use std::time::{Duration, Instant};
use yori_proto::ClientMsg;

/// How long typing is timed for: long enough for whatever goes beside it
/// to reach its pace, from its start.
const TYPED_FOR: Duration = Duration::from_secs(10);

/// How often the link's bottleneck is looked at while typing is timed.
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// The most a key's echo may wait at the bottleneck behind a forward, at
/// the 99th percentile: gate M8f's number (Q4, Open during build row 1).
const QUEUED_MOST: Duration = Duration::from_millis(25);

/// The most a key's echo may take longer beside a forward than alone, at
/// the 99th percentile: the echo's round trip is this host's, which a busy
/// host adds to, so it is held looser than the queue, as gate M8f's slow
/// tests hold it (Q4, Open during build row 1).
const ECHO_RISES_MOST: Duration = Duration::from_millis(70);

/// What typing in a terminal was like for a while.
pub struct Typed {
    /// Each key's echo, from its keypress to their screen.
    echoes: Vec<Duration>,
    /// What waited at the link's bottleneck on the way the echoes come,
    /// looked at every [`LOOK_EVERY`] meanwhile.
    queued: Vec<Duration>,
}

// Steps.
impl Person {
    /// They type into `t` for [`TYPED_FOR`], a short word at a time (`#`, so
    /// the shell takes each line for a comment), each waited for on their
    /// screen before the next; meanwhile `link`'s bottleneck on the way
    /// from `machine`, where the echoes come from, is looked at. Over the
    /// protocol only. Recorded, with its median and slowest echo, as one
    /// step; judged by [`Person::sees_their_keys_echo_as_promptly`].
    pub async fn times_their_typing(&self, t: &Terminal, label: &str, link: &Link, machine: &Machine) -> Result<Typed> {
        let what = format!("types into {t} for {} ({label}), each key waited for", crate::secs(TYPED_FOR));
        let typed = self
            .step(what, async {
                let c = self.attached_to(t)?;
                let mut queued = Vec::new();
                let looking = async {
                    let mut every = tokio::time::interval(LOOK_EVERY);
                    loop {
                        every.tick().await;
                        queued.push(link.waits_at_the_bottleneck(machine)?);
                    }
                };
                let echoes = tokio::select! {
                    echoes = echoes(&c, t, label) => echoes?,
                    failed = looking => return failed,
                };
                Ok(Typed { echoes, queued })
            })
            .await?;
        let what = format!(
            "saw {} echoes of {label}, in a median {} ms, the slowest {} ms (recorded, not judged)",
            typed.echoes.len(),
            percentile(&typed.echoes, 50).as_millis(),
            percentile(&typed.echoes, 100).as_millis()
        );
        self.0.steps.record_now(&self.0.name, what, Ok(typed))
    }
}

// Expectations.
impl Person {
    /// Typing `beside` something else on the link echoed as promptly as
    /// typing `alone` did, at the 99th percentile: nothing waited at the
    /// link's bottleneck on the echoes' way more than [`QUEUED_MOST`] (the
    /// link's own count, exact however busy this host is), and no echo
    /// took more than [`ECHO_RISES_MOST`] longer.
    pub fn sees_their_keys_echo_as_promptly(&self, alone: &Typed, beside: &Typed) -> Result<()> {
        let waited = percentile(&beside.queued, 99);
        let (idle, slower) = (percentile(&alone.echoes, 99), percentile(&beside.echoes, 99));
        let what = format!(
            "sees their keys echo as promptly beside it (99th percentile): {} ms waiting ahead at the link's \
             bottleneck, at most {}; each echo in {} ms, against {} ms alone, at most {} more",
            waited.as_millis(),
            QUEUED_MOST.as_millis(),
            slower.as_millis(),
            idle.as_millis(),
            ECHO_RISES_MOST.as_millis()
        );
        let result = match (waited <= QUEUED_MOST, slower <= idle + ECHO_RISES_MOST) {
            (true, true) => Ok(()),
            (false, _) => Err(anyhow!("a key waited longer behind the rest at the link's bottleneck")),
            (true, false) => Err(anyhow!("an echo took longer")),
        };
        self.0.steps.record_now(&self.0.name, what, result)
    }
}

/// Type words into `t` on `c` for [`TYPED_FOR`], each `#<label><n>` and
/// then a return, each waited for on the screen: how long each took to
/// show.
async fn echoes(c: &Client, t: &Terminal, label: &str) -> Result<Vec<Duration>> {
    let mut echoes = Vec::new();
    let until = Instant::now() + TYPED_FOR;
    for key in 0.. {
        if Instant::now() >= until {
            break;
        }
        let word = format!("#{label}{key:03}");
        let typed = Instant::now();
        c.send_to(&t.address, ClientMsg::Input(word.as_bytes().to_vec().into()))?;
        let shown = c.wait_for(CHECK_TIMEOUT, |v| {
            v.terminal(&t.address).is_some_and(|tv| tv.screen.text().contains(&word)).then_some(())
        });
        shown.await.ok_or_else(|| anyhow!("{word:?} never showed within {}", client::secs(CHECK_TIMEOUT)))?;
        echoes.push(typed.elapsed());
        c.send_to(&t.address, ClientMsg::Input(b"\r".to_vec().into()))?;
    }
    Ok(echoes)
}

/// The `percent`th percentile of `samples` (the most at 100).
fn percentile(samples: &[Duration], percent: usize) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort();
    sorted.get((sorted.len().saturating_sub(1)) * percent / 100).copied().unwrap_or_default()
}
