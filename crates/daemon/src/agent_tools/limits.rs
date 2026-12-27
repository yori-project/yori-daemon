//! One bucket per terminal across connections, and one shared by the machine.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const TERMINAL: u32 = 4;
const MACHINE: u32 = 16;
const REFILL: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(super) struct Limits {
    machine: Option<Bucket>,
    terminals: BTreeMap<u64, Bucket>,
}

impl Limits {
    pub(super) fn take(&mut self, terminal: Option<u64>, now: Instant) -> bool {
        let machine = self.machine.get_or_insert_with(|| Bucket::full(now));
        if !machine.ready(now, MACHINE) {
            return false;
        }
        self.terminals.retain(|_, b| now.duration_since(b.last) < REFILL);
        if let Some(id) = terminal {
            let bucket = self.terminals.entry(id).or_insert_with(|| Bucket::full(now));
            if !bucket.ready(now, TERMINAL) {
                return false;
            }
            bucket.credit -= REFILL / TERMINAL;
        }
        machine.credit -= REFILL / MACHINE;
        true
    }
}

// Credit is time, so partial refills survive a succession of short waits.
struct Bucket {
    last: Instant,
    credit: Duration,
}

impl Bucket {
    fn full(now: Instant) -> Self {
        Self { last: now, credit: REFILL }
    }
    fn ready(&mut self, now: Instant, count: u32) -> bool {
        self.credit = (self.credit + now.duration_since(self.last)).min(REFILL);
        self.last = now;
        self.credit >= REFILL / count
    }
}

#[test]
fn helpers_share_the_machine_limit_and_time_replenishes_both() {
    let mut limits = Limits::default();
    let now = Instant::now();
    for id in 0..MACHINE / TERMINAL {
        for _ in 0..TERMINAL {
            assert!(limits.take(Some(id.into()), now));
        }
        assert!(!limits.take(Some(id.into()), now));
    }
    assert!(!limits.take(None, now));
    assert!(!limits.take(Some(100), now));
    assert!(limits.take(None, now + REFILL / MACHINE));
    assert!(limits.take(Some(0), now + REFILL / TERMINAL));
    assert!(limits.take(None, now + 2 * REFILL));
    assert!(limits.terminals.is_empty());
}
