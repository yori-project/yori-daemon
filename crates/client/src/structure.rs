//! The structure documents as the app sees them: each
//! session's tabs and splits ([`Structure`], in [`crate::Session`]), kept
//! by its machine's daemon, and each machine's pins and groups ([`Pins`],
//! [`crate::Client::pins`]), for an Owner of that machine only.
//!
//! The daemon orders edits ([`Arrange`], [`PinEdit`]): an edit names ids,
//! never positions, and one that no longer fits (a pane someone just
//! closed) is refused with the daemon's reason. Ids are chosen by the app
//! that makes a tab, a pane, a split, a pin or a group (`fresh()`), so it
//! can draw its edit at once and know it again in the daemon's change.
//! Nobody's focus, zoom or scroll is in a structure: those stay on each
//! device.

use crate::TerminalId;
use std::fmt;
use std::path::PathBuf;

macro_rules! number_id {
    ($(#[$doc:meta])* $id:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $id(pub(crate) u64);

        impl $id {
            /// A new one, for an edit that makes it: random, never given
            /// twice in practice (the daemon refuses one already used).
            pub fn fresh() -> $id {
                $id(yori_proto::structure::fresh_id())
            }

            /// Read back what [`fmt::Display`] wrote (`#` and 16 hex
            /// digits), say from a file of this device's own.
            pub fn parse(text: &str) -> Option<$id> {
                yori_proto::parse_id(text).filter(|id| *id != 0).map($id)
            }
        }

        impl fmt::Display for $id {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&yori_proto::id_address(self.0))
            }
        }
    };
}

number_id!(
    /// Which tab of a session, for its life.
    TabId
);
number_id!(
    /// Which pane of a session's tabs, for its life.
    PaneId
);
number_id!(
    /// Which split of a session's tabs, for its life.
    SplitId
);
number_id!(
    /// Which pin of a machine, for its life.
    PinId
);
number_id!(
    /// Which group of a machine's pins, for its life.
    GroupId
);

/// Which way a split puts its two parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side: the second right of the first (⌘D).
    Right,
    /// One above the other: the second below the first.
    Down,
}

/// A split's first part's share of its space, kept in ten-thousandths so
/// every device draws exactly the same split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ratio(pub(crate) u16);

impl Ratio {
    /// Half each: a new split's.
    pub const EVEN: Ratio = Ratio(yori_proto::structure::RATIO_EVEN);

    /// `share` (between 0 and 1), held within what a split may have;
    /// `None` for a share that isn't a number (NaN, or infinite), which no
    /// drag can mean.
    pub fn new(share: f32) -> Option<Ratio> {
        if !share.is_finite() {
            return None;
        }
        let whole = f32::from(yori_proto::structure::RATIO_WHOLE);
        let at = (share * whole).round().clamp(1.0, whole - 1.0);
        // Within 1 and 9999 after the clamp, so the cast is exact.
        Some(Ratio(at as u16))
    }

    /// The first part's share, between 0 and 1.
    pub fn share(self) -> f32 {
        f32::from(self.0) / f32::from(yori_proto::structure::RATIO_WHOLE)
    }
}

/// A tab's panes: one pane, or a split of two parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// A pane, showing a terminal of the session.
    Pane {
        /// Which pane.
        id: PaneId,
        /// The terminal it shows.
        terminal: TerminalId,
    },
    /// Two parts, `first` left of (or above) `second`.
    Split {
        /// Which split.
        id: SplitId,
        /// Which way the parts sit.
        axis: Axis,
        /// The first part's share.
        ratio: Ratio,
        /// Left or top.
        first: Box<Node>,
        /// Right or bottom.
        second: Box<Node>,
    },
}

impl Node {
    /// Every pane, in tree order, with the terminal it shows.
    pub fn panes(&self) -> Vec<(PaneId, &TerminalId)> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<(PaneId, &'a TerminalId)>) {
        match self {
            Node::Pane { id, terminal } => out.push((*id, terminal)),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }
}

/// One tab of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// Which tab.
    pub id: TabId,
    /// Its panes.
    pub root: Node,
}

/// A session's tabs, in order, as its machine's daemon keeps them. None
/// yet for a session no app has opened (started at the command line): the
/// first app to open it gives it one ([`Arrange::Begin`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Structure {
    /// Its tabs, in order.
    pub tabs: Vec<Tab>,
    /// Why it can't be changed now, if it can't (the machine keeps a newer
    /// build's structure file): show its terminals side by side, read-only,
    /// saying this.
    pub read_only: Option<String>,
    /// How many of its tabs its machine keeps without showing them (a
    /// later release's), none of them in `tabs`: say so.
    pub kept_unseen: usize,
}

impl Structure {
    /// The pane showing `terminal`, if one does.
    pub fn pane_of(&self, terminal: &TerminalId) -> Option<PaneId> {
        self.tabs.iter().flat_map(|t| t.root.panes()).find(|(_, t)| *t == terminal).map(|(p, _)| p)
    }

    /// The tab holding `pane`.
    pub fn tab_of(&self, pane: PaneId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.root.panes().iter().any(|(p, _)| *p == pane))
    }
}

