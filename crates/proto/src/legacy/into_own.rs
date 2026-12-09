//! Legacy's types as Yori's own, in this one place: what the daemon's
//! readers of older state formats turn into the state they load, and the
//! legacy connection's first frames, each way.

use super::{AgentNeeds, AgentState, BuildInfo, Greeting, Hello, Role, Welcome};

impl From<Hello> for crate::Hello {
    fn from(h: Hello) -> crate::Hello {
        crate::Hello { version: h.version, name: h.name }
    }
}

impl From<crate::Hello> for Hello {
    fn from(h: crate::Hello) -> Hello {
        Hello { version: h.version, name: h.name }
    }
}

impl From<Greeting> for crate::Greeting {
    fn from(g: Greeting) -> crate::Greeting {
        match g {
            Greeting::Welcome(w) => crate::Greeting::Welcome(crate::Welcome {
                client_id: w.client_id,
                role: w.role.into(),
                capabilities: w.capabilities,
            }),
            Greeting::Refused(why) => crate::Greeting::Refused(why),
        }
    }
}

impl From<crate::Greeting> for Greeting {
    fn from(g: crate::Greeting) -> Greeting {
        match g {
            crate::Greeting::Welcome(w) => {
                Greeting::Welcome(Welcome { client_id: w.client_id, role: w.role.into(), capabilities: w.capabilities })
            }
            crate::Greeting::Refused(why) => Greeting::Refused(why),
        }
    }
}

impl From<Role> for crate::Role {
    fn from(role: Role) -> crate::Role {
        match role {
            Role::Viewer => crate::Role::Viewer,
            Role::Editor => crate::Role::Editor,
            Role::Owner => crate::Role::Owner,
        }
    }
}

impl From<crate::Role> for Role {
    fn from(role: crate::Role) -> Role {
        match role {
            crate::Role::Viewer => Role::Viewer,
            crate::Role::Editor => Role::Editor,
            crate::Role::Owner => Role::Owner,
        }
    }
}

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
