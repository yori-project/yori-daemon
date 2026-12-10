//! A session's structure and the machine's pins, each way, as listings and
//! their changes tell them. A part, an axis or a pinned item this build
//! doesn't know refuses the message it is in: what a client may do with a
//! pane or a pin rests on it.

use super::super::checked::{u16_of, usize_of};
use crate::utf8_bytes::text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{Axis, Part, Pin, Pinned, Pins, Structure, Tab, id_address};
use anyhow::{Context as _, Result, bail};
use wire::pins::pinned::Item;
use wire::structure::part::Kind;

pub(super) fn structure_of(s: wire::Structure) -> Result<Structure> {
    Ok(Structure {
        tabs: s.tabs.into_iter().map(tab_of).collect::<Result<_>>()?,
        read_only: s.read_only,
        kept_unseen: usize_of("the tabs kept unseen", s.kept_unseen)?,
    })
}

pub(super) fn wire_structure(s: &Structure) -> wire::Structure {
    wire::Structure {
        tabs: s.tabs.iter().map(wire_tab).collect(),
        read_only: s.read_only.clone(),
        kept_unseen: s.kept_unseen as u64,
    }
}

pub(super) fn tab_of(tab: wire::structure::Tab) -> Result<Tab> {
    let parts = tab.parts.into_iter().map(part_of).collect::<Result<_>>();
    Ok(Tab { id: tab.id, parts: parts.with_context(|| format!("tab {}", id_address(tab.id)))? })
}

pub(super) fn wire_tab(tab: &Tab) -> wire::structure::Tab {
    wire::structure::Tab { id: tab.id, parts: tab.parts.iter().map(wire_part).collect() }
}

fn part_of(part: wire::structure::Part) -> Result<Part> {
    Ok(match part.kind.context("a part that is neither a pane nor a split")? {
        Kind::Pane(pane) => Part::Pane { id: pane.id, terminal: pane.terminal },
        Kind::Split(split) => {
            Part::Split { id: split.id, axis: axis_of(split.axis)?, ratio: u16_of("a split's ratio", split.ratio)? }
        }
    })
}

fn wire_part(part: &Part) -> wire::structure::Part {
    let kind = match *part {
        Part::Pane { id, terminal } => Kind::Pane(wire::structure::part::Pane { id, terminal }),
        Part::Split { id, axis, ratio } => {
            Kind::Split(wire::structure::part::Split { id, axis: wire_axis(axis).into(), ratio: ratio.into() })
        }
    };
    wire::structure::Part { kind: Some(kind) }
}

/// An axis as the wire says it: one this build doesn't know refuses the
/// message, since where a pane goes rests on it.
pub(super) fn axis_of(number: i32) -> Result<Axis> {
    match wire::structure::Axis::try_from(number) {
        Ok(wire::structure::Axis::Right) => Ok(Axis::Right),
        Ok(wire::structure::Axis::Down) => Ok(Axis::Down),
        Ok(wire::structure::Axis::Unspecified) => bail!("a split's axis is missing"),
        Err(_) => bail!("axis {number} isn't one this release knows"),
    }
}

pub(super) fn wire_axis(axis: Axis) -> wire::structure::Axis {
    match axis {
        Axis::Right => wire::structure::Axis::Right,
        Axis::Down => wire::structure::Axis::Down,
    }
}

pub(super) fn pins_of(p: wire::Pins) -> Result<Pins> {
    Ok(Pins {
        pinned: p.pinned.into_iter().map(pinned_of).collect::<Result<_>>()?,
        read_only: p.read_only,
        kept_unseen: usize_of("the pinned items kept unseen", p.kept_unseen)?,
    })
}

pub(super) fn wire_pins(p: &Pins) -> wire::Pins {
    wire::Pins {
        pinned: p.pinned.iter().map(wire_pinned).collect(),
        read_only: p.read_only.clone(),
        kept_unseen: p.kept_unseen as u64,
    }
}

fn pinned_of(pinned: wire::pins::Pinned) -> Result<Pinned> {
    Ok(match pinned.item.context("a pinned item that is neither a pin nor a group")? {
        Item::Pin(pin) => Pinned::Pin(pin_of(pin)?),
        Item::Group(group) => Pinned::Group {
            id: group.id,
            name: group.name,
            pins: group.pins.into_iter().map(pin_of).collect::<Result<_>>()?,
        },
    })
}

fn wire_pinned(pinned: &Pinned) -> wire::pins::Pinned {
    let item = match pinned {
        Pinned::Pin(pin) => Item::Pin(wire_pin(pin)),
        Pinned::Group { id, name, pins } => {
            Item::Group(wire::pins::Group { id: *id, name: name.clone(), pins: pins.iter().map(wire_pin).collect() })
        }
    };
    wire::pins::Pinned { item: Some(item) }
}

fn pin_of(pin: wire::pins::Pin) -> Result<Pin> {
    Ok(Pin { id: pin.id, path: text_of_bytes("a pin's path", pin.path)? })
}

fn wire_pin(pin: &Pin) -> wire::pins::Pin {
    wire::pins::Pin { id: pin.id, path: pin.path.clone().into_bytes() }
}
