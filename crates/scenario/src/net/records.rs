//! What the network kept for the report: its seed and, for each link, what
//! each end sent and what became of it.

use std::fmt;

/// The network as a run left it, for its story and report.
#[derive(Debug, Clone, Default)]
pub struct NetRecord {
    /// The seed its loss and jitter came from.
    pub seed: u64,
    /// Each link: its two ends, and what each way did.
    pub links: Vec<LinkRecord>,
}

/// One link as the run left it.
#[derive(Debug, Clone)]
pub struct LinkRecord {
    /// Its two ends.
    pub ends: [String; 2],
    /// What happened to what each end sent: `ways[0]` is what `ends[0]` sent.
    pub ways: [Counts; 2],
}

/// What happened to the datagrams one end of a link sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Reached the link.
    pub arrived: u64,
    /// Passed on to the other end.
    pub delivered: u64,
    /// Dropped at random: the link's loss.
    pub lost: u64,
    /// Dropped by a partition: arriving while the way was cut, or falling
    /// due while it was.
    pub cut: u64,
    /// Dropped because the way's queue was full.
    pub overflowed: u64,
    /// Dropped because the other end listened nowhere (or at one of the
    /// network's own sockets), or sending it failed.
    pub unreachable: u64,
    /// Dropped because of where it came from: one of the network's own
    /// sockets (it would go round for ever), or, as an answer, anywhere
    /// but the address that end listens at.
    pub refused: u64,
}

impl Counts {
    /// Every datagram that arrived has been delivered or dropped.
    pub fn settled(&self) -> bool {
        self.arrived == self.delivered + self.dropped()
    }

    /// Dropped, for any reason.
    pub fn dropped(&self) -> u64 {
        self.lost + self.cut + self.overflowed + self.unreachable + self.refused
    }
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} arrived, {} delivered, {} lost, {} cut by a partition, {} over the queue, {} unreachable, {} refused",
            self.arrived, self.delivered, self.lost, self.cut, self.overflowed, self.unreachable, self.refused
        )
    }
}
