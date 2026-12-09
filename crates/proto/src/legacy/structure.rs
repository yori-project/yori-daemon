//! The structure documents: each session's tabs and splits, and each machine's pins.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// Which way a split puts its two parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Axis {
    Right,
    Down,
}

/// One part of a tab's layout, in preorder: a split is followed by its
/// first part (left or top), then its second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    Pane { id: u64, terminal: u64 },
    Split { id: u64, axis: Axis, ratio: u16 },
}

/// One tab: its panes and splits, flat (`Part`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub id: u64,
    pub parts: Vec<Part>,
}

/// A session's structure, in a `SessionInfo`: its tabs in order.
/// No tabs yet for a session started at the command line: the first app
/// that opens it gives it one (`Arrange::Begin`). Names are not in it
/// (a tab's title is its focused pane's), and nobody's focus, zoom or
/// scroll is either (each device keeps its own).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Structure {
    pub tabs: Vec<Tab>,
    pub read_only: Option<String>,
}

/// An edit to a session's structure (`ClientMsg::Arrange`). Owners and
/// Editors of the session only. Each names ids, never positions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arrange {
    Begin { tabs: Vec<Tab> },
    AddTab { tab: u64, pane: u64, terminal: u64, before: Option<u64> },
    CloseTab { tab: u64 },
    MoveTab { tab: u64, before: Option<u64> },
    Split { pane: u64, axis: Axis, split: u64, new: u64, terminal: u64 },
    ClosePane { pane: u64 },
    SetRatio { split: u64, ratio: u16 },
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

/// A machine's pins and groups, in a `Snapshot` for an
/// Owner of the machine only, and in `Change::Pins` after it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pins {
    pub pinned: Vec<Pinned>,
    pub read_only: Option<String>,
}

/// An edit to a machine's pins and groups (`ClientMsg::EditPins`). Owners
/// of the machine only. Each names ids, never positions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinEdit {
    Pin { pin: u64, path: String, before: Option<u64> },
    Unpin { item: u64 },
    Group { pin: u64, onto: u64, group: u64 },
    Ungroup { pin: u64, before: Option<u64> },
    Rename { group: u64, name: String },
    Move { item: u64, before: Option<u64> },
}
