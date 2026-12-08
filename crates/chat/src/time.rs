//! Time, given in: nothing in this crate reads the system clock.

use mls_rs::time::MlsTime;

/// A moment by some device's clock: milliseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(u64);

impl Time {
    pub fn from_unix_millis(millis: u64) -> Time {
        Time(millis)
    }

    pub fn unix_millis(self) -> u64 {
        self.0
    }

    /// As MLS counts it, in whole seconds: what key package lifetimes are
    /// checked against.
    pub(crate) fn mls(self) -> MlsTime {
        MlsTime::from(self.0 / MILLIS_IN_SECOND)
    }
}

const MILLIS_IN_SECOND: u64 = 1000;

/// The clock a home or a relay was given: what a message's time is read
/// from, and what key package lifetimes are checked against.
pub trait Clock: Send + Sync {
    fn now(&self) -> Time;
}
