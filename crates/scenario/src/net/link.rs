//! A link between two machines: made with its fronts and tasks, and what a
//! story does with it (latency, jitter, loss, partitions and cut paths) and
//! reads of it.

mod sender_path;

use super::forwarding::{deliver, front};
use super::front::Front;
use super::link_end::LinkEnd;
use super::records::{Counts, LinkRecord};
use super::seed::Rng;
use super::{Conditions, Endpoint, Link, LinkInner, MAX_DELAY, MAX_PARTITION, Own, Shared, Way};
use crate::transcript::Steps;
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, watch};

impl Link {
    pub(super) fn make(
        ends: [String; 2],
        targets: [Endpoint; 2],
        seed: u64,
        steps: Option<Arc<Steps>>,
        own: Own,
    ) -> Result<Link> {
        let fronts = [Front::make()?, Front::make()?];
        for f in &fronts {
            own.add(f.at);
        }
        let way = |s: usize| {
            let from = &ends[s];
            let to = &ends[1 - s];
            Mutex::new(Way::new(Rng::seeded(seed, &[from, to, "loss"]), Rng::seeded(seed, &[from, to, "jitter"])))
        };
        let shared = Arc::new(Shared {
            ways: [way(0), way(1)],
            ends,
            wake: [Notify::new(), Notify::new()],
            targets,
            fronts,
            flows: [Mutex::new(HashMap::new()), Mutex::new(HashMap::new())],
            dead: Mutex::new(HashSet::new()),
            evicted: AtomicU64::new(0),
            tasks: Mutex::new(Vec::new()),
            changed: watch::channel(0).0,
            closed: AtomicBool::new(false),
            own,
        });
        let tasks = vec![
            tokio::spawn(front(shared.clone(), 0)).abort_handle(),
            tokio::spawn(front(shared.clone(), 1)).abort_handle(),
            tokio::spawn(deliver(shared.clone(), 0)).abort_handle(),
            tokio::spawn(deliver(shared.clone(), 1)).abort_handle(),
        ];
        *shared.tasks.lock().unwrap() = tasks;
        Ok(Link(Arc::new(LinkInner { shared, steps })))
    }

    pub(super) fn joins(&self, a: &str, b: &str) -> bool {
        let e = &self.0.shared.ends;
        (e[0] == a && e[1] == b) || (e[0] == b && e[1] == a)
    }

    /// Its two ends, in the order it was made with.
    pub fn ends(&self) -> [&str; 2] {
        let e = &self.0.shared.ends;
        [&e[0], &e[1]]
    }

    fn index(&self, end: &str) -> Result<usize> {
        match self.0.shared.ends.iter().position(|e| e == end) {
            Some(i) => Ok(i),
            None => bail!("{end} isn't an end of the link {}", self.name()),
        }
    }

    /// `laptop ↔ studio`.
    fn name(&self) -> String {
        let [a, b] = self.ends();
        format!("{a} ↔ {b}")
    }

    /// Where the other end reaches `end` through this link: a loopback
    /// address of the shim's. A machine dialing another across the
    /// network is given this address for it, and no other.
    pub fn address_of(&self, end: impl LinkEnd) -> Result<SocketAddr> {
        let i = self.index(end.end_name())?;
        Ok(self.0.shared.fronts[i].at)
    }

    /// `end` listens at `at` (a loopback address, and never one of this
    /// network's own sockets, which would loop): what reaches its front is
    /// passed on there. A machine's end follows its daemon instead.
    pub fn listens_at(&self, end: impl LinkEnd, at: SocketAddr) -> Result<()> {
        let i = self.index(end.end_name())?;
        if self.0.shared.own.has(at) {
            bail!("{at} is one of the network's own sockets: a link passing datagrams there would loop");
        }
        self.0.shared.targets[i].set(Some(at))
    }

    /// Each way delays every datagram by `d` (so a round trip takes twice
    /// that), plus its jitter. At most [`MAX_DELAY`] with the jitter.
    pub fn latency(&self, d: Duration) -> Result<&Link> {
        self.change(format!("{} ms of latency each way", d.as_millis()), |c| {
            within_delay(d, c.jitter)?;
            c.latency = d;
            Ok(())
        })
    }

