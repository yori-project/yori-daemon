//! Making a step's parts match what is wanted.

use crate::{Failure, Item, PartKey, PartSpec, Parts, Pending, Presence, Reason, Wanted, Written};
use std::collections::{BTreeMap, BTreeSet};

/// What one run came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub parts: BTreeMap<PartKey, Written>,
    pub failures: Vec<Failure>,
    /// Items set up without anyone asking just now.
    pub added: BTreeSet<String>,
    /// Every part was tried: false when it was told to stop.
    pub finished: bool,
}

/// Make the parts of `items`, what the step covers here now, match `wanted`.
/// `stop` is asked before each part.
pub fn reconcile(step: &dyn Parts, items: &[Item], wanted: &Wanted, stop: &dyn Fn() -> bool) -> Outcome {
    let mut run = Run {
        step,
        wanted,
        stop,
        outcome: Outcome { parts: wanted.parts.clone(), failures: Vec::new(), added: BTreeSet::new(), finished: true },
    };
    if wanted.agreed == 0 {
        if wanted.pending.is_some() {
            run.take_out_all(|_| true, items);
        }
        return run.outcome;
    }
    run.forget_uninstalled();
    if wanted.pending == Some(Pending::SetUp) {
        run.outcome.parts.retain(|key, written| *written == Written::There || !step.knows(key));
    }
    run.take_out_all(|item| wanted.removed_items.contains(item), items);
    for item in items.iter().filter(|item| !wanted.removed_items.contains(&item.id)) {
        run.set_up(item);
    }
    run.outcome
}

struct Run<'a> {
    step: &'a dyn Parts,
    wanted: &'a Wanted,
    stop: &'a dyn Fn() -> bool,
    outcome: Outcome,
}

impl Run<'_> {
    /// Take out every part of the items `chosen` picks: where Yori wrote it,
    /// and where its agent keeps it now, which an earlier release may have
    /// written without a record.
    fn take_out_all(&mut self, chosen: impl Fn(&str) -> bool, items: &[Item]) {
        let recorded = self.outcome.parts.keys().cloned();
        let current = items.iter().flat_map(|item| &item.parts).map(|part| part.key.clone());
        let keys: BTreeSet<PartKey> =
            recorded.chain(current).filter(|key| chosen(&key.item) && self.step.knows(key)).collect();
        for key in keys {
            if self.stopped() {
                return;
            }
            match self.step.take_out(&key) {
                Err(reason) if reason.is_failure() => self.outcome.failures.push(Failure { key, reason }),
                // File has comments we won't rewrite: leave the record intact.
                Err(crate::Reason::HasComments) => {}
                // Gone, or never Yori's.
                _ => {
                    self.outcome.parts.remove(&key);
                }
            }
        }
    }

    /// Forget what was written for an agent that is gone since, so it is set up
    /// as a new one if it comes back. What the person took out stays known.
    fn forget_uninstalled(&mut self) {
        let step = self.step;
        self.outcome.parts.retain(|key, written| {
            *written == Written::TakenOut || !step.knows(key) || step.look(key) != Ok(Presence::Uninstalled)
        });
    }

    fn set_up(&mut self, item: &Item) {
        let before = self.outcome.parts.keys().any(|key| key.item == item.id);
        let mut wrote = false;
        // All looked at before any is written: writing one part may make the
        // file or folder another is missed in.
        let agreed = item.parts.iter().filter(|part| part.since <= self.wanted.agreed);
        let looked: Vec<_> = agreed.map(|part| (part, self.was_taken_out(&part.key))).collect();
        for (part, taken_out) in looked {
            if self.stopped() {
                return;
            }
            match self.bring_up_to_date(part, taken_out) {
                Ok(now) => {
                    wrote |= now == Written::There;
                    self.outcome.parts.insert(part.key.clone(), now);
                }
                Err(reason) => self.outcome.failures.push(Failure { key: part.key.clone(), reason }),
            }
        }
        if wrote && !before && self.wanted.pending.is_none_or(|why| why == Pending::Refresh) {
            self.outcome.added.insert(item.id.clone());
        }
    }

    fn bring_up_to_date(&self, part: &PartSpec, taken_out: Result<bool, Reason>) -> Result<Written, Reason> {
        if taken_out? {
            return Ok(Written::TakenOut);
        }
        self.step.write(&part.key, self.wanted.agreed)?;
        Ok(Written::There)
    }

    /// Whether the person took this part out, here or in the folder its agent
    /// used before, by an entry or by the whole file.
    fn was_taken_out(&self, key: &PartKey) -> Result<bool, Reason> {
        match self.outcome.parts.get(key) {
            Some(Written::TakenOut) => Ok(true),
            Some(Written::There) if self.wanted.pending == Some(Pending::SetUp) => Ok(false),
            Some(Written::There) => Ok(self.step.look(key)? != Presence::Ours),
            None => Ok(self.outcome.parts.iter().any(|(other, written)| {
                *written == Written::TakenOut && other.item == key.item && other.part == key.part
            })),
        }
    }

    fn stopped(&mut self) -> bool {
        let stop = (self.stop)();
        self.outcome.finished &= !stop;
        stop
    }
}

#[cfg(test)]
mod tests;
