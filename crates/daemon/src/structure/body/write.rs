//! Yori's own structure as a structure file's body: each tab's parts
//! linked by id, each group's pins after it, and what is kept in its
//! place.

use super::{FilePins, SessionTabs, StructureFile};
use crate::wire::yori::files::m1::StructureFile as Body;
use crate::wire::yori::files::m1::structure_file::{
    self as body, Folder, Group, Pane, PartKind, PinnedKind, Split, part_kind, pinned_kind,
};
use anyhow::{Result, anyhow};
use yori_proto::structure::{Node, tree};
use yori_proto::{Axis, Pinned, Tab};

/// The body of `file`, its `required` left for the keeping helpers to
/// write. A session whose own entry the keeping helpers keep whole isn't
/// in it: they write it back. Refused when a tab's parts aren't one tree.
pub(super) fn body(file: &StructureFile) -> Result<Body> {
    let sessions = file.sessions.iter().filter(|(_, tabs)| !tabs.kept.whole());
    let sessions = sessions.map(|(id, tabs)| session(*id, tabs)).collect::<Result<_>>()?;
    Ok(Body { required: Vec::new(), sessions, pins: pins(&file.pins) })
}

fn session(id: u64, tabs: &SessionTabs) -> Result<body::SessionTabs> {
    let shown = tabs.shown.iter().map(tab).collect::<Result<_>>()?;
    Ok(body::SessionTabs { session: id, tabs: tabs.kept.placed(shown) })
}

fn tab(tab: &Tab) -> Result<body::Tab> {
    let root = tree(&tab.parts).map_err(|why| anyhow!("tab {}'s layout isn't kept: {why}", tab.id))?;
    let mut parts = Vec::with_capacity(tab.parts.len());
    linked(&root, &mut parts);
    Ok(body::Tab { id: tab.id, parts })
}

/// `node`'s parts, in preorder, each split naming its two by id.
fn linked(node: &Node, parts: &mut Vec<body::Part>) {
    let (id, kind) = match node {
        Node::Pane { id, terminal } => (*id, part_kind::Kind::Pane(Pane { terminal: *terminal })),
        Node::Split { id, axis, ratio, first, second } => {
            let split = Split {
                axis: axis_of(*axis).into(),
                ratio: u32::from(*ratio),
                first: id_of(first),
                second: id_of(second),
            };
            (*id, part_kind::Kind::Split(split))
        }
    };
    parts.push(body::Part { id, kind: Some(PartKind { kind: Some(kind) }) });
    if let Node::Split { first, second, .. } = node {
        linked(first, parts);
        linked(second, parts);
    }
}

fn id_of(node: &Node) -> u64 {
    match node {
        Node::Pane { id, .. } | Node::Split { id, .. } => *id,
    }
}

fn axis_of(axis: Axis) -> body::Axis {
    match axis {
        Axis::Right => body::Axis::Right,
        Axis::Down => body::Axis::Down,
    }
}

/// The pins, each group's after it, then what is kept in its place.
fn pins(pins: &FilePins) -> Vec<body::Pinned> {
    let mut shown = Vec::new();
    for item in &pins.shown {
        match item {
            Pinned::Pin(pin) => shown.push(folder(pin.id, 0, &pin.path)),
            Pinned::Group { id, name, pins } => {
                let kind = pinned_kind::Kind::Group(Group { name: name.clone() });
                shown.push(body::Pinned { id: *id, group: 0, kind: Some(PinnedKind { kind: Some(kind) }) });
                shown.extend(pins.iter().map(|pin| folder(pin.id, *id, &pin.path)));
            }
        }
    }
    pins.kept.placed(shown)
}

fn folder(id: u64, group: u64, path: &str) -> body::Pinned {
    let kind = pinned_kind::Kind::Folder(Folder { path: path.as_bytes().to_vec() });
    body::Pinned { id, group, kind: Some(PinnedKind { kind: Some(kind) }) }
}
