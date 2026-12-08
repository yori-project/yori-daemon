//! What each person has seen of its agent's turns: told
//! to them, kept across restarts, and forgotten for those no longer
//! trusted.

use super::people::Person;
use super::{State, Terminal};
use std::collections::BTreeMap;

impl State {
    /// What each person is told they have seen: what is kept
    /// ([`State::seen`]), never past the turns its listing says, so the
    /// listing never says a turn was seen before it says the turn ended.
    pub(super) fn seen_told(&self) -> BTreeMap<Person, u64> {
        let listed = self.listed_agent.as_ref().map_or(0, |a| a.turn);
        self.seen.iter().map(|(p, t)| (*p, (*t).min(listed))).filter(|(_, t)| *t > 0).collect()
    }
}

impl Terminal {
    /// Connection `id`'s person has seen its agent up to `turn`: kept if it
    /// watches, and that is past what they had seen, never past the turns
    /// counted. Whether that changed it: the caller then keeps it in its record
    /// ([`Terminal::seen_now`]). Only that person's subscriptions are told
    /// ([`Events::terminal`]), and only as far as the turns its listing has
    /// said ([`State::seen_told`]): a client attached hears a turn end before
    /// the listing says it (at most [`TITLE_EVERY`] later), and what it saw
    /// then is kept, told once the listing has the turn. So what anyone is told
    /// changes at most ten times a second, as the listing does.
    pub fn seen(&self, id: u64, turn: u64) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(person) = state.person(id) else { return false };
        let turn = turn.min(state.agent.status(false).turn);
        let had = state.seen.get(&person).copied().unwrap_or(0);
        if turn <= had {
            return false;
        }
        state.seen.insert(person, turn);
        self.publish(&state);
        true
    }

    /// The turns its agent has counted and each person's seen turn, now:
    /// what its record keeps.
    pub fn seen_now(&self) -> (u64, BTreeMap<Person, u64>) {
        let state = self.state.lock().unwrap();
        (state.agent.status(false).turn, state.seen.clone())
    }

    /// What its record kept (after a restart or a crash): the turns its
    /// agent had counted then, which its turns count on from if it lost
    /// count (a crash keeps no status records), and each person's seen
    /// turn, never past the turns counted.
    pub fn restore_seen(&self, turns: u64, seen: BTreeMap<Person, u64>) {
        let mut state = self.state.lock().unwrap();
        state.agent.count_on_from(turns);
        let turns = state.agent.status(false).turn;
        state.seen = seen.into_iter().map(|(p, t)| (p, t.min(turns))).filter(|(_, t)| *t > 0).collect();
        state.listed_agent = state.agent.info();
        self.publish(&state);
    }

    /// Forget the seen turns of every person `keep` says no (one no longer
    /// trusted). Whether that changed them.
    pub fn forget_seen(&self, keep: impl Fn(&Person) -> bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let before = state.seen.len();
        state.seen.retain(|p, _| keep(p));
        if state.seen.len() == before {
            return false;
        }
        self.publish(&state);
        true
    }
}