    /// Each way delays every datagram by up to `d` more than its latency,
    /// at random, keeping their order. At most [`MAX_DELAY`] with the latency.
    pub fn jitter(&self, d: Duration) -> Result<&Link> {
        self.change(format!("up to {} ms of jitter each way", d.as_millis()), |c| {
            within_delay(c.latency, d)?;
            c.jitter = d;
            Ok(())
        })
    }

    /// Each way loses `percent` of its datagrams (0 to 100), at random
    /// from the run's seed.
    pub fn loss(&self, percent: f64) -> Result<&Link> {
        self.change(format!("{percent}% loss each way"), |c| {
            if !(0.0..=100.0).contains(&percent) {
                bail!("a link's loss is 0 to 100 percent, not {percent}");
            }
            c.loss = percent / 100.0;
            Ok(())
        })
    }

    /// Each way passes at most `bits_per_second`, each datagram with its IP
    /// and UDP headers, one after another, as a slow link's bottleneck does
    /// (a hotel's Wi-Fi, a phone's uplink): what comes faster waits in the
    /// way's queue, within its bounds, then its latency.
    pub fn rate(&self, bits_per_second: u64) -> Result<&Link> {
        self.change(format!("passes {} kbit/s each way", bits_per_second / 1000), |c| {
            if bits_per_second == 0 {
                bail!("a link's rate is more than 0 bits a second");
            }
            c.rate = Some(bits_per_second);
            Ok(())
        })
    }

    /// How long a datagram `from` sends now waits at its way's bottleneck
    /// for what is ahead of it there ([`Link::rate`]): what a keystroke or
    /// its echo sent then meets. None on a link with no rate.
    pub fn waits_at_the_bottleneck(&self, from: impl LinkEnd) -> Result<Duration> {
        let s = self.index(from.end_name())?;
        Ok(self.0.shared.ways[s].lock().unwrap().waits_at_its_bottleneck(tokio::time::Instant::now()))
    }

    /// Cut the link both ways: everything is dropped until [`Link::heal`].
    pub fn partition(&self) -> Result<&Link> {
        self.change("is cut both ways (a partition)".into(), |c| {
            c.cut = true;
            Ok(())
        })
    }

    /// Cut one way: what `from` sends is dropped, what it is sent arrives.
    pub fn partition_from(&self, from: impl LinkEnd) -> Result<&Link> {
        let s = self.index(from.end_name())?;
        let what =
            format!("is cut from {} to {} (a partition one way)", self.0.shared.ends[s], self.0.shared.ends[1 - s]);
        self.noted(what, self.set(s, |c| c.cut = true))
    }

    /// Both ways carry datagrams again (their latency and loss stay).
    /// Nothing dropped meanwhile comes back.
    pub fn heal(&self) -> Result<&Link> {
        self.change("heals: both ways carry datagrams again".into(), |c| {
            c.cut = false;
            Ok(())
        })
    }

    /// No latency, jitter, loss, rate or partition either way.
    pub fn clear(&self) -> Result<&Link> {
        self.change("is clear: no latency, loss, rate or partition".into(), |c| {
            *c = Conditions::default();
            Ok(())
        })
    }

    /// Cut the link both ways for `d`, then put each way back as it was
    /// (a way already cut one way stays cut): one step that takes `d` (at
    /// most [`MAX_PARTITION`]). The time is the network's, not a wait for
    /// something to happen.
    pub async fn partitions_for(&self, d: Duration) -> Result<()> {
        let what = format!("is cut both ways for {} ms, then is as it was", d.as_millis());
        let run = async {
            if d > MAX_PARTITION {
                bail!("a partition lasts {} s at most", MAX_PARTITION.as_secs());
            }
            let before = [0, 1].map(|s| {
                let mut w = self.0.shared.ways[s].lock().unwrap();
                std::mem::replace(&mut w.conditions.cut, true)
            });
            self.0.shared.retell();
            tokio::time::sleep(d).await;
            for (w, cut) in self.0.shared.ways.iter().zip(before) {
                w.lock().unwrap().conditions.cut = cut;
            }
            self.0.shared.retell();
            Ok(())
        };
        match &self.0.steps {
            Some(steps) => steps.record(&self.name(), what, run).await.map(|_| ()),
            None => run.await,
        }
    }

