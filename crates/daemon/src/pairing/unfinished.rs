//! A window's attempts that reached the exchange and showed no code. The dialer
//! may know the six digits by then, so they are bounded as tries: for each
//! address, so one stranger can't close the window, and for the window, so many
//! addresses can't outnumber that.

use crate::config::PairUnfinished;
use std::collections::BTreeMap;
use yori_net::quic::Source;

/// Those made in a window. An address is the exact one: every machine of an
/// IPv6 network shares its /64, and one of them must not keep out the rest.
/// What bounds the tries is how many there are in all.
pub(super) struct Unfinished {
    most: PairUnfinished,
    from: BTreeMap<Source, u32>,
    in_all: u32,
}

impl Unfinished {
    pub(super) fn of(most: PairUnfinished) -> Unfinished {
        Unfinished { most, from: BTreeMap::new(), in_all: 0 }
    }

    /// Whether `from` made all it may in this window.
    pub(super) fn all_made(&self, from: &Source) -> bool {
        self.from.get(from).is_some_and(|made| *made >= self.most.from_one)
    }

    /// `from` made one: whether the window closes with it.
    pub(super) fn made(&mut self, from: Source) -> bool {
        *self.from.entry(from).or_default() += 1;
        self.in_all += 1;
        self.in_all >= self.most.in_all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(n: u8) -> Source {
        Source::Direct([192, 0, 2, n].into())
    }

    #[test]
    fn one_address_is_kept_out_after_three_and_never_closes_the_window() {
        let mut unfinished = Unfinished::of(PairUnfinished::default());
        for _ in 0..3 {
            assert!(!unfinished.all_made(&address(1)));
            assert!(!unfinished.made(address(1)));
        }
        assert!(unfinished.all_made(&address(1)));
        assert!(!unfinished.all_made(&address(2)), "another address still may");
    }

    #[test]
    fn many_addresses_close_the_window_with_the_tenth() {
        let mut unfinished = Unfinished::of(PairUnfinished::default());
        let closed: Vec<bool> = (1..=10).map(|n| unfinished.made(address(n))).collect();
        assert_eq!(closed.iter().position(|c| *c), Some(9));
    }
}