/// An edit to a session's structure ([`crate::Client::arrange`]): Owners
/// and Editors only; a Viewer is refused, saying so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrange {
    /// Give a session with no tabs these: its first (its terminals side by
    /// side), or the ones this device kept before structure. Refused if it
    /// has tabs already: the machine's are kept.
    Begin(Vec<Tab>),
    /// A new tab of one pane showing `terminal`, before `before` (`None`:
    /// at the end).
    AddTab {
        /// The new tab.
        tab: TabId,
        /// Its pane.
        pane: PaneId,
        /// What it shows.
        terminal: TerminalId,
        /// The tab it goes before, if not at the end.
        before: Option<TabId>,
    },
    /// Close a tab with every pane in it; its terminals keep running.
    CloseTab(TabId),
    /// Move a tab before `before` (`None`: to the end).
    MoveTab {
        /// The tab.
        tab: TabId,
        /// Where it goes.
        before: Option<TabId>,
    },
    /// Split `pane`: a new pane `new` showing `terminal`, right of it or
    /// below it, half each.
    Split {
        /// The pane split.
        pane: PaneId,
        /// Which way.
        axis: Axis,
        /// The new split.
        split: SplitId,
        /// The new pane.
        new: PaneId,
        /// What the new pane shows.
        terminal: TerminalId,
    },
    /// Close a pane; its terminal keeps running.
    ClosePane(PaneId),
    /// Set a split's ratio.
    SetRatio {
        /// The split.
        split: SplitId,
        /// Its first part's share.
        ratio: Ratio,
    },
    /// Show `terminal` in `pane`.
    Show {
        /// The pane.
        pane: PaneId,
        /// What it shows from now on.
        terminal: TerminalId,
    },
}

/// A pinned folder of a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// Which pin.
    pub id: PinId,
    /// The folder there, as resolved (symlinks followed).
    pub folder: PathBuf,
}

/// A named group of pins of one machine (at least two).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Which group.
    pub id: GroupId,
    /// Its name ("Group" until renamed).
    pub name: String,
    /// Its pins, in order.
    pub pins: Vec<Pin>,
}

/// What a machine's "Pinned" lists, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pinned {
    /// A pin.
    Pin(Pin),
    /// A group of pins.
    Group(Group),
}

/// A machine's pins and groups, for an Owner of that machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pins {
    /// In order.
    pub pinned: Vec<Pinned>,
    /// Why they can't be changed now, if they can't.
    pub read_only: Option<String>,
    /// How many pinned items the machine keeps without showing them (a
    /// later release's), none of them in `pinned`: say so.
    pub kept_unseen: usize,
}

/// A pin or a group, where an edit may name either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PinItem {
    /// A pin.
    Pin(PinId),
    /// A group.
    Group(GroupId),
}

impl PinItem {
    pub(crate) fn id(self) -> u64 {
        match self {
            PinItem::Pin(p) => p.0,
            PinItem::Group(g) => g.0,
        }
    }
}

/// An edit to a machine's pins ([`crate::Client::edit_pins`]): Owners of
/// the machine only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinEdit {
    /// Pin `folder` (on the machine: absolute, or under its daemon's home),
    /// before `before` at the top (`None`: at the end). The daemon resolves
    /// it, and refuses what isn't a folder.
    Pin {
        /// The new pin.
        pin: PinId,
        /// The folder there.
        folder: PathBuf,
        /// Where it goes.
        before: Option<PinItem>,
    },
    /// Unpin a pin, or a group with its pins. A group left with one pin is
    /// undone.
    Unpin(PinItem),
    /// Drag `pin` onto `onto`: onto a lone pin, a new group `group` of the
    /// two; onto a group or one of its pins, `pin` joins it.
    Group {
        /// The pin dragged.
        pin: PinId,
        /// What it is dropped on.
        onto: PinItem,
        /// The group made, if one is.
        group: GroupId,
    },
    /// Drag `pin` out of its group, to the top before `before`.
    Ungroup {
        /// The pin.
        pin: PinId,
        /// Where it goes (`None`: at the end).
        before: Option<PinItem>,
    },
    /// Rename a group (at most 64 characters, no control characters).
    Rename {
        /// The group.
        group: GroupId,
        /// Its name from now on.
        name: String,
    },
    /// Move a pin or a group within where it is, before `before` there.
    Move {
        /// What moves.
        item: PinItem,
        /// Where it goes (`None`: at the end).
        before: Option<PinItem>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_read_back_what_they_write_and_a_ratio_keeps_within_bounds() {
        let tab = TabId::fresh();
        assert_eq!(TabId::parse(&tab.to_string()), Some(tab));
        assert_eq!(PaneId::parse("#0000000000000000"), None);
        assert_eq!(PaneId::parse("p3"), None);
        assert_eq!(Ratio::new(0.5), Some(Ratio::EVEN));
        assert_eq!(Ratio::new(0.0), Some(Ratio(1)));
        assert_eq!(Ratio::new(2.0), Some(Ratio(9999)));
        assert_eq!(Ratio::new(f32::NAN), None);
        assert_eq!(Ratio::new(f32::INFINITY), None);
        assert!((Ratio::new(0.25).unwrap().share() - 0.25).abs() < 1e-4);
    }
}
