//! The structure documents between the protocol's types and the app's: a tab's
//! flat parts as a tree (built only to the protocol's bounded depth, so a
//! daemon can't make this client recurse without end), and the app's edits as
//! the protocol's, asked of the daemon ([`Core::arrange`],
//! [`Core::edit_pins`]).

use super::{Core, Way};
use crate::structure::{
    Arrange, Axis, Group, GroupId, Node, PaneId, Pin, PinEdit, PinId, PinItem, Pinned, Pins, Ratio, SplitId, Structure,
    Tab, TabId,
};
use crate::{Error, TerminalId};
use yori_proto::{self as proto, ClientMsg, structure::tree};

fn axis(a: proto::Axis) -> Axis {
    match a {
        proto::Axis::Right => Axis::Right,
        proto::Axis::Down => Axis::Down,
    }
}

fn axis_to_wire(a: Axis) -> proto::Axis {
    match a {
        Axis::Right => proto::Axis::Right,
        Axis::Down => proto::Axis::Down,
    }
}

fn terminal(id: u64) -> TerminalId {
    TerminalId::new(proto::id_address(id))
}

/// A terminal's id as the protocol has it: refused if it isn't one the
/// daemon gave (`#` and 16 hex digits).
fn terminal_to_wire(t: &TerminalId) -> Result<u64, Error> {
    proto::parse_id(t.as_str()).ok_or_else(|| Error::NotAnswered(format!("{t} isn't a terminal's id")))
}

fn node(n: &proto::structure::Node) -> Node {
    match n {
        proto::structure::Node::Pane { id, terminal: t } => Node::Pane { id: PaneId(*id), terminal: terminal(*t) },
        proto::structure::Node::Split { id, axis: a, ratio, first, second } => Node::Split {
            id: SplitId(*id),
            axis: axis(*a),
            ratio: Ratio(*ratio),
            first: Box::new(node(first)),
            second: Box::new(node(second)),
        },
    }
}

/// A session's structure as the app's types. A tab that isn't one tree
/// (no daemon of this build sends one) is left out.
pub(crate) fn structure(s: &proto::Structure) -> Structure {
    let tabs = s
        .tabs
        .iter()
        .filter_map(|t| tree(&t.parts).ok().map(|root| Tab { id: TabId(t.id), root: node(&root) }))
        .collect();
    Structure { tabs, read_only: s.read_only.clone(), kept_unseen: s.kept_unseen }
}

fn node_to_wire(n: &Node) -> Result<proto::structure::Node, Error> {
    Ok(match n {
        Node::Pane { id, terminal } => proto::structure::Node::Pane { id: id.0, terminal: terminal_to_wire(terminal)? },
        Node::Split { id, axis: a, ratio, first, second } => proto::structure::Node::Split {
            id: id.0,
            axis: axis_to_wire(*a),
            ratio: ratio.0,
            first: Box::new(node_to_wire(first)?),
            second: Box::new(node_to_wire(second)?),
        },
    })
}

/// The app's edit as the protocol's.
pub(crate) fn arrange_to_wire(edit: &Arrange) -> Result<proto::Arrange, Error> {
    Ok(match edit {
        Arrange::Begin(tabs) => proto::Arrange::Begin {
            tabs: tabs
                .iter()
                .map(|t| Ok(proto::Tab { id: t.id.0, parts: node_to_wire(&t.root)?.parts() }))
                .collect::<Result<_, Error>>()?,
        },
        Arrange::AddTab { tab, pane, terminal, before } => proto::Arrange::AddTab {
            tab: tab.0,
            pane: pane.0,
            terminal: terminal_to_wire(terminal)?,
            before: before.map(|b| b.0),
        },
        Arrange::CloseTab(tab) => proto::Arrange::CloseTab { tab: tab.0 },
        Arrange::MoveTab { tab, before } => proto::Arrange::MoveTab { tab: tab.0, before: before.map(|b| b.0) },
        Arrange::Split { pane, axis: a, split, new, terminal } => proto::Arrange::Split {
            pane: pane.0,
            axis: axis_to_wire(*a),
            split: split.0,
            new: new.0,
            terminal: terminal_to_wire(terminal)?,
        },
        Arrange::ClosePane(pane) => proto::Arrange::ClosePane { pane: pane.0 },
        Arrange::SetRatio { split, ratio } => proto::Arrange::SetRatio { split: split.0, ratio: ratio.0 },
        Arrange::Show { pane, terminal } => {
            proto::Arrange::Show { pane: pane.0, terminal: terminal_to_wire(terminal)? }
        }
    })
}

fn pin(p: &proto::Pin) -> Pin {
    Pin { id: PinId(p.id), folder: p.path.clone().into() }
}