    /// The link has cut more than `before` datagrams so far, both ways
    /// together, and so carried the traffic: a dial that went around it would
    /// leave it nothing to cut. A step; returns how many it has cut, for the
    /// next check.
    pub fn cut_more_than(&self, before: u64) -> Result<u64> {
        let cut = self.0.shared.ways.iter().map(|w| w.lock().unwrap().counts.cut).sum::<u64>();
        let result = if cut > before {
            Ok(())
        } else {
            Err(anyhow::anyhow!("it has cut {cut} datagrams, not more than {before}: the traffic didn't go through it"))
        };
        let what = format!("has cut more than {before} datagrams (the traffic goes through it)");
        self.noted(what, result)?;
        Ok(cut)
    }

    /// What has happened to what `from` sent so far.
    pub fn counts(&self, from: impl LinkEnd) -> Result<Counts> {
        let s = self.index(from.end_name())?;
        Ok(self.0.shared.ways[s].lock().unwrap().counts)
    }

    /// Wait up to `within` until what `from` sent satisfies `cond`, woken
    /// by each change of the counts. Fails with the counts it last saw.
    pub async fn until(
        &self,
        from: impl LinkEnd,
        within: Duration,
        mut cond: impl FnMut(&Counts) -> bool,
    ) -> Result<Counts> {
        let s = self.index(from.end_name())?;
        let mut changed = self.0.shared.changed.subscribe();
        let wait = async {
            loop {
                let counts = self.0.shared.ways[s].lock().unwrap().counts;
                if cond(&counts) {
                    return counts;
                }
                if changed.changed().await.is_err() {
                    // The link is gone: nothing more will change.
                    std::future::pending::<()>().await;
                }
            }
        };
        match tokio::time::timeout(within, wait).await {
            Ok(counts) => Ok(counts),
            Err(_) => {
                let counts = self.0.shared.ways[s].lock().unwrap().counts;
                bail!(
                    "what {} sent over {} still wasn't so after {} ms: {counts}",
                    from.end_name(),
                    self.name(),
                    within.as_millis()
                )
            }
        }
    }

    /// Flows dropped to make room for a new sender, both fronts together.
    pub fn flows_evicted(&self) -> u64 {
        self.0.shared.evicted.load(Ordering::Relaxed)
    }

    /// Flows through the front where the other end reaches `end`.
    pub fn flows_to(&self, end: impl LinkEnd) -> Result<usize> {
        let i = self.index(end.end_name())?;
        Ok(self.0.shared.flows[i].lock().unwrap().len())
    }

    pub(super) fn noted(&self, what: String, result: Result<()>) -> Result<&Link> {
        match &self.0.steps {
            Some(steps) => steps.record_now(&self.name(), what, result)?,
            None => result?,
        }
        Ok(self)
    }

    /// Change both ways' conditions with `f`, checked on each first.
    fn change(&self, what: String, f: impl Fn(&mut Conditions) -> Result<()>) -> Result<&Link> {
        let result = (|| {
            let mut ways = [self.0.shared.ways[0].lock().unwrap(), self.0.shared.ways[1].lock().unwrap()];
            let mut new = [ways[0].conditions, ways[1].conditions];
            for c in &mut new {
                f(c)?;
            }
            for (w, c) in ways.iter_mut().zip(new) {
                w.conditions = c;
            }
            drop(ways);
            self.0.shared.retell();
            Ok(())
        })();
        self.noted(what, result)
    }

    fn set(&self, s: usize, f: impl FnOnce(&mut Conditions)) -> Result<()> {
        f(&mut self.0.shared.ways[s].lock().unwrap().conditions);
        self.0.shared.retell();
        Ok(())
    }

    pub(super) fn record_of(&self) -> LinkRecord {
        let [a, b] = self.ends();
        let ways = [self.0.shared.ways[0].lock().unwrap().counts, self.0.shared.ways[1].lock().unwrap().counts];
        LinkRecord { ends: [a.into(), b.into()], ways }
    }
}

/// Latency and jitter together, refused past [`MAX_DELAY`] (or past what
/// a `Duration` holds).
pub(super) fn within_delay(latency: Duration, jitter: Duration) -> Result<()> {
    match latency.checked_add(jitter) {
        Some(d) if d <= MAX_DELAY => Ok(()),
        _ => bail!("a link delays a datagram {} ms at most, latency and jitter together", MAX_DELAY.as_millis()),
    }
}
