//! Legacy's types as Yori's own, in this one place: what the daemon's
//! readers of older state formats turn into the state they load, its
//! readers of legacy history files into the entries they keep, and the
//! legacy connection's first frames, each way.

mod connection;
mod control;
mod conversation;
mod history;
mod history_format_1;
mod holder;
mod invites;
mod role;
mod status;
mod structure;
mod trust;

use super::{AgentNeeds, AgentState, BuildInfo};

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

#[cfg(test)]
mod tests;