/// A machine's pins as the app's types.
pub(crate) fn pins(p: &proto::Pins) -> Pins {
    let pinned = p
        .pinned
        .iter()
        .map(|item| match item {
            proto::Pinned::Pin(p) => Pinned::Pin(pin(p)),
            proto::Pinned::Group { id, name, pins } => {
                Pinned::Group(Group { id: GroupId(*id), name: name.clone(), pins: pins.iter().map(pin).collect() })
            }
        })
        .collect();
    Pins { pinned, read_only: p.read_only.clone(), kept_unseen: p.kept_unseen }
}

/// The app's pin edit as the protocol's.
pub(crate) fn pin_edit_to_wire(edit: &PinEdit) -> Result<proto::PinEdit, Error> {
    let item = |i: &Option<PinItem>| i.map(PinItem::id);
    Ok(match edit {
        PinEdit::Pin { pin, folder, before } => {
            let Some(path) = folder.to_str() else {
                return Err(Error::NotAnswered(format!("{} isn't valid UTF-8", folder.display())));
            };
            proto::PinEdit::Pin { pin: pin.0, path: path.to_string(), before: item(before) }
        }
        PinEdit::Unpin(i) => proto::PinEdit::Unpin { item: i.id() },
        PinEdit::Group { pin, onto, group } => proto::PinEdit::Group { pin: pin.0, onto: onto.id(), group: group.0 },
        PinEdit::Ungroup { pin, before } => proto::PinEdit::Ungroup { pin: pin.0, before: item(before) },
        PinEdit::Rename { group, name } => proto::PinEdit::Rename { group: group.0, name: name.clone() },
        PinEdit::Move { item: i, before } => proto::PinEdit::Move { item: i.id(), before: item(before) },
    })
}

impl Core {
    /// Refused at once, never queued, while another machine isn't answering:
    /// its structure is read-only until it does.
    fn answering(&self) -> Result<(), Error> {
        match (&self.way, &*self.state.borrow()) {
            (Way::Remote(remote), crate::MachineState::NotAnswering) => Err(Error::NotAnswered(format!(
                "{} isn't answering: nothing is changed there until it does",
                remote.name
            ))),
            _ => Ok(()),
        }
    }

    /// One edit to `session`'s structure; answered once the list has the
    /// change (whatever anyone did since).
    pub async fn arrange(&self, session: &str, edit: crate::Arrange) -> Result<(), Error> {
        self.answering()?;
        let wire = arrange_to_wire(&edit)?;
        let session_name = session.to_string();
        // The daemon answers only once this connection's subscription has
        // been sent the change, and the reader applies what comes in order:
        // the list has it by now, even if someone has changed it since.
        self.ask(|id| ClientMsg::Arrange { id, session: session_name, edit: wire }).await?;
        Ok(())
    }

    /// One edit to the machine's pins; answered once the change is in the
    /// pin list (as [`Core::arrange`]).
    pub async fn edit_pins(&self, edit: crate::PinEdit) -> Result<(), Error> {
        self.answering()?;
        let wire = pin_edit_to_wire(&edit)?;
        self.ask(|id| ClientMsg::EditPins { id, edit: wire }).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_structure_and_its_edits_cross_into_the_protocol_and_back() {
        let wire = proto::Structure {
            tabs: vec![
                proto::Tab {
                    id: 1,
                    parts: vec![
                        proto::Part::Split { id: 2, axis: proto::Axis::Down, ratio: 2500 },
                        proto::Part::Pane { id: 3, terminal: 30 },
                        proto::Part::Pane { id: 4, terminal: 40 },
                    ],
                },
                // Not one tree: left out.
                proto::Tab { id: 5, parts: vec![proto::Part::Split { id: 6, axis: proto::Axis::Right, ratio: 1 }] },
            ],
            read_only: None,
            kept_unseen: 2,
        };
        let s = structure(&wire);
        assert_eq!((s.tabs.len(), s.kept_unseen), (1, 2), "the tabs its machine keeps unseen said too");
        assert_eq!(s.pane_of(&terminal(40)), Some(PaneId(4)));
        assert_eq!(s.tab_of(PaneId(3)).map(|t| t.id), Some(TabId(1)));
        let begin = arrange_to_wire(&Arrange::Begin(s.tabs.clone())).unwrap();
        assert_eq!(begin, proto::Arrange::Begin { tabs: vec![wire.tabs[0].clone()] });
        let bad = Arrange::Show { pane: PaneId(3), terminal: TerminalId::new("api/1") };
        assert!(matches!(arrange_to_wire(&bad), Err(Error::NotAnswered(_))));
    }
}
