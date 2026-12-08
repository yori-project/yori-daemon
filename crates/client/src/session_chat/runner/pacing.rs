//! When a runner asks again what the session's machine refused as passing:
//! `NotKept` says the change didn't happen, and the machine tells the chat's
//! watches when it may be asked again (`ChatAgain`). Until then a refused kind
//! of request isn't asked; after it, at most once a second, doubling to once a
//! minute while each try is refused again. The wait of one kind resets only
//! when that same kind is answered without a passing refusal, so a kind that
//! keeps failing never spins on another's success. Deciding only: the runner
//! says when it asked and what it heard.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// A kind of request a runner asks again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// A message sealed again, posted again, or a piece of history.
    Post,
    /// A commit this home built: a change, an add, and the key package an
    /// add takes.
    Commit,
    /// This home's key packages, given.
    KeyPackages,
    /// That this home can't follow the chat.
    Report,
    /// The chat this home made, to be opened.
    Open,
}

/// Whether a kind may be asked now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum May {
    Ask,
    /// Not before then.
    From(Instant),
    /// Not until the machine says it may be (`ChatAgain`), or the next
    /// connection begins.
    NotYet,
}

/// The kinds refused as passing, and how each is paced.
#[derive(Debug, Default)]
pub(super) struct Pacing {
    refused: BTreeMap<Kind, Pace>,
}

#[derive(Debug, Clone, Copy)]
struct Pace {
    /// When it was last asked, and refused.
    asked: Instant,
    /// How long after that it may be asked again.
    wait: Duration,
    /// The machine said it may be asked again since.
    told_again: bool,
}

impl Pacing {
    /// `kind` was asked at `asked` and refused as passing: not asked again
    /// until the machine says so, and then twice as long after this as
    /// after the try before, if that was refused too.
    pub fn refused(&mut self, kind: Kind, asked: Instant) {
        let timers = yori_proto::timers::get();
        let wait = match self.refused.get(&kind) {
            Some(pace) => (pace.wait * 2).min(timers.chat_again_most),
            None => timers.chat_again_first,
        };
        self.refused.insert(kind, Pace { asked, wait, told_again: false });
    }

    /// `kind` was answered without a passing refusal: it is asked freely,
    /// and its wait starts over.
    pub fn answered(&mut self, kind: Kind) {
        self.refused.remove(&kind);
    }

    /// The machine says what was refused may be asked again, or a new
    /// connection began.
    pub fn again(&mut self) {
        self.refused.values_mut().for_each(|pace| pace.told_again = true);
    }

    /// Whether `kind` may be asked at `now`.
    pub fn may(&self, kind: Kind, now: Instant) -> May {
        match self.refused.get(&kind) {
            None => May::Ask,
            Some(pace) if !pace.told_again => May::NotYet,
            Some(pace) if now >= pace.asked + pace.wait => May::Ask,
            Some(pace) => May::From(pace.asked + pace.wait),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, May, Pacing};
    use std::time::Instant;

    #[test]
    fn a_refused_kind_waits_for_the_machines_word_then_a_second_doubling_to_a_minute() {
        let timers = yori_proto::timers::get();
        let (first, most) = (timers.chat_again_first, timers.chat_again_most);
        let start = Instant::now();
        let mut pacing = Pacing::default();
        assert_eq!(pacing.may(Kind::Commit, start), May::Ask);
        pacing.refused(Kind::Commit, start);
        assert_eq!(pacing.may(Kind::Commit, start + most * 2), May::NotYet, "never on a guess");
        pacing.again();
        assert_eq!(pacing.may(Kind::Commit, start), May::From(start + first));
        assert_eq!(pacing.may(Kind::Commit, start + first), May::Ask);
        // Refused again: told again, it waits twice as long, at most the most.
        let mut asked = start + first;
        let mut wait = first;
        for _ in 0..12 {
            pacing.refused(Kind::Commit, asked);
            pacing.again();
            wait = (wait * 2).min(most);
            assert_eq!(pacing.may(Kind::Commit, asked), May::From(asked + wait));
            asked += wait;
        }
        assert_eq!(wait, most);
    }

    #[test]
    fn only_the_same_kind_answered_starts_its_wait_over() {
        let start = Instant::now();
        let first = yori_proto::timers::get().chat_again_first;
        let mut pacing = Pacing::default();
        pacing.refused(Kind::KeyPackages, start);
        pacing.refused(Kind::KeyPackages, start);
        pacing.answered(Kind::Post);
        pacing.again();
        assert_eq!(pacing.may(Kind::KeyPackages, start), May::From(start + first * 2), "another kind's success");
        assert_eq!(pacing.may(Kind::Post, start), May::Ask);
        pacing.answered(Kind::KeyPackages);
        pacing.refused(Kind::KeyPackages, start);
        pacing.again();
        assert_eq!(pacing.may(Kind::KeyPackages, start), May::From(start + first));
    }
}
