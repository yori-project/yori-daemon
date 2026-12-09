//! Legacy's types as Yori's own, in this one place: what the daemon's
//! readers of older state formats turn into the state they load.

use super::{AgentNeeds, AgentState, BuildInfo, structure};

impl From<BuildInfo> for crate::BuildInfo {
    fn from(b: BuildInfo) -> crate::BuildInfo {
        crate::BuildInfo {
            version: b.version,
            build: b.build,
            generation: b.generation,
            holder_revision: b.holder_revision,
            state_format: b.state_format,
        }
    }
}

impl From<AgentState> for crate::AgentState {
    fn from(state: AgentState) -> crate::AgentState {
        match state {
            AgentState::Idle => crate::AgentState::Idle,
            AgentState::Working => crate::AgentState::Working,
            AgentState::Done => crate::AgentState::Done,
            AgentState::Blocked => crate::AgentState::Blocked,
            AgentState::Error => crate::AgentState::Error,
        }
    }
}

impl From<AgentNeeds> for crate::AgentNeeds {
    fn from(needs: AgentNeeds) -> crate::AgentNeeds {
        match needs {
            AgentNeeds::Permission => crate::AgentNeeds::Permission,
            AgentNeeds::Question => crate::AgentNeeds::Question,
            AgentNeeds::Auth => crate::AgentNeeds::Auth,
        }
    }
}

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
