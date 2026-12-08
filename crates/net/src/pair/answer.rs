//! One side's own answer to the confirmation ([`super::confirm`]).

/// One side's own answer to the confirmation: what its person said, or
/// that it gives up without answering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Its person said yes, or no.
    Said(bool),
    /// It can't go on, for a reason its caller tells the other end (a
    /// join whose invite ended meanwhile): nothing is sent for it here.
    GaveUp,
}

impl From<bool> for Answer {
    fn from(yes: bool) -> Answer {
        Answer::Said(yes)
    }
}
