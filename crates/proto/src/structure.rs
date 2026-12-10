//! The structure documents (capability `structure`):
//! each session's tabs and splits, kept by its machine's daemon, and each
//! machine's pins and groups, kept by that machine's daemon.
//!
//! Both are small trees with a dozen kinds of edit, ordered by the daemon
//! (D23, superseding D9's CRDT): a client sends an edit as an intent
//! naming ids, never positions ([`Arrange`], [`PinEdit`]), and the daemon
//! applies them one at a time, under the grant, each change an event. An
//! edit that no longer fits (a pane someone has just closed) is refused,
//! saying why.
//!
//! **No recursion on the wire.** A tab's splits travel flat, in preorder
//! ([`Part`]): every split is followed by its first part, then its second.
//! So decoding never recurses, whatever a peer sends, and [`tree`] builds
//! the tree only to the bounded depth ([`MAX_DEPTH`]).
//!
//! **Ids** are chosen by the client that makes a tab, a pane, a split, a
//! pin or a group (random, never 0), so it can draw its edit at once and
//! know it when the daemon's change confirms it; the daemon refuses one
//! already used in the document. Every id in a session's structure (tabs,
//! panes and splits) is unique there, and so is every id among a machine's
//! pins and groups.

use serde::{Deserialize, Serialize};

mod bounds;

pub use bounds::{check_group_name, check_pins, check_structure};

/// The most tabs a session's structure has.
pub const MAX_TABS: usize = 64;
/// The most panes in one tab.
pub const MAX_PANES: usize = 16;
/// The most splits on the way from a tab's root to any of its panes.
pub const MAX_DEPTH: usize = 8;
/// The most a session's structure takes, encoded.
pub const MAX_STRUCTURE: usize = 64 << 10;
/// The most pins a machine keeps (those in groups included).
pub const MAX_PINS: usize = 256;
/// The most groups a machine keeps.
pub const MAX_GROUPS: usize = 64;
/// The most a machine's pins and groups take, encoded.
pub const MAX_PINS_SIZE: usize = 256 << 10;
/// The longest name a group may have, in characters.
pub const MAX_GROUP_NAME: usize = 64;
/// What a new group is called until it is renamed.
pub const GROUP_NAME: &str = "Group";
/// A split's ratio is its first part's share in ten-thousandths: between
/// 1 and `RATIO_WHOLE - 1`.
pub const RATIO_WHOLE: u16 = 10_000;
/// Half each: what a new split starts with.
pub const RATIO_EVEN: u16 = RATIO_WHOLE / 2;

/// Which way a split puts its two parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Axis {
    /// Side by side: the second part right of the first.
    Right,
    /// One above the other: the second part below the first.
    Down,
}

/// One part of a tab's layout, in preorder: a split is followed by its
/// first part (left or top), then its second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    /// A pane, showing a terminal of the session (by id).
    Pane { id: u64, terminal: u64 },
    /// A split of the two parts after it; `ratio` is the first one's share
    /// ([`RATIO_WHOLE`]).
    Split { id: u64, axis: Axis, ratio: u16 },
}

/// One tab: its panes and splits, flat ([`Part`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub id: u64,
    pub parts: Vec<Part>,
}

/// A session's structure, in a [`crate::SessionInfo`]: its tabs in order.
/// No tabs yet for a session started at the command line: the first app
/// that opens it gives it one ([`Arrange::Begin`]). Names are not in it
/// (a tab's title is its focused pane's), and nobody's focus, zoom or
/// scroll is either (each device keeps its own). Legacy says it as 0.1.1
/// did, without the tabs kept unseen, which only major 1 carries: its bytes
/// are legacy's own type's ([`crate::legacy::structure::Structure`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "crate::legacy::structure::Structure", from = "crate::legacy::structure::Structure")]
pub struct Structure {
    pub tabs: Vec<Tab>,
    /// Edits are refused, and why: this machine's structure file is a
    /// later release's, or needs a feature this release lacks, so it is left
    /// alone (and the session shows its terminals side by side,
    /// read-only). `None` normally.
    pub read_only: Option<String>,
    /// How many of its tabs its machine's daemon keeps unseen: a later
    /// release's, which that daemon can't show, none of them in `tabs`.
    pub kept_unseen: usize,
}

/// An edit to a session's structure (`ClientMsg::Arrange`). Owners and
/// Editors of the session only. Each names ids, never positions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arrange {
    /// Give a session with no tabs these: its first (its terminals side by
    /// side), or the ones a device kept before structure. Refused if it has
    /// tabs already.
    Begin { tabs: Vec<Tab> },
    /// A new tab of one pane `pane` showing `terminal`, before tab
    /// `before` (`None`: at the end).
    AddTab { tab: u64, pane: u64, terminal: u64, before: Option<u64> },
    /// Close a tab, with every pane in it. Its terminals keep running.
    CloseTab { tab: u64 },
    /// Move a tab before tab `before` (`None`: to the end).
    MoveTab { tab: u64, before: Option<u64> },
    /// Split `pane`: its place becomes split `split` (half each) of it and
    /// a new pane `new` showing `terminal`, right of it or below it.
    Split { pane: u64, axis: Axis, split: u64, new: u64, terminal: u64 },
    /// Close a pane: its sibling takes its split's place; a tab with no
    /// pane left closes. Its terminal keeps running.
    ClosePane { pane: u64 },
    /// Set a split's ratio (its first part's share, [`RATIO_WHOLE`]).
    SetRatio { split: u64, ratio: u16 },
    /// Show `terminal` in `pane` from now on.
    Show { pane: u64, terminal: u64 },
}

/// A pinned folder of a machine: its path there as resolved (symlinks
/// followed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub id: u64,
    pub path: String,
}

