//! The client protocol's majors: which this build speaks, and how a
//! range of them is said.

/// A protocol major this build speaks: every release of one works with
/// every other release of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Major {
    /// 0.1.1's protocol, the major before major 1 (numbered 0 where a
    /// number is needed): spoken through the frozen [`legacy`](crate::legacy) types.
    Legacy,
    /// Major 1: Protocol Buffers envelopes.
    One,
}

impl Major {
    /// Its number, as the preamble, its answer and the majors frame say it.
    pub const fn number(self) -> u8 {
        match self {
            Major::Legacy => 0,
            Major::One => 1,
        }
    }

    /// The major numbered `number`, if this build speaks it.
    pub fn numbered(number: u8) -> Option<Major> {
        match number {
            0 => Some(Major::Legacy),
            1 => Some(Major::One),
            _ => None,
        }
    }
}

/// A range of protocol majors, as numbers: what a program speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Majors {
    pub lowest: u8,
    pub highest: u8,
}

/// Every major this build speaks, legacy included.
pub const SPOKEN: Majors = Majors { lowest: Major::Legacy.number(), highest: Major::One.number() };

/// The majors after legacy this build speaks: what its preamble offers
/// and what its daemon answers a preamble from.
pub const SPOKEN_AFTER_LEGACY: Majors = Majors { lowest: Major::One.number(), highest: Major::One.number() };

/// The last release whose daemon speaks legacy alone: every later one
/// answers the preamble.
const LEGACY_ALONE_UNTIL: &str = "0.1.1";

/// Whether a daemon of `release` (`0.1.2`, as its status says it)
/// answers the preamble: a release past the last that spoke legacy
/// alone. One that can't be read as a release is taken as not.
pub fn answers_the_preamble(release: &str) -> bool {
    crate::release::is_newer(release, LEGACY_ALONE_UNTIL)
}

impl Majors {
    /// Whether `major` is one of these.
    pub fn contains(self, major: u8) -> bool {
        (self.lowest..=self.highest).contains(&major)
    }

    /// What `self`, this program's majors, and `other`, another's, make
    /// of each other: the highest major both speak, or, sharing none,
    /// which is older and so the one to update. Two ranges share a major
    /// exactly when they overlap, so overlapping ranges always settle.
    pub fn meet(self, other: Majors) -> Meeting {
        if other.lowest > self.highest {
            return Meeting::Update(Side::This);
        }
        if other.highest < self.lowest {
            return Meeting::Update(Side::Other);
        }
        Meeting::Shared(self.highest.min(other.highest))
    }
}

/// What two programs' majors make of each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meeting {
    /// The highest major both speak.
    Shared(u8),
    /// None shared: the older of the two is to be updated.
    Update(Side),
}

impl std::fmt::Display for Majors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.lowest == self.highest {
            true => write!(f, "protocol major {}", self.lowest),
            false => write!(f, "protocol majors {} to {}", self.lowest, self.highest),
        }
    }
}

/// Of two programs that share no protocol major, the one to update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The one that tells: it is older than the other.
    This,
    /// The one it tells of.
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_shared_major_is_chosen_wherever_the_ranges_overlap() {
        let ours = Majors { lowest: 1, highest: 3 };
        let cases = [((0, 1), 1), ((1, 5), 3), ((2, 2), 2), ((0, 9), 3), ((3, 4), 3)];
        for ((lowest, highest), shared) in cases {
            assert_eq!(ours.meet(Majors { lowest, highest }), Meeting::Shared(shared), "{lowest} to {highest}");
        }
    }

    #[test]
    fn the_older_of_two_with_no_major_shared_is_the_one_to_update() {
        let ours = Majors { lowest: 1, highest: 2 };
        assert_eq!(ours.meet(Majors { lowest: 3, highest: 4 }), Meeting::Update(Side::This));
        assert_eq!(ours.meet(Majors { lowest: 0, highest: 0 }), Meeting::Update(Side::Other));
    }

    #[test]
    fn a_major_is_numbered_as_it_is_said() {
        for major in [Major::Legacy, Major::One] {
            assert_eq!(Major::numbered(major.number()), Some(major));
        }
        assert_eq!(Major::numbered(2), None);
    }
}
