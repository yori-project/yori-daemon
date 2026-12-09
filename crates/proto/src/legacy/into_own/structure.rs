//! Legacy's structure file's tabs and pins as Yori's own.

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
