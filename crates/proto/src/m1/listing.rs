//! How a listing tells a session, its members and its terminals, each way.
//! What a later release adds to one (a terminal state, an agent state) is
//! read as unknown where it can be: an agent this build can't read shows
//! none; a terminal state it can't read refuses the message, since what a
//! client may do with a terminal rests on it.

use super::areas;
use super::checked::{fingerprint_bytes, fingerprint_of, required, u8_of, u16_of};
use super::people::{counted_as_of, maybe_person_of, role_of, wire_person, wire_role, wire_watcher};
use crate::utf8_bytes::maybe_text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{
    AgentInfo, AgentNeeds, AgentState, Conversation, MemberInfo, Program, SessionInfo, Structure, TerminalInfo,
    TerminalState,
};
use anyhow::Result;
use wire::terminal_state::State;

/// A listed session; what other areas carry of it (its tabs) is theirs
/// to read.
pub(super) fn session_of(mut s: wire::SessionInfo) -> Result<SessionInfo> {
    let members = std::mem::take(&mut s.members).into_iter().map(member_of).collect::<Result<_>>()?;
    let terminals = std::mem::take(&mut s.terminals).into_iter().map(terminal_of).collect::<Result<_>>()?;
    let mut session = SessionInfo {
        id: s.id,
        name: std::mem::take(&mut s.name),
        members,
        terminals,
        structure: Structure::default(),
        role: s.role.map(role_of).transpose()?,
        shared: s.shared,
    };
    areas::session_parts(&s, &mut session)?;
    Ok(session)
}

pub(super) fn wire_session(s: &SessionInfo) -> wire::SessionInfo {
    let mut session = wire::SessionInfo {
        id: s.id,
        name: s.name.clone(),
        members: s.members.iter().map(wire_member).collect(),
        terminals: s.terminals.iter().map(wire_terminal).collect(),
        role: s.role.map(|r| wire_role(r).into()),
        shared: s.shared,
        structure: None,
    };
    areas::wire_session_parts(s, &mut session);
    session
}

pub(super) fn member_of(m: wire::MemberInfo) -> Result<MemberInfo> {
    Ok(MemberInfo {
        id: m.id,
        name: m.name,
        fingerprint: fingerprint_of(m.fingerprint)?,
        role: role_of(m.role)?,
        watching: m.watching,
        driving: m.driving,
        you: m.you,
        counted_as: m.counted_as.map(counted_as_of).transpose()?.flatten(),
        this_connection: m.this_connection,
    })
}

pub(super) fn wire_member(m: &MemberInfo) -> wire::MemberInfo {
    wire::MemberInfo {
        id: m.id,
        name: m.name.clone(),
        fingerprint: fingerprint_bytes(&m.fingerprint),
        role: wire_role(m.role).into(),
        watching: m.watching.clone(),
        driving: m.driving.clone(),
        you: m.you,
        counted_as: m.counted_as.as_ref().map(wire_watcher),
        this_connection: m.this_connection,
    }
}

pub(super) fn terminal_of(t: wire::TerminalInfo) -> Result<TerminalInfo> {
    Ok(TerminalInfo {
        id: t.id,
        number: t.number,
        name: t.name,
        command: t.command,
        folder: maybe_text_of_bytes("the terminal's folder", t.folder)?,
        title: t.title,
        cols: u16_of("cols", t.cols)?,
        rows: u16_of("rows", t.rows)?,
        state: state_of(required("a terminal's state", t.state)?)?,
        approximate: t.approximate,
        cap_hit: t.cap_hit,
        keep: t.keep,
        program: t.program.map(|p| Program { name: p.name, script: p.script }),
        started_by: maybe_person_of(t.started_by)?,
        agent: t.agent.map(agent_of).transpose()?.flatten(),
        parent: t.parent,
        conversation: t.conversation.map(conversation_of),
        ports: super::ports::ports_of(t.ports)?,
        mic_ready: t.mic_ready,
    })
}

pub(super) fn wire_terminal(t: &TerminalInfo) -> wire::TerminalInfo {
    wire::TerminalInfo {
        id: t.id,
        number: t.number,
        name: t.name.clone(),
        command: t.command.clone(),
        folder: t.folder.clone().map(String::into_bytes),
        title: t.title.clone(),
        cols: t.cols.into(),
        rows: t.rows.into(),
        state: Some(wire_state(&t.state)),
        approximate: t.approximate,
        cap_hit: t.cap_hit,
        keep: t.keep,
        program: t.program.as_ref().map(|p| wire::Program { name: p.name.clone(), script: p.script.clone() }),
        started_by: t.started_by.as_ref().map(wire_person),
        agent: t.agent.as_ref().map(wire_agent),
        parent: t.parent,
        conversation: t.conversation.as_ref().map(wire_conversation),
        ports: super::ports::wire_ports(&t.ports),
        mic_ready: t.mic_ready,
    }
}

