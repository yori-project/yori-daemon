//! An edit to a session's structure and one to the machine's pins, each
//! way. An edit of a kind this build doesn't know refuses its request.

use super::super::checked::u16_of;
use super::documents::{axis_of, tab_of, wire_axis, wire_tab};
use crate::utf8_bytes::text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{Arrange, PinEdit};
use anyhow::{Context as _, Result};
use wire::arrange::{self as arranging, Edit as ArrangeEdit};
use wire::edit_pins::{self as editing, Edit as PinsEdit};

/// Why an edit is refused when its `oneof` is unset: none was said, or a
/// later release's kind, which this build can't tell apart.
const NO_EDIT: &str = "an edit that is missing, or of a kind this release doesn't know";

pub(super) fn arrange_of(edit: Option<ArrangeEdit>) -> Result<Arrange> {
    Ok(match edit.context(NO_EDIT)? {
        ArrangeEdit::Begin(b) => Arrange::Begin { tabs: b.tabs.into_iter().map(tab_of).collect::<Result<_>>()? },
        ArrangeEdit::AddTab(a) => Arrange::AddTab { tab: a.tab, pane: a.pane, terminal: a.terminal, before: a.before },
        ArrangeEdit::CloseTab(c) => Arrange::CloseTab { tab: c.tab },
        ArrangeEdit::MoveTab(m) => Arrange::MoveTab { tab: m.tab, before: m.before },
        ArrangeEdit::Split(s) => {
            Arrange::Split { pane: s.pane, axis: axis_of(s.axis)?, split: s.split, new: s.new, terminal: s.terminal }
        }
        ArrangeEdit::ClosePane(c) => Arrange::ClosePane { pane: c.pane },
        ArrangeEdit::SetRatio(s) => Arrange::SetRatio { split: s.split, ratio: u16_of("a split's ratio", s.ratio)? },
        ArrangeEdit::Show(s) => Arrange::Show { pane: s.pane, terminal: s.terminal },
    })
}

pub(super) fn wire_arrange(edit: &Arrange) -> ArrangeEdit {
    match edit {
        Arrange::Begin { tabs } => ArrangeEdit::Begin(arranging::Begin { tabs: tabs.iter().map(wire_tab).collect() }),
        Arrange::AddTab { tab, pane, terminal, before } => {
            ArrangeEdit::AddTab(arranging::AddTab { tab: *tab, pane: *pane, terminal: *terminal, before: *before })
        }
        Arrange::CloseTab { tab } => ArrangeEdit::CloseTab(arranging::CloseTab { tab: *tab }),
        Arrange::MoveTab { tab, before } => ArrangeEdit::MoveTab(arranging::MoveTab { tab: *tab, before: *before }),
        Arrange::Split { pane, axis, split, new, terminal } => ArrangeEdit::Split(arranging::Split {
            pane: *pane,
            axis: wire_axis(*axis).into(),
            split: *split,
            new: *new,
            terminal: *terminal,
        }),
        Arrange::ClosePane { pane } => ArrangeEdit::ClosePane(arranging::ClosePane { pane: *pane }),
        Arrange::SetRatio { split, ratio } => {
            ArrangeEdit::SetRatio(arranging::SetRatio { split: *split, ratio: (*ratio).into() })
        }
        Arrange::Show { pane, terminal } => ArrangeEdit::Show(arranging::Show { pane: *pane, terminal: *terminal }),
    }
}

pub(super) fn pin_edit_of(edit: Option<PinsEdit>) -> Result<PinEdit> {
    Ok(match edit.context(NO_EDIT)? {
        PinsEdit::Pin(p) => PinEdit::Pin { pin: p.pin, path: text_of_bytes("a pin's path", p.path)?, before: p.before },
        PinsEdit::Unpin(u) => PinEdit::Unpin { item: u.item },
        PinsEdit::Group(g) => PinEdit::Group { pin: g.pin, onto: g.onto, group: g.group },
        PinsEdit::Ungroup(u) => PinEdit::Ungroup { pin: u.pin, before: u.before },
        PinsEdit::Rename(r) => PinEdit::Rename { group: r.group, name: r.name },
        PinsEdit::Move(m) => PinEdit::Move { item: m.item, before: m.before },
    })
}

pub(super) fn wire_pin_edit(edit: &PinEdit) -> PinsEdit {
    match edit {
        PinEdit::Pin { pin, path, before } => {
            PinsEdit::Pin(editing::Pin { pin: *pin, path: path.clone().into_bytes(), before: *before })
        }
        PinEdit::Unpin { item } => PinsEdit::Unpin(editing::Unpin { item: *item }),
        PinEdit::Group { pin, onto, group } => {
            PinsEdit::Group(editing::Group { pin: *pin, onto: *onto, group: *group })
        }
        PinEdit::Ungroup { pin, before } => PinsEdit::Ungroup(editing::Ungroup { pin: *pin, before: *before }),
        PinEdit::Rename { group, name } => PinsEdit::Rename(editing::Rename { group: *group, name: name.clone() }),
        PinEdit::Move { item, before } => PinsEdit::Move(editing::Move { item: *item, before: *before }),
    }
}
