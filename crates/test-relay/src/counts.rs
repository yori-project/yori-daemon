//! A relay's counts, as its counts socket answers them (the relay's README,
//! "Its interface for tests"): one line, every count by name,
//! `name=value`, separated by spaces. A newer relay may say names this
//! doesn't know, which are passed over; one this needs that the relay
//! doesn't say fails the reading, naming it, never a wrong count.

use anyhow::{Context as _, Result, bail};
use std::collections::HashMap;

/// A relay's counts, totals since it started (each as the relay's README
/// says it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub connections: u64,
    pub listening: u64,
    pub dials: u64,
    pub quiet: u64,
    pub ranges: u64,
    pub packets: u64,
    pub bytes: u64,
    pub held: u64,
    pub dropped: u64,
    pub refused: u64,
    pub full: u64,
    pub unproved: u64,
    pub too_fast: u64,
    pub relay_too_fast: u64,
    pub over_share: u64,
    pub unremembered: u64,
    pub relay_unproved: u64,
    pub unproved_ended: u64,
    pub gone_unproved: u64,
    pub quiet_ended: u64,
    pub taken_over: u64,
    pub left: u64,
    pub listener_back: u64,
    pub quiet_ended_for_key: u64,
    pub unknown: u64,
}

impl Counts {
    /// The counts `answer` says: one line, with its newline.
    pub fn parse(answer: &str) -> Result<Counts> {
        let said = named(answer)?;
        let mut missing = Vec::new();
        let mut count = |name: &'static str| {
            said.get(name).copied().unwrap_or_else(|| {
                missing.push(name);
                0
            })
        };
        let counts = Counts {
            connections: count("connections"),
            listening: count("listening"),
            dials: count("dials"),
            quiet: count("quiet"),
            ranges: count("ranges"),
            packets: count("packets"),
            bytes: count("bytes"),
            held: count("held"),
            dropped: count("dropped"),
            refused: count("refused"),
            full: count("full"),
            unproved: count("unproved"),
            too_fast: count("too_fast"),
            relay_too_fast: count("relay_too_fast"),
            over_share: count("over_share"),
            unremembered: count("unremembered"),
            relay_unproved: count("relay_unproved"),
            unproved_ended: count("unproved_ended"),
            gone_unproved: count("gone_unproved"),
            quiet_ended: count("quiet_ended"),
            taken_over: count("taken_over"),
            left: count("left"),
            listener_back: count("listener_back"),
            quiet_ended_for_key: count("quiet_ended_for_key"),
            unknown: count("unknown"),
        };
        if let Some(name) = missing.first() {
            bail!("the relay doesn't say {name}");
        }
        Ok(counts)
    }
}

/// Each `name=value` of `answer`, one line with its newline; a name said
/// twice is refused.
fn named(answer: &str) -> Result<HashMap<&str, u64>> {
    let line = answer.strip_suffix('\n').with_context(|| format!("an answer that isn't one line: {answer:?}"))?;
    let mut said = HashMap::new();
    for pair in line.split(' ') {
        let (name, value) = pair.split_once('=').with_context(|| format!("{pair:?} isn't name=value"))?;
        let value: u64 = value.parse().with_context(|| format!("{name}'s {value:?} isn't a count"))?;
        if said.insert(name, value).is_some() {
            bail!("{name} is said twice in {line:?}");
        }
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::Counts;

    /// Every count today's relay says, each its own value.
    const TODAYS: &str = "connections=1 listening=2 dials=3 quiet=4 ranges=5 packets=6 bytes=7 held=8 dropped=9 \
                          refused=10 full=11 unproved=12 too_fast=13 relay_too_fast=14 over_share=15 unremembered=16 \
                          relay_unproved=17 unproved_ended=18 gone_unproved=19 quiet_ended=20 taken_over=21 left=22 \
                          listener_back=23 quiet_ended_for_key=24 unknown=25";

    #[test]
    fn every_count_is_read_by_its_name() {
        let counts = Counts::parse(&format!("{TODAYS}\n")).unwrap();
        assert_eq!((counts.connections, counts.listening, counts.ranges), (1, 2, 5));
        assert_eq!((counts.taken_over, counts.left, counts.unknown), (21, 22, 25));
    }

    #[test]
    fn a_name_it_does_not_know_is_passed_over_and_one_it_needs_missing_fails_naming_it() {
        let newer = Counts::parse(&format!("{TODAYS} something_new=99\n")).unwrap();
        assert_eq!(newer, Counts::parse(&format!("{TODAYS}\n")).unwrap());
        let without = TODAYS.replace("taken_over=21 ", "");
        let why = Counts::parse(&format!("{without}\n")).unwrap_err();
        assert_eq!(why.to_string(), "the relay doesn't say taken_over");
        assert!(Counts::parse(TODAYS).is_err(), "an answer without its newline");
        assert!(Counts::parse(&format!("{TODAYS} left=1\n")).is_err(), "a name said twice");
        assert!(Counts::parse("connections=many\n").is_err());
    }
}
