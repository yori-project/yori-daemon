//! What a machine's owner wants of one step, and what is known of doing it.

use crate::{Environment, Outcome, PartKey, Reason};
use std::collections::{BTreeMap, BTreeSet};

/// The files may not match what is wanted yet, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// The person asked for it: parts they once took out are wanted again.
    SetUp,
    /// The person asked to take it all out.
    Remove,
    /// The person asked for part of it: what they took out stays out.
    Retry,
    /// Nobody asked just now: an update, or an item that has appeared.
    Refresh,
}

/// What became of a part Yori wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    There,
    /// The person took it out of its file, so it isn't put back.
    TakenOut,
}

/// A part that isn't as wanted, from the last try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub key: PartKey,
    pub reason: Reason,
}

/// An owner's answer about a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    SetUp,
    NotNow,
    Remove,
    /// Try again what failed.
    Retry,
    /// Take these items out and leave them out.
    Undo(BTreeSet<String>),
    /// These items' notices were shown.
    Told(BTreeSet<String>),
}

/// How a step stands, as its machine's owners are told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    NeedsSetup,
    Working,
    Failed,
    /// With `more`, the step can do more than was agreed to, and that was declined.
    SetUp {
        more: bool,
    },
    NotNow,
}

/// What an owner wants of a step. The default is a step nobody answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The highest revision agreed to; 0 for none.
    pub agreed: u32,
    /// The highest revision declined; 0 for none.
    pub declined: u32,
    pub pending: Option<Pending>,
    /// What the one who asked for the pending work said of their own
    /// environment: the work is done with it, whenever that is. Empty when
    /// they said nothing, and with nothing pending.
    pub caller: Environment,
    /// Raised by every answer, so work begun before one never undoes it.
    pub change: u64,
    pub parts: BTreeMap<PartKey, Written>,
    /// Items undone in the app.
    pub removed_items: BTreeSet<String>,
    pub failures: Vec<Failure>,
    /// Items added by themselves that no owner was told about.
    pub untold: BTreeSet<String>,
}

impl Wanted {
    /// Take in an owner's `answer` about the step at `revision`, given by a
    /// `caller` with that environment. After a downgrade, an answer never
    /// lowers what a later revision was given.
    pub fn answer(&mut self, answer: Answer, revision: u32, caller: Environment) {
        self.change += 1;
        match answer {
            Answer::SetUp => {
                self.agreed = self.agreed.max(revision);
                self.removed_items.clear();
                self.ask_for(Pending::SetUp, caller);
            }
            // What was agreed to before stays, and stays up to date.
            Answer::NotNow => self.declined = self.declined.max(revision),
            Answer::Remove => {
                self.agreed = 0;
                self.declined = self.declined.max(revision);
                self.untold.clear();
                self.ask_for(Pending::Remove, caller);
            }
            Answer::Retry => self.ask_again(caller),
            Answer::Undo(items) => {
                self.untold.retain(|item| !items.contains(item));
                self.removed_items.extend(items);
                self.ask_again(caller);
            }
            Answer::Told(items) => self.untold.retain(|item| !items.contains(item)),
        }
    }

    fn ask_for(&mut self, pending: Pending, caller: Environment) {
        self.pending = Some(pending);
        self.caller = caller;
    }

    /// A retry adds nothing to work already asked for, which stays its
    /// caller's.
    fn ask_again(&mut self, caller: Environment) {
        if !matches!(self.pending, Some(Pending::SetUp | Pending::Remove)) {
            self.ask_for(Pending::Retry, caller);
        }
    }

    /// Whether looking again could change anything: nothing is touched for a
    /// step nobody agreed to.
    pub fn is_worth_a_look(&self) -> bool {
        self.pending.is_some() || self.agreed > 0
    }

    /// Take in what work begun at `change` came to. If an answer came
    /// meanwhile, what was written is still known, and the work isn't done.
    pub fn take_in(&mut self, outcome: Outcome, change: u64) {
        self.parts = outcome.parts;
        self.failures = outcome.failures;
        self.untold.extend(outcome.added);
        if outcome.finished && self.change == change {
            self.pending = None;
            self.caller.clear();
        }
    }

    /// The work broke off. Nobody is told it is done: it is still to do, and
    /// stands as failed until it is.
    pub fn broke_off(&mut self) {
        if self.is_worth_a_look() {
            self.pending.get_or_insert(Pending::Refresh);
        }
    }

    /// How the step stands at `revision`, for one that `asks` to be set up,
    /// while it is being worked on or not.
    pub fn standing(&self, revision: u32, asks: bool, working: bool) -> Standing {
        if working {
            return Standing::Working;
        }
        if asks && self.agreed.max(self.declined) < revision {
            return Standing::NeedsSetup;
        }
        if self.pending.is_some() || self.failures.iter().any(|failure| failure.reason.is_failure()) {
            return Standing::Failed;
        }
        if self.agreed > 0 {
            return Standing::SetUp { more: self.agreed < revision };
        }
        Standing::NotNow
    }
}

#[cfg(test)]
mod tests;