/// What the machine's "Pinned" lists, in order: a pin, or a named group of
/// pins (at least two).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pinned {
    Pin(Pin),
    Group { id: u64, name: String, pins: Vec<Pin> },
}

impl Pinned {
    /// The pin's or the group's id.
    pub fn id(&self) -> u64 {
        match self {
            Pinned::Pin(p) => p.id,
            Pinned::Group { id, .. } => *id,
        }
    }
}

/// A machine's pins and groups, in a `Snapshot` for an
/// Owner of the machine only, and in `Change::Pins` after it. Legacy says
/// them as 0.1.1 did, without the items kept unseen
/// ([`crate::legacy::structure::Pins`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "crate::legacy::structure::Pins", from = "crate::legacy::structure::Pins")]
pub struct Pins {
    pub pinned: Vec<Pinned>,
    /// Edits are refused, and why (as [`Structure::read_only`]).
    pub read_only: Option<String>,
    /// How many pinned items the daemon keeps unseen (as
    /// [`Structure::kept_unseen`]): an item at the top, with its group's
    /// pins, or a pin in no item there.
    pub kept_unseen: usize,
}

impl Pins {
    /// Every pin, those in groups included, in order.
    pub fn all(&self) -> impl Iterator<Item = &Pin> {
        self.pinned.iter().flat_map(|p| match p {
            Pinned::Pin(pin) => std::slice::from_ref(pin).iter(),
            Pinned::Group { pins, .. } => pins.iter(),
        })
    }
}

/// An edit to a machine's pins and groups (`ClientMsg::EditPins`). Owners
/// of the machine only. Each names ids, never positions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinEdit {
    /// Pin the folder at `path` (absolute, or relative to the daemon's
    /// home; resolved by the daemon, which must find a folder there),
    /// before `before` (a pin or a group at the top; `None`: at the end).
    Pin { pin: u64, path: String, before: Option<u64> },
    /// Unpin a pin, or a group with its pins. A group left with one pin is
    /// undone: that pin takes its place.
    Unpin { item: u64 },
    /// Drag `pin` onto `onto`: onto a pin that isn't in a group, a new
    /// group `group` (named [`GROUP_NAME`]) of the two, in `onto`'s place;
    /// onto a group or a pin in one, `pin` joins that group at its end.
    Group { pin: u64, onto: u64, group: u64 },
    /// Drag `pin` out of its group, to the top before `before` (`None`: at
    /// the end). A group left with one pin is undone.
    Ungroup { pin: u64, before: Option<u64> },
    /// Rename a group (at most [`MAX_GROUP_NAME`] characters, no control
    /// characters).
    Rename { group: u64, name: String },
    /// Move a pin or a group within where it is (the top, or its group)
    /// before `before`, there too (`None`: at the end).
    Move { item: u64, before: Option<u64> },
}

/// A tab's layout as a tree: what [`tree`] builds from its parts, and
/// [`Node::parts`] flattens again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Pane { id: u64, terminal: u64 },
    Split { id: u64, axis: Axis, ratio: u16, first: Box<Node>, second: Box<Node> },
}

impl Node {
    /// Its parts, in preorder.
    pub fn parts(&self) -> Vec<Part> {
        let mut out = Vec::new();
        self.flatten(&mut out);
        out
    }

    fn flatten(&self, out: &mut Vec<Part>) {
        match self {
            Node::Pane { id, terminal } => out.push(Part::Pane { id: *id, terminal: *terminal }),
            Node::Split { id, axis, ratio, first, second } => {
                out.push(Part::Split { id: *id, axis: *axis, ratio: *ratio });
                first.flatten(out);
                second.flatten(out);
            }
        }
    }

    /// The most splits on the way from here to any pane.
    pub fn depth(&self) -> usize {
        match self {
            Node::Pane { .. } => 0,
            Node::Split { first, second, .. } => 1 + first.depth().max(second.depth()),
        }
    }
}

/// The tree `parts` describe, in preorder. Refused, saying why, if they
/// aren't exactly one tree, or nest splits deeper than [`MAX_DEPTH`]
/// (checked before going deeper, so a long chain of splits is refused
/// without recursing into it).
pub fn tree(parts: &[Part]) -> Result<Node, String> {
    fn take(parts: &[Part], at: &mut usize, depth: usize) -> Result<Node, String> {
        let Some(part) = parts.get(*at) else { return Err("a split is missing a part".into()) };
        *at += 1;
        match *part {
            Part::Pane { id, terminal } => Ok(Node::Pane { id, terminal }),
            Part::Split { id, axis, ratio } => {
                if depth >= MAX_DEPTH {
                    return Err(format!("splits are nested more than {MAX_DEPTH} deep"));
                }
                let first = take(parts, at, depth + 1)?;
                let second = take(parts, at, depth + 1)?;
                Ok(Node::Split { id, axis, ratio, first: Box::new(first), second: Box::new(second) })
            }
        }
    }
    let mut at = 0;
    let root = take(parts, &mut at, 0)?;
    if at != parts.len() {
        return Err("a tab has parts left over after its layout".into());
    }
    Ok(root)
}

/// A new id for a tab, a pane, a split, a pin or a group: 64 random bits,
/// never 0, so two clients editing one document at once never pick the
/// same one (and the daemon refuses one already used anyway).
pub fn fresh_id() -> u64 {
    use std::io::Read as _;
    loop {
        let mut bytes = [0u8; 8];
        let id = if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok() {
            u64::from_ne_bytes(bytes)
        } else {
            // No /dev/urandom: a randomly keyed hash of the time and pid.
            use std::hash::{BuildHasher as _, Hasher as _};
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()),
            );
            h.write_u32(std::process::id());
            h.finish()
        };
        if id != 0 {
            return id;
        }
    }
}

#[cfg(test)]
mod tests;
