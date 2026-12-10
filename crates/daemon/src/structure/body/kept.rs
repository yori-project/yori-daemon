//! What the structure file keeps as it was read and this release neither
//! shows nor changes: each session's kept tabs and the machine's kept
//! pinned items, written back in their places, and the ids, terminals and
//! paths they hold, which no edit may take.

use crate::wire::yori::files::m1::structure_file::{self as body, part_kind, pinned_kind};
use std::collections::BTreeSet;

/// A session's tabs kept as they were read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptTabs {
    /// Those this release writes back: each as read, but for its parts it
    /// doesn't understand, which the keeping helpers write back.
    tabs: Placed<body::Tab>,
    /// Every id the kept tabs hold, theirs and their parts'.
    ids: BTreeSet<u64>,
    /// Every terminal their panes show, where this release can read it.
    terminals: BTreeSet<u64>,
    /// The session's own entry is one this release doesn't understand:
    /// the keeping helpers write it back whole, so nothing of the session
    /// is written here, and its tabs can't be changed.
    whole: bool,
    /// How many tabs are kept, whichever way: the session's listing says
    /// so, since none of them is shown.
    unseen: usize,
}

impl KeptTabs {
    /// Nothing kept.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && !self.whole
    }

    /// Whether a kept tab holds `id`, as a tab's, a pane's or a split's.
    pub fn holds(&self, id: u64) -> bool {
        self.ids.contains(&id)
    }

    /// Whether a kept tab shows `terminal`.
    pub fn shows(&self, terminal: u64) -> bool {
        self.terminals.contains(&terminal)
    }

    /// Whether the session's entry is kept whole, so its tabs can't be
    /// changed.
    pub fn whole(&self) -> bool {
        self.whole
    }

    /// How many tabs are kept unseen.
    pub fn unseen(&self) -> usize {
        self.unseen
    }

    /// The tabs of a session whose own entry is kept whole: held, none
    /// written here. Counted one at least: a later release may keep its
    /// tabs where this build can't read them, and the entry is unseen
    /// still.
    pub(crate) fn of_whole(tabs: &[body::Tab]) -> KeptTabs {
        let mut kept = KeptTabs { whole: true, unseen: tabs.len().max(1), ..KeptTabs::default() };
        tabs.iter().for_each(|tab| kept.hold(tab));
        kept
    }

    /// A tab read, `id`, in the order read: a kept tab goes back by where
    /// it was among these.
    pub(super) fn read(&mut self, id: u64) {
        self.tabs.read(id);
    }

    /// A tab the keeping helpers keep whole, and write back: what it holds
    /// is taken.
    pub(super) fn keep_whole(&mut self, tab: &body::Tab) {
        self.hold(tab);
        self.unseen += 1;
    }

    /// What `tab` holds is taken.
    pub(super) fn hold(&mut self, tab: &body::Tab) {
        self.ids.insert(tab.id);
        for part in &tab.parts {
            self.ids.insert(part.id);
            if let Some(part_kind::Kind::Pane(pane)) = part.kind.as_ref().and_then(|kind| kind.kind.as_ref()) {
                self.terminals.insert(pane.terminal);
            }
        }
    }

    /// The tab read last, `tab`, kept: written back here, in its place.
    pub(super) fn keep(&mut self, tab: body::Tab) {
        self.hold(&tab);
        self.tabs.keep(tab);
        self.unseen += 1;
    }

    /// `shown`, the tabs this release writes, with the kept ones in their
    /// places.
    pub(super) fn placed(&self, shown: Vec<body::Tab>) -> Vec<body::Tab> {
        self.tabs.placed(shown, |tab| tab.id)
    }
}

/// The machine's pinned items kept as they were read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptPins {
    /// Those this release writes back.
    items: Placed<body::Pinned>,
    /// Every id the kept items hold.
    ids: BTreeSet<u64>,
    /// Every path their folders pin, where this release can read it.
    paths: BTreeSet<String>,
    /// How many of them a person would see as an item of their own in
    /// "Pinned" (one at the top, a group with its pins, or a pin in no item
    /// there): the pins say so, since none of them is shown.
    unseen: usize,
}

impl KeptPins {
    /// Whether a kept item has `id`.
    pub fn holds(&self, id: u64) -> bool {
        self.ids.contains(&id)
    }

    /// Whether a kept item pins `path`.
    pub fn pins(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    /// How many items of their own are kept unseen.
    pub fn unseen(&self) -> usize {
        self.unseen
    }

    /// One more item of its own is kept unseen.
    pub(super) fn count_unseen(&mut self) {
        self.unseen += 1;
    }

    /// An item read, `id`, in the order read: a kept item goes back by
    /// where it was among these.
    pub(super) fn read(&mut self, id: u64) {
        self.items.read(id);
    }

    /// What `item` holds is taken: an item the keeping helpers keep whole.
    pub(super) fn hold(&mut self, item: &body::Pinned) {
        self.ids.insert(item.id);
        if let Some(pinned_kind::Kind::Folder(folder)) = item.kind.as_ref().and_then(|kind| kind.kind.as_ref()) {
            self.paths.insert(folder.path.clone());
        }
    }

    /// The item read last, `item`, kept: written back here, in its place.
    pub(super) fn keep(&mut self, item: body::Pinned) {
        self.hold(&item);
        self.items.keep(item);
    }

    /// `shown`, the items this release writes, with the kept ones in their
    /// places.
    pub(super) fn placed(&self, shown: Vec<body::Pinned>) -> Vec<body::Pinned> {
        self.items.placed(shown, |item| item.id)
    }
}

/// Items kept as read, and every item's id in the order read: each kept
/// one goes back after the item it followed, or the nearest earlier one
/// still there, else first, as the keeping helpers place what they keep
/// whole, so the two agree.
#[derive(Debug, Clone)]
struct Placed<T> {
    read: Vec<u64>,
    /// Each kept item, after how many items it was read.
    kept: Vec<(usize, T)>,
}

/// Two are alike when they keep alike and would place alike: the ids read
/// after the last kept item place nothing.
impl<T: PartialEq> PartialEq for Placed<T> {
    fn eq(&self, other: &Placed<T>) -> bool {
        self.kept == other.kept && self.placing() == other.placing()
    }
}

impl<T> Default for Placed<T> {
    fn default() -> Placed<T> {
        Placed { read: Vec::new(), kept: Vec::new() }
    }
}

impl<T> Placed<T> {
    /// The ids read before the last kept item: all that places any.
    fn placing(&self) -> &[u64] {
        &self.read[..self.kept.last().map_or(0, |(at, _)| *at)]
    }
}

impl<T: Clone> Placed<T> {
    fn read(&mut self, id: u64) {
        self.read.push(id);
    }

    /// The item read last, kept.
    fn keep(&mut self, item: T) {
        self.kept.push((self.read.len().saturating_sub(1), item));
    }

    fn placed(&self, mut written: Vec<T>, id: impl Fn(&T) -> u64) -> Vec<T> {
        for (at, item) in &self.kept {
            let earlier = self.read[..*at].iter().rev();
            let after = earlier.into_iter().find_map(|before| written.iter().position(|w| id(w) == *before));
            written.insert(after.map_or(0, |after| after + 1), item.clone());
        }
        written
    }
}
