//! Which pings of the other end's have been answered lately: each challenge
//! once. A ping sent again by someone who saw it go by is never answered again
//! while it is remembered, so it can't make this end send pongs where the
//! sender likes.

use super::probe::Challenge;
use std::collections::VecDeque;

/// How many answered challenges are remembered: more than the pings the
/// other end sends in a try and the keepalives of the quiet time after.
const REMEMBERED: usize = 128;

#[derive(Debug, Default)]
pub(crate) struct Answered(VecDeque<Challenge>);

impl Answered {
    /// Whether `challenge` is answered for the first time: `false` if it
    /// was answered before.
    pub(crate) fn first(&mut self, challenge: Challenge) -> bool {
        if self.0.contains(&challenge) {
            return false;
        }
        if self.0.len() >= REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back(challenge);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_challenge_is_answered_once_while_it_is_remembered() {
        let mut answered = Answered::default();
        let (one, two) = (Challenge([1; 16]), Challenge([2; 16]));
        assert!(answered.first(one) && answered.first(two));
        assert!(!answered.first(one) && !answered.first(two));
        for n in 0..REMEMBERED as u8 {
            answered.first(Challenge([n.wrapping_add(10); 16]));
        }
        assert!(answered.first(one), "the oldest makes way");
    }
}
