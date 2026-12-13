//! Pure region selection for Yori's hosted relays: prefers UDP (QUIC) over
//! TCP fallback, picks the lowest-RTT reachable region, and applies hysteresis
//! so a machine at a midpoint between regions never flaps.

use std::time::Duration;
use yori_net::relay::RelayAddress;
use yori_relay_client::Transport;

/// A candidate must beat the current healthy region by at least this much.
const SWITCH_MIN_SAVINGS: Duration = Duration::from_millis(20);

/// A candidate must also be at least 25% faster (`candidate * 4 <= current * 3`).
const SWITCH_RATIO_NUM: u128 = 3;
const SWITCH_RATIO_DEN: u128 = 4;

/// Reachability and latency measurement for one candidate hosted relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Measured {
    pub relay: RelayAddress,
    pub rtt: Duration,
    pub transport: Transport,
}

/// Choose the best hosted relay from `measured`, sticking with `current` when
/// it is still reachable and no alternative beats it past the hysteresis bar.
pub(crate) fn choose(current: Option<&RelayAddress>, measured: &[Measured]) -> Option<RelayAddress> {
    let best = fastest(measured)?;
    let Some(current_addr) = current else {
        return Some(best.relay.clone());
    };
    let Some(current_seen) = measured.iter().find(|m| &m.relay == current_addr) else {
        // Current region failed the probe: fail over immediately.
        return Some(best.relay.clone());
    };
    if should_switch(current_seen, best) {
        return Some(best.relay.clone());
    }
    Some(current_seen.relay.clone())
}

/// Fastest candidate, preferring UDP (QUIC) over TCP fallback whenever any
/// candidate answered over UDP.
fn fastest(measured: &[Measured]) -> Option<&Measured> {
    let any_udp = measured.iter().any(|m| m.transport == Transport::Udp);
    measured.iter().filter(|m| !any_udp || m.transport == Transport::Udp).min_by_key(|m| m.rtt)
}

/// Whether `best` is enough better than `current` to justify moving the
/// machine's listening slot and notifying connected owners.
fn should_switch(current: &Measured, best: &Measured) -> bool {
    if current.relay == best.relay {
        return false;
    }
    if current.transport == Transport::Tcp && best.transport == Transport::Udp {
        return true;
    }
    let savings = current.rtt.saturating_sub(best.rtt);
    savings >= SWITCH_MIN_SAVINGS
        && best.rtt.as_micros() * SWITCH_RATIO_DEN <= current.rtt.as_micros() * SWITCH_RATIO_NUM
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay(host: &str) -> RelayAddress {
        RelayAddress::parse(host).unwrap()
    }

    fn udp(host: &str, ms: u64) -> Measured {
        Measured { relay: relay(host), rtt: Duration::from_millis(ms), transport: Transport::Udp }
    }

    fn tcp(host: &str, ms: u64) -> Measured {
        Measured { relay: relay(host), rtt: Duration::from_millis(ms), transport: Transport::Tcp }
    }

    #[test]
    fn picks_lowest_rtt_on_initial_selection() {
        let measured = vec![udp("jp.example.org", 15), udp("uk.example.org", 230)];
        assert_eq!(choose(None, &measured), Some(relay("jp.example.org")));
    }

    #[test]
    fn prefers_udp_over_tcp_fallback() {
        let measured = vec![tcp("jp.example.org", 20), udp("uk.example.org", 230)];
        assert_eq!(choose(None, &measured), Some(relay("uk.example.org")));
        assert_eq!(choose(Some(&relay("jp.example.org")), &measured), Some(relay("uk.example.org")));
    }

    #[test]
    fn sticks_to_current_region_within_hysteresis() {
        let jp = relay("jp.example.org");
        // Midpoint (e.g. Dubai): 140 ms vs 125 ms is < 20 ms savings and < 25% faster.
        let midpoint = vec![udp("jp.example.org", 140), udp("uk.example.org", 125)];
        assert_eq!(choose(Some(&jp), &midpoint), Some(jp.clone()));
        // Fast pair: 30 ms vs 15 ms is 50% faster but only 15 ms (< 20 ms savings).
        let both_fast = vec![udp("jp.example.org", 30), udp("uk.example.org", 15)];
        assert_eq!(choose(Some(&jp), &both_fast), Some(jp.clone()));
        // 100 ms vs 78 ms is 22 ms savings (>= 20 ms) but only 22% faster (< 25%).
        let small_ratio = vec![udp("jp.example.org", 100), udp("uk.example.org", 78)];
        assert_eq!(choose(Some(&jp), &small_ratio), Some(jp));
    }

    #[test]
    fn switches_when_flying_between_regions() {
        let jp = relay("jp.example.org");
        let landed_in_uk = vec![udp("jp.example.org", 230), udp("uk.example.org", 14)];
        assert_eq!(choose(Some(&jp), &landed_in_uk), Some(relay("uk.example.org")));
    }

    #[test]
    fn fails_over_immediately_when_current_region_is_unreachable() {
        let jp = relay("jp.example.org");
        let only_uk = vec![udp("uk.example.org", 230)];
        assert_eq!(choose(Some(&jp), &only_uk), Some(relay("uk.example.org")));
    }

    #[test]
    fn returns_none_when_no_region_is_reachable() {
        assert_eq!(choose(Some(&relay("jp.example.org")), &[]), None);
        assert_eq!(choose(None, &[]), None);
    }
}
