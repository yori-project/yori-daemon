//! When the attempts of one take-over start: after one comes to nothing, the
//! next waits `relay_retry_first`, doubling to `take_over_retry_most` (only
//! `relay_retry_first` when there was no socket to try from); and none
//! starts later than `take_over_least` before the place's deadline, the
//! time the relay keeps it since it last heard this machine. Past that no
//! attempt could be proved in time, and none is made.

use std::time::Duration;
use tokio::time::Instant;
use yori_proto::timers::Table;

pub(crate) struct Schedule {
    first: Duration,
    most: Duration,
    least: Duration,
    /// The wait after the next attempt that comes to nothing.
    next: Duration,
}

/// How an attempt came to nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failed {
    /// The relay couldn't be reached from here.
    Unreached,
    /// There was no socket to reach it from.
    NoSocket,
}

impl Schedule {
    pub(crate) fn new(timers: &Table) -> Schedule {
        let first = timers.relay_retry_first;
        Schedule { first, most: timers.take_over_retry_most, least: timers.take_over_least, next: first }
    }

    /// The latest an attempt may start for a place kept until `deadline`;
    /// `None` when that is before `now`.
    pub(crate) fn latest(&self, now: Instant, deadline: Instant) -> Option<Instant> {
        deadline.checked_sub(self.least).filter(|latest| *latest >= now)
    }

    /// When the next attempt starts, one having come to nothing at `now`
    /// as `failed` says, for a place kept until `deadline`: `None` when no
    /// attempt can start in time.
    pub(crate) fn after(&mut self, failed: Failed, now: Instant, deadline: Instant) -> Option<Instant> {
        let wait = match failed {
            Failed::NoSocket => self.first,
            Failed::Unreached => {
                let wait = self.next;
                self.next = (wait * 2).min(self.most);
                wait
            }
        };
        let latest = self.latest(now, deadline).filter(|latest| *latest > now)?;
        Some((now + wait).min(latest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempts_double_their_wait_to_the_most_and_none_starts_past_the_least_before_the_deadline() {
        let table = Table::REAL;
        let start = Instant::now();
        let deadline = start + Duration::from_secs(30);
        let mut schedule = Schedule::new(&table);
        let mut now = start;
        let mut starts = vec![0];
        while let Some(next) = schedule.after(Failed::Unreached, now, deadline) {
            now = next;
            starts.push((now - start).as_secs());
        }
        // 1, 2, 4, 8, 8, then cut to 28 s: the deadline less `take_over_least`.
        assert_eq!(starts, [0, 1, 3, 7, 15, 23, 28]);
        assert!(schedule.after(Failed::Unreached, deadline - table.take_over_least, deadline).is_none());
    }

    #[test]
    fn with_no_socket_the_next_attempt_comes_soon_whatever_came_before() {
        let table = Table::REAL;
        let start = Instant::now();
        let deadline = start + Duration::from_secs(90);
        let mut schedule = Schedule::new(&table);
        for _ in 0..4 {
            schedule.after(Failed::Unreached, start, deadline);
        }
        let next = schedule.after(Failed::NoSocket, start, deadline).unwrap();
        assert_eq!(next - start, table.relay_retry_first);
    }

    #[test]
    fn no_attempt_starts_once_the_deadline_is_too_near() {
        let table = Table::REAL;
        let now = Instant::now();
        let schedule = Schedule::new(&table);
        assert!(schedule.latest(now, now + table.take_over_least - Duration::from_millis(1)).is_none());
        assert_eq!(schedule.latest(now, now + table.take_over_least), Some(now));
    }
}
