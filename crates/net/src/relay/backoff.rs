//! How long a listener waits before it tries its relay again:
//! [`Table::relay_retry_first`] after the first loss or failure, twice as long
//! after each one more, up to [`Table::relay_retry_most`]. The waits start
//! again only after a connection that lasted [`Table::relay_stable`]: a relay
//! that takes a listener and drops it moments later is tried no faster than one
//! that can't be reached.

use std::time::Duration;
use tokio::sync::watch;
use yori_proto::timers::Table;

/// Once an attempt `wait` after the `last` is due, but no more than
/// `take_over_retry_most` after it while `waits` says a session waits
/// for the relay, a session that starts
/// waiting (`changes` says so) bringing it forward. `false`: `changes` is
/// over, and so is what waits.
pub(super) async fn due<T>(
    last: tokio::time::Instant,
    wait: Duration,
    waits: impl Fn() -> bool,
    changes: &mut watch::Receiver<T>,
) -> bool {
    loop {
        let most = yori_proto::timers::get().take_over_retry_most;
        changes.borrow_and_update();
        let wait = if waits() { wait.min(most) } else { wait };
        tokio::select! {
            () = tokio::time::sleep_until(last + wait) => return true,
            changed = changes.changed() => if changed.is_err() { return false },
        }
    }
}

pub(super) struct Backoff {
    first: Duration,
    most: Duration,
    stable: Duration,
    /// The wait before the next try.
    next: Duration,
}

impl Backoff {
    pub(super) fn new(timers: &Table) -> Backoff {
        let first = timers.relay_retry_first;
        Backoff { first, most: timers.relay_retry_most, stable: timers.relay_stable, next: first }
    }

    /// The relay couldn't be listened at: how long to wait before the
    /// next try.
    pub(super) fn after_failure(&mut self) -> Duration {
        let wait = self.next;
        self.next = (wait * 2).min(self.most);
        wait
    }

    /// A connection to the relay that lasted `lasted` was lost: how long
    /// to wait before the next try.
    pub(super) fn after_loss(&mut self, lasted: Duration) -> Duration {
        if lasted >= self.stable {
            self.next = self.first;
        }
        self.after_failure()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn after_three_minutes_away_a_session_that_starts_waiting_brings_the_next_try_to_eight_seconds() {
        let table = yori_proto::timers::get();
        let (say, mut changes) = watch::channel(0u64);
        let waiting = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Three minutes of failures: the waits are at their longest.
        let mut backoff = Backoff::new(table);
        let wait = (0..10).map(|_| backoff.after_failure()).last().unwrap();
        assert_eq!(wait, table.relay_retry_most);
        let last = tokio::time::Instant::now();
        let flag = waiting.clone();
        let waits = move || flag.load(std::sync::atomic::Ordering::Relaxed);
        let starting = async {
            tokio::time::sleep(Duration::from_secs(20)).await;
            waiting.store(true, std::sync::atomic::Ordering::Relaxed);
            say.send_replace(1);
        };
        let (due, ()) = tokio::join!(due(last, wait, waits, &mut changes), starting);
        assert!(due);
        // Past the eight seconds since the last try already: at once.
        assert_eq!(last.elapsed(), Duration::from_secs(20));
    }

    #[tokio::test(start_paused = true)]
    async fn while_a_session_waits_the_next_try_is_eight_seconds_after_the_last_at_most() {
        let table = yori_proto::timers::get();
        let (_say, mut changes) = watch::channel(0u64);
        let last = tokio::time::Instant::now();
        assert!(due(last, table.relay_retry_most, || true, &mut changes).await);
        assert_eq!(last.elapsed(), table.take_over_retry_most);
    }

    #[test]
    fn each_wait_is_twice_the_last_up_to_the_most_on_either_table() {
        for table in [Table::REAL, Table::SHORT] {
            let mut backoff = Backoff::new(&table);
            let mut expected = table.relay_retry_first;
            let mut waits = 0;
            while expected < table.relay_retry_most {
                assert_eq!(backoff.after_failure(), expected);
                expected *= 2;
                waits += 1;
            }
            assert!(waits >= 3, "the table's waits leave nothing to double: {table:?}");
            // From then on it is the most, however many more fail.
            for _ in 0..3 {
                assert_eq!(backoff.after_failure(), table.relay_retry_most);
            }
        }
        // The real ones: 1 s doubling to 60 s.
        let mut real = Backoff::new(&Table::REAL);
        let waits: Vec<u64> = (0..8).map(|_| real.after_failure().as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
    }

    #[test]
    fn the_waits_start_again_only_after_a_connection_that_lasted() {
        let table = Table::SHORT;
        let mut backoff = Backoff::new(&table);
        let first = table.relay_retry_first;
        assert_eq!(backoff.after_failure(), first);
        // Listened at, and lost moments later: the waits go on growing.
        assert_eq!(backoff.after_loss(Duration::ZERO), first * 2);
        assert_eq!(backoff.after_loss(table.relay_stable - Duration::from_millis(1)), first * 4);
        // Lost after it had worked: from the first again.
        assert_eq!(backoff.after_loss(table.relay_stable), first);
        assert_eq!(backoff.after_failure(), first * 2);
    }
}