fn state_of(state: wire::TerminalState) -> Result<TerminalState> {
    Ok(match required("a terminal's state", state.state)? {
        State::Running(_) => TerminalState::Running,
        State::Exited(e) => TerminalState::Exited { code: e.code, ended_by: maybe_person_of(e.ended_by)? },
        State::Unreachable(_) => TerminalState::Unreachable,
        State::Lost(_) => TerminalState::Lost,
        State::LostKept(_) => TerminalState::LostKept,
    })
}

fn wire_state(state: &TerminalState) -> wire::TerminalState {
    let nothing = wire::Nothing {};
    let state = match state {
        TerminalState::Running => State::Running(nothing),
        TerminalState::Exited { code, ended_by } => {
            State::Exited(wire::terminal_state::Exited { code: *code, ended_by: ended_by.as_ref().map(wire_person) })
        }
        TerminalState::Unreachable => State::Unreachable(nothing),
        TerminalState::Lost => State::Lost(nothing),
        TerminalState::LostKept => State::LostKept(nothing),
    };
    wire::TerminalState { state: Some(state) }
}

/// A terminal's agent: none when its state is one this build doesn't
/// know (a later release's), which only takes what a listing shows.
pub(super) fn agent_of(a: wire::Agent) -> Result<Option<AgentInfo>> {
    let Some(state) = agent_state_of(a.state) else { return Ok(None) };
    Ok(Some(AgentInfo {
        state,
        needs: a.needs.and_then(agent_needs_of),
        app: a.app,
        title: a.title,
        msg: a.msg,
        progress: a.progress.map(|p| u8_of("progress", p)).transpose()?,
        turn: a.turn,
        since: a.since,
        seen: a.seen,
        asked_at: a.asked_at,
        moved_since_asked: a.moved_since_asked,
    }))
}

pub(super) fn wire_agent(a: &AgentInfo) -> wire::Agent {
    wire::Agent {
        state: wire_agent_state(a.state).into(),
        needs: a.needs.map(|n| wire_agent_needs(n).into()),
        app: a.app.clone(),
        title: a.title.clone(),
        msg: a.msg.clone(),
        progress: a.progress.map(u32::from),
        turn: a.turn,
        since: a.since,
        seen: a.seen,
        asked_at: a.asked_at,
        moved_since_asked: a.moved_since_asked,
    }
}

/// An agent's state, if it is one this build knows.
pub(super) fn agent_state_of(number: i32) -> Option<AgentState> {
    match wire::AgentState::try_from(number).ok()? {
        wire::AgentState::Idle => Some(AgentState::Idle),
        wire::AgentState::Working => Some(AgentState::Working),
        wire::AgentState::Done => Some(AgentState::Done),
        wire::AgentState::Blocked => Some(AgentState::Blocked),
        wire::AgentState::Error => Some(AgentState::Error),
        wire::AgentState::Unspecified => None,
    }
}

pub(super) fn wire_agent_state(state: AgentState) -> wire::AgentState {
    match state {
        AgentState::Idle => wire::AgentState::Idle,
        AgentState::Working => wire::AgentState::Working,
        AgentState::Done => wire::AgentState::Done,
        AgentState::Blocked => wire::AgentState::Blocked,
        AgentState::Error => wire::AgentState::Error,
    }
}

/// What an agent needs, if it is something this build knows.
pub(super) fn agent_needs_of(number: i32) -> Option<AgentNeeds> {
    match wire::AgentNeeds::try_from(number).ok()? {
        wire::AgentNeeds::Permission => Some(AgentNeeds::Permission),
        wire::AgentNeeds::Question => Some(AgentNeeds::Question),
        wire::AgentNeeds::Auth => Some(AgentNeeds::Auth),
        wire::AgentNeeds::Unspecified => None,
    }
}

pub(super) fn wire_agent_needs(needs: AgentNeeds) -> wire::AgentNeeds {
    match needs {
        AgentNeeds::Permission => wire::AgentNeeds::Permission,
        AgentNeeds::Question => wire::AgentNeeds::Question,
        AgentNeeds::Auth => wire::AgentNeeds::Auth,
    }
}

pub(super) fn conversation_of(c: wire::Conversation) -> Conversation {
    Conversation { program: c.program, id: c.id }
}

pub(super) fn wire_conversation(c: &Conversation) -> wire::Conversation {
    wire::Conversation { program: c.program.clone(), id: c.id.clone() }
}
