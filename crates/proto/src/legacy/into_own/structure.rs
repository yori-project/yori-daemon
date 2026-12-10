//! Legacy's tabs and pins, each way: legacy's are Yori's own without what
//! is kept unseen, which legacy has no place for.

use crate::legacy::structure;

impl From<structure::Axis> for crate::Axis {
    fn from(axis: structure::Axis) -> crate::Axis {
        match axis {
            structure::Axis::Right => crate::Axis::Right,
            structure::Axis::Down => crate::Axis::Down,
        }
    }
}

impl From<structure::Part> for crate::Part {
    fn from(part: structure::Part) -> crate::Part {
        match part {
            structure::Part::Pane { id, terminal } => crate::Part::Pane { id, terminal },
            structure::Part::Split { id, axis, ratio } => crate::Part::Split { id, axis: axis.into(), ratio },
        }
    }
}

impl From<structure::Tab> for crate::Tab {
    fn from(tab: structure::Tab) -> crate::Tab {
        crate::Tab { id: tab.id, parts: tab.parts.into_iter().map(Into::into).collect() }
    }
}

impl From<structure::Pin> for crate::Pin {
    fn from(pin: structure::Pin) -> crate::Pin {
        crate::Pin { id: pin.id, path: pin.path }
    }
}

impl From<structure::Pinned> for crate::Pinned {
    fn from(pinned: structure::Pinned) -> crate::Pinned {
        match pinned {
            structure::Pinned::Pin(pin) => crate::Pinned::Pin(pin.into()),
            structure::Pinned::Group { id, name, pins } => {
                crate::Pinned::Group { id, name, pins: pins.into_iter().map(Into::into).collect() }
            }
        }
    }
}

/// Legacy's structure has no place for the tabs kept unseen: none.
impl From<structure::Structure> for crate::Structure {
    fn from(s: structure::Structure) -> crate::Structure {
        crate::Structure { tabs: s.tabs.into_iter().map(Into::into).collect(), read_only: s.read_only, kept_unseen: 0 }
    }
}

/// Legacy's pins have no place for the items kept unseen: none.
impl From<structure::Pins> for crate::Pins {
    fn from(p: structure::Pins) -> crate::Pins {
        crate::Pins { pinned: p.pinned.into_iter().map(Into::into).collect(), read_only: p.read_only, kept_unseen: 0 }
    }
}

/// A structure as legacy says it: without the tabs kept unseen.
impl From<crate::Structure> for structure::Structure {
    fn from(s: crate::Structure) -> structure::Structure {
        structure::Structure { tabs: s.tabs.into_iter().map(Into::into).collect(), read_only: s.read_only }
    }
}

/// Pins as legacy says them: without the items kept unseen.
impl From<crate::Pins> for structure::Pins {
    fn from(p: crate::Pins) -> structure::Pins {
        structure::Pins { pinned: p.pinned.into_iter().map(Into::into).collect(), read_only: p.read_only }
    }
}

impl From<crate::Tab> for structure::Tab {
    fn from(tab: crate::Tab) -> structure::Tab {
        structure::Tab { id: tab.id, parts: tab.parts.into_iter().map(Into::into).collect() }
    }
}

impl From<crate::Part> for structure::Part {
    fn from(part: crate::Part) -> structure::Part {
        match part {
            crate::Part::Pane { id, terminal } => structure::Part::Pane { id, terminal },
            crate::Part::Split { id, axis, ratio } => structure::Part::Split { id, axis: axis.into(), ratio },
        }
    }
}

impl From<crate::Axis> for structure::Axis {
    fn from(axis: crate::Axis) -> structure::Axis {
        match axis {
            crate::Axis::Right => structure::Axis::Right,
            crate::Axis::Down => structure::Axis::Down,
        }
    }
}

impl From<crate::Pinned> for structure::Pinned {
    fn from(pinned: crate::Pinned) -> structure::Pinned {
        match pinned {
            crate::Pinned::Pin(pin) => structure::Pinned::Pin(pin.into()),
            crate::Pinned::Group { id, name, pins } => {
                structure::Pinned::Group { id, name, pins: pins.into_iter().map(Into::into).collect() }
            }
        }
    }
}

impl From<crate::Pin> for structure::Pin {
    fn from(pin: crate::Pin) -> structure::Pin {
        structure::Pin { id: pin.id, path: pin.path }
    }
}
