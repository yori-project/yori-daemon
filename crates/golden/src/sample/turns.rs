//! Which variant each enum in a sample takes: every place an enum is
//! found (its position in the value, by field, item and the variants
//! chosen above it) takes its variants in turn, one more each time a
//! sample reaches it, so the samples between them give every place every
//! variant.

use std::collections::BTreeMap;

/// A place in a value: the field, item or entry number at each level,
/// and the variant chosen at each enum above it.
pub(super) type Position = Vec<u32>;

/// The turns each place has taken so far, over all the samples made.
#[derive(Default)]
pub(super) struct Turns {
    taken: BTreeMap<Position, Turn>,
}

/// How many variants a place's enum has, and how many turns it has had.
struct Turn {
    variants: usize,
    taken: usize,
}

impl Turns {
    /// The variant the enum at `position`, of `variants` variants, takes
    /// now: the next of them in turn.
    pub(super) fn next(&mut self, position: &Position, variants: usize) -> usize {
        let turn = self.taken.entry(position.clone()).or_insert(Turn { variants, taken: 0 });
        let variant = turn.taken % turn.variants;
        turn.taken += 1;
        variant
    }

    /// Every place found so far has taken each of its variants.
    pub(super) fn all_taken(&self) -> bool {
        self.taken.values().all(|turn| turn.taken >= turn.variants)
    }
}
