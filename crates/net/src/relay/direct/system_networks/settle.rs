//! When an interface whose network changed is settled: once it has kept one
//! fingerprint for `network_quiet` and has a gateway, or `network_settle` has
//! passed since the first change that unsettled it, later changes not
//! restarting that; and never before its gap after it last settled is over. The
//! gap is `network_settle` after a change that came alone, and doubles for each
//! that came within it, up to [`BACKED_OFF`] times `network_settle`: a carrier
//! that keeps flapping still ends an epoch at every look, but a new epoch's
//! sockets are bound, and the relay taken over, at most every 8 s.

use std::time::{Duration, Instant};

/// The longest gap, as a multiple of `network_settle`.
const BACKED_OFF: u32 = 4;

/// How long settling waits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waits {
    /// `network_quiet`.
    pub quiet: Duration,
    /// `network_settle`.
    pub settle: Duration,
}

/// One interface's settling.
#[derive(Clone, Debug)]
pub(crate) struct Settling {
    /// Since when it has been unsettled, by the first change that made it
    /// so; `None` while settled.
    unsettled_since: Option<Instant>,
    /// When it last settled, and the gap after that.
    last: Option<(Instant, Duration)>,
}

impl Settling {
    /// Settled, as an interface the first look finds: nothing changed.
    pub(crate) fn settled() -> Settling {
        Settling { unsettled_since: None, last: None }
    }

    /// Unsettled from `now`, as a new interface is.
    pub(crate) fn unsettled(now: Instant) -> Settling {
        Settling { unsettled_since: Some(now), last: None }
    }

    pub(crate) fn is_settled(&self) -> bool {
        self.unsettled_since.is_none()
    }

    /// Its network changed at `now`: unsettled, from now unless it was
    /// already.
    pub(crate) fn changed(&mut self, now: Instant) {
        self.unsettled_since.get_or_insert(now);
    }

    /// When it settles, if it is unsettled, having kept one fingerprint
    /// since `kept_since` and having a gateway or not.
    pub(crate) fn due(&self, kept_since: Instant, has_gateway: bool, waits: Waits) -> Option<Instant> {
        let since = self.unsettled_since?;
        let most = since + waits.settle;
        let ready = if has_gateway { (kept_since + waits.quiet).min(most) } else { most };
        Some(self.last.map_or(ready, |(at, gap)| ready.max(at + gap)))
    }

    /// Settle it if it is due by `now`: whether it did.
    pub(crate) fn settles(&mut self, now: Instant, kept_since: Instant, has_gateway: bool, waits: Waits) -> bool {
        let (Some(since), Some(due)) = (self.unsettled_since, self.due(kept_since, has_gateway, waits)) else {
            return false;
        };
        if now < due {
            return false;
        }
        let gap = match self.last {
            Some((at, gap)) if since < at + gap => (gap * 2).min(waits.settle * BACKED_OFF),
            _ => waits.settle,
        };
        (self.unsettled_since, self.last) = (None, Some((now, gap)));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAITS: Waits = Waits { quiet: Duration::from_millis(500), settle: Duration::from_secs(2) };

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn with_a_gateway_it_settles_once_quiet_and_without_one_once_its_most_has_passed() {
        let start = Instant::now();
        let settling = Settling::unsettled(start);
        assert_eq!(settling.due(at(start, 300), true, WAITS), Some(at(start, 800)));
        assert_eq!(settling.due(at(start, 300), false, WAITS), Some(at(start, 2000)));
    }

    #[test]
    fn the_most_runs_from_the_first_change_not_the_last() {
        let start = Instant::now();
        let mut settling = Settling::unsettled(start);
        // Changes keep coming every 300 ms: never quiet, settled at 2 s.
        for ms in (300..2000).step_by(300) {
            settling.changed(at(start, ms));
            assert!(!settling.settles(at(start, ms), at(start, ms), true, WAITS), "settled at {ms} ms");
        }
        assert!(settling.settles(at(start, 2000), at(start, 1800), true, WAITS));
    }

    #[test]
    fn a_flapping_carrier_is_settled_less_and_less_often_down_to_eight_seconds() {
        let start = Instant::now();
        let mut settling = Settling::unsettled(start);
        let mut settled = Vec::new();
        // A change every 250 ms, for a minute, each look seeing it.
        for ms in (0..60_000).step_by(250) {
            let now = at(start, ms);
            settling.changed(now);
            if settling.settles(now, now, true, WAITS) {
                settled.push(ms);
            }
        }
        // The first after its gap of 2 s and the change a look later; then
        // gaps of 4 s and 8 s, and 8 s from then on.
        let gaps: Vec<u64> = settled.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!(&gaps[..3], [2250, 4000, 8000], "{settled:?}");
        assert!(gaps[3..].iter().all(|gap| *gap == 8000), "{gaps:?}");
    }

    #[test]
    fn a_change_once_the_gap_is_over_ends_the_backing_off() {
        let start = Instant::now();
        let mut settling = Settling::unsettled(start);
        assert!(settling.settles(at(start, 2000), start, false, WAITS));
        settling.changed(at(start, 2500));
        assert!(settling.settles(at(start, 4500), at(start, 2500), false, WAITS), "after the gap of 2 s");
        // Long after: a change alone, the gap back to 2 s.
        settling.changed(at(start, 60_000));
        assert!(settling.settles(at(start, 62_000), at(start, 60_000), false, WAITS));
        settling.changed(at(start, 62_100));
        assert_eq!(
            settling.due(at(start, 62_100), false, WAITS),
            Some(at(start, 64_100)),
            "its own most, past the gap"
        );
        assert!(settling.settles(at(start, 64_100), at(start, 62_100), false, WAITS));
        settling.changed(at(start, 64_200));
        assert_eq!(settling.due(at(start, 64_200), true, WAITS), Some(at(start, 68_100)), "a gap of 4 s");
    }
}
